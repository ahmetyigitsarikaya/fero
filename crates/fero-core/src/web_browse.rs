//! Sandboxed web browsing `ToolProvider` plugin with SSRF protection,
//! bounded HTTP body reads, HTML-to-clean-text extraction, and prompt-injection
//! boundary wrapping.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::path::Path;
use std::time::Duration;

use fero_protocol::CapabilityTag;
use futures_util::StreamExt;
use reqwest::redirect::Policy;
use reqwest::Url;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::error::{CoreError, Result};
use crate::tool_platform::{ToolProvider, ToolSpec};
use crate::tools::ToolOutput;

const USER_AGENT: &str = "Fero-Agent/1.0";
const MAX_REDIRECTS: usize = 5;
const DUCKDUCKGO_HTML_ENDPOINT: &str = "https://html.duckduckgo.com/html/";

/// Runtime configuration for `WebBrowseProvider`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebBrowseConfig {
    pub allow_private_ips: bool,
    pub max_response_bytes: usize,
    pub default_max_chars: usize,
    pub timeout_secs: u64,
}

impl Default for WebBrowseConfig {
    fn default() -> Self {
        Self {
            allow_private_ips: false,
            max_response_bytes: 512_000,
            default_max_chars: 12_000,
            timeout_secs: 15,
        }
    }
}

/// Structured search result parsed from DuckDuckGo HTML responses.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchResult {
    pub title: String,
    pub url: String,
    pub snippet: String,
}

fn is_private_or_reserved_ipv4(ip: Ipv4Addr) -> bool {
    let octets = ip.octets();
    let is_cgnat = octets[0] == 100 && (octets[1] & 0b1100_0000) == 64;
    ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_unspecified()
        || ip.is_broadcast()
        || ip.is_multicast()
        || is_cgnat
}

fn is_private_or_reserved_ipv6(ip: Ipv6Addr) -> bool {
    if let Some(mapped) = ip.to_ipv4_mapped() {
        return is_private_or_reserved_ipv4(mapped);
    }
    let segments = ip.segments();
    let is_unique_local = (segments[0] & 0xfe00) == 0xfc00;
    let is_link_local = (segments[0] & 0xffc0) == 0xfe80;
    ip.is_loopback() || ip.is_unspecified() || ip.is_multicast() || is_unique_local || is_link_local
}

fn is_private_or_reserved_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_private_or_reserved_ipv4(v4),
        IpAddr::V6(v6) => is_private_or_reserved_ipv6(v6),
    }
}

/// Validate that `url` uses `http` or `https` and, unless `allow_private_ips` is true,
/// does not target loopback, link-local / cloud metadata, or RFC1918 / ULA private ranges.
pub fn validate_public_url(url: &str, allow_private_ips: bool) -> Result<Url> {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return Err(CoreError::InvalidParams("URL cannot be empty".to_string()));
    }

    let parsed = Url::parse(trimmed)
        .map_err(|err| CoreError::InvalidParams(format!("invalid URL '{trimmed}': {err}")))?;

    match parsed.scheme() {
        "http" | "https" => {}
        scheme => {
            return Err(CoreError::PermissionDenied(format!(
                "unsupported URL scheme '{scheme}': only http and https are allowed"
            )));
        }
    }

    let host = parsed
        .host_str()
        .ok_or_else(|| CoreError::InvalidParams("URL must include a valid host".to_string()))?;

    if !allow_private_ips {
        let bare_host = host
            .trim_start_matches('[')
            .trim_end_matches(']')
            .trim_end_matches('.')
            .to_ascii_lowercase();

        if bare_host.is_empty() {
            return Err(CoreError::InvalidParams(
                "URL must include a non-empty host".to_string(),
            ));
        }

        if bare_host == "localhost"
            || bare_host.ends_with(".localhost")
            || bare_host == "metadata.google.internal"
            || bare_host == "metadata"
            || bare_host == "instance-data"
            || bare_host.ends_with(".local")
            || bare_host.ends_with(".internal")
        {
            return Err(CoreError::PermissionDenied(format!(
                "SSRF protection blocked private or local host '{bare_host}'"
            )));
        }

        if let Ok(ip) = bare_host.parse::<IpAddr>() {
            if is_private_or_reserved_ip(ip) {
                return Err(CoreError::PermissionDenied(format!(
                    "SSRF protection blocked private or reserved IP '{ip}'"
                )));
            }
        }
    }

    Ok(parsed)
}

/// Wrap extracted web content in an explicit untrusted-data boundary to mitigate prompt injection.
pub fn wrap_untrusted_web_content(url: &str, content: &str) -> String {
    let safe_url = url.replace(['\r', '\n', '"'], "");
    format!(
        "<<<UNTRUSTED_WEB_CONTENT url=\"{safe_url}\">>>\n{content}\n<<<END_UNTRUSTED_WEB_CONTENT>>>"
    )
}

/// Safely truncate `text` to at most `max_chars` Unicode scalar values.
fn truncate_chars(text: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    match text.char_indices().nth(max_chars) {
        Some((byte_idx, _)) => text[..byte_idx].to_string(),
        None => text.to_string(),
    }
}

fn find_ascii_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || needle.len() > haystack.len() {
        return None;
    }
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

fn match_ignored_open_tag(slice: &[u8]) -> Option<&'static [u8]> {
    for tag in [
        b"script".as_slice(),
        b"style".as_slice(),
        b"noscript".as_slice(),
    ] {
        let needed = 1 + tag.len();
        if slice.len() > needed && slice[1..needed].eq_ignore_ascii_case(tag) {
            let next = slice[needed];
            if next == b'>' || next == b'/' || next.is_ascii_whitespace() {
                return Some(tag);
            }
        }
    }
    None
}

fn find_closing_tag_end(bytes: &[u8], start: usize, tag: &[u8]) -> usize {
    let mut idx = start;
    while idx + 2 + tag.len() <= bytes.len() {
        if bytes[idx] == b'<'
            && bytes[idx + 1] == b'/'
            && bytes[idx + 2..idx + 2 + tag.len()].eq_ignore_ascii_case(tag)
        {
            let after_name = idx + 2 + tag.len();
            if let Some(gt_rel) = bytes[after_name..].iter().position(|&b| b == b'>') {
                return after_name + gt_rel + 1;
            }
            return bytes.len();
        }
        idx += 1;
    }
    bytes.len()
}

fn find_tag_end(bytes: &[u8], start: usize) -> Option<usize> {
    let mut quote: Option<u8> = None;
    let mut idx = start;
    while idx < bytes.len() {
        let b = bytes[idx];
        match quote {
            Some(q) if b == q => quote = None,
            Some(_) => {}
            None if b == b'"' || b == b'\'' => quote = Some(b),
            None if b == b'>' => return Some(idx),
            None => {}
        }
        idx += 1;
    }
    None
}

fn is_block_tag(tag_slice: &[u8]) -> bool {
    let mut start = 1;
    if start < tag_slice.len() && tag_slice[start] == b'/' {
        start += 1;
    }
    let mut end = start;
    while end < tag_slice.len() && tag_slice[end].is_ascii_alphanumeric() {
        end += 1;
    }
    let name = &tag_slice[start..end];
    matches!(
        name.to_ascii_lowercase().as_slice(),
        b"p" | b"div"
            | b"br"
            | b"hr"
            | b"li"
            | b"ul"
            | b"ol"
            | b"tr"
            | b"table"
            | b"h1"
            | b"h2"
            | b"h3"
            | b"h4"
            | b"h5"
            | b"h6"
            | b"section"
            | b"article"
            | b"header"
            | b"footer"
            | b"nav"
            | b"main"
            | b"aside"
            | b"blockquote"
            | b"pre"
            | b"figure"
            | b"figcaption"
            | b"dt"
            | b"dd"
            | b"title"
    )
}

fn is_spaced_inline_tag(tag_slice: &[u8]) -> bool {
    let mut start = 1;
    if start < tag_slice.len() && tag_slice[start] == b'/' {
        start += 1;
    }
    let mut end = start;
    while end < tag_slice.len() && tag_slice[end].is_ascii_alphanumeric() {
        end += 1;
    }
    let name = &tag_slice[start..end];
    matches!(name.to_ascii_lowercase().as_slice(), b"td" | b"th")
}

fn decode_html_entities(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut idx = 0;
    let mut last = 0;

    while idx < bytes.len() {
        if bytes[idx] != b'&' {
            idx += 1;
            continue;
        }
        let search_end = (idx + 12).min(bytes.len());
        let Some(semi_rel) = bytes[idx + 1..search_end].iter().position(|&b| b == b';') else {
            idx += 1;
            continue;
        };
        let entity_end = idx + 1 + semi_rel;
        let entity = &input[idx + 1..entity_end];
        let decoded = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" | "#39" => Some('\''),
            "nbsp" => Some(' '),
            "ndash" => Some('\u{2013}'),
            "mdash" => Some('\u{2014}'),
            "hellip" => Some('\u{2026}'),
            "copy" => Some('\u{00A9}'),
            other => {
                if let Some(hex) = other
                    .strip_prefix("#x")
                    .or_else(|| other.strip_prefix("#X"))
                {
                    u32::from_str_radix(hex, 16).ok().and_then(char::from_u32)
                } else if let Some(dec) = other.strip_prefix('#') {
                    dec.parse::<u32>().ok().and_then(char::from_u32)
                } else {
                    None
                }
            }
        };

        if let Some(ch) = decoded {
            out.push_str(&input[last..idx]);
            out.push(ch);
            idx = entity_end + 1;
            last = idx;
        } else {
            idx += 1;
        }
    }

    if last < input.len() {
        out.push_str(&input[last..]);
    }
    out
}

fn collapse_whitespace(input: &str) -> String {
    let mut lines: Vec<String> = Vec::new();
    let mut prev_blank = true;

    for raw_line in input.replace('\r', "\n").split('\n') {
        let mut line = String::new();
        let mut in_space = false;
        for ch in raw_line.trim().chars() {
            if ch.is_whitespace() {
                if !in_space {
                    line.push(' ');
                    in_space = true;
                }
            } else {
                line.push(ch);
                in_space = false;
            }
        }
        if line.is_empty() {
            if !prev_blank {
                lines.push(String::new());
                prev_blank = true;
            }
        } else {
            lines.push(line);
            prev_blank = false;
        }
    }

    while lines.last().is_some_and(String::is_empty) {
        lines.pop();
    }

    lines.join("\n")
}

/// Convert raw HTML into clean readable text: strips `<script>`, `<style>`, `<noscript>`,
/// HTML comments and tags, decodes common HTML entities, collapses excessive whitespace,
/// and truncates safely at a UTF-8 character boundary to `max_chars`.
pub fn html_to_clean_text(html: &str, max_chars: usize) -> String {
    let bytes = html.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(len.min(32_768));
    let mut idx = 0;
    let mut text_start = 0;

    while idx < len {
        if bytes[idx] != b'<' {
            idx += 1;
            continue;
        }

        out.push_str(&html[text_start..idx]);

        if bytes[idx..].starts_with(b"<!--") {
            let after_open = idx + 4;
            idx = match find_ascii_bytes(&bytes[after_open..], b"-->") {
                Some(rel) => after_open + rel + 3,
                None => len,
            };
            text_start = idx;
            continue;
        }

        if let Some(tag) = match_ignored_open_tag(&bytes[idx..]) {
            match find_tag_end(bytes, idx + 1) {
                Some(open_end) => {
                    let self_closing = open_end > idx + 1 && bytes[open_end - 1] == b'/';
                    if self_closing {
                        idx = open_end + 1;
                    } else {
                        idx = find_closing_tag_end(bytes, open_end + 1, tag);
                    }
                }
                None => idx = len,
            }
            text_start = idx;
            continue;
        }

        match find_tag_end(bytes, idx + 1) {
            Some(end) => {
                let tag_slice = &bytes[idx..=end];
                if is_block_tag(tag_slice) {
                    out.push('\n');
                } else if is_spaced_inline_tag(tag_slice) {
                    out.push(' ');
                }
                idx = end + 1;
                text_start = idx;
            }
            None => {
                text_start = idx;
                idx = len;
            }
        }
    }

    if text_start < len {
        out.push_str(&html[text_start..len]);
    }

    let decoded = decode_html_entities(&out);
    let collapsed = collapse_whitespace(&decoded);
    truncate_chars(&collapsed, max_chars)
}

fn extract_attr_value(tag_html: &str, attr_name: &str) -> Option<String> {
    let lower = tag_html.to_ascii_lowercase();
    let needle = format!("{attr_name}=");
    let pos = lower.find(&needle)?;
    let rest = &tag_html[pos + needle.len()..];
    let rest = rest.trim_start();
    if let Some(after_quote) = rest.strip_prefix('"') {
        let end = after_quote.find('"')?;
        Some(decode_html_entities(&after_quote[..end]))
    } else if let Some(after_quote) = rest.strip_prefix('\'') {
        let end = after_quote.find('\'')?;
        Some(decode_html_entities(&after_quote[..end]))
    } else {
        let end = rest
            .find(|c: char| c.is_whitespace() || c == '>')
            .unwrap_or(rest.len());
        Some(decode_html_entities(&rest[..end]))
    }
}

fn normalize_ddg_href(raw_href: &str) -> String {
    let full = if raw_href.starts_with("//") {
        format!("https:{raw_href}")
    } else {
        raw_href.to_string()
    };
    if let Ok(parsed) = Url::parse(&full) {
        if let Some((_, target)) = parsed.query_pairs().find(|(k, _)| k == "uddg") {
            return target.into_owned();
        }
    }
    full
}

fn parse_ddg_html_results(html: &str, max_results: usize) -> Vec<SearchResult> {
    let mut results = Vec::new();
    let mut cursor = 0;

    while results.len() < max_results && cursor < html.len() {
        let Some(rel_marker) = html[cursor..].find("result__a") else {
            break;
        };
        let marker_pos = cursor + rel_marker;
        let Some(tag_start) = html[..marker_pos].rfind('<') else {
            cursor = marker_pos + "result__a".len();
            continue;
        };
        let Some(tag_end_rel) = html[tag_start..].find('>') else {
            break;
        };
        let tag_end = tag_start + tag_end_rel;
        let open_tag = &html[tag_start..=tag_end];
        let Some(close_rel) = html[tag_end + 1..].find("</a>") else {
            break;
        };
        let title_end = tag_end + 1 + close_rel;
        let raw_title = &html[tag_end + 1..title_end];
        let title = html_to_clean_text(raw_title, 300);
        let url = extract_attr_value(open_tag, "href")
            .map(|h| normalize_ddg_href(&h))
            .unwrap_or_default();

        let next_anchor_pos = html[title_end + 4..]
            .find("result__a")
            .map_or(html.len(), |rel| title_end + 4 + rel);
        let segment = &html[title_end + 4..next_anchor_pos];

        let snippet = if let Some(snip_marker) = segment.find("result__snippet") {
            if let Some(snip_open_end_rel) = segment[snip_marker..].find('>') {
                let snip_start = snip_marker + snip_open_end_rel + 1;
                let snip_end = segment[snip_start..]
                    .find("</a>")
                    .or_else(|| segment[snip_start..].find("</div>"))
                    .map_or(segment.len(), |rel| snip_start + rel);
                html_to_clean_text(&segment[snip_start..snip_end], 500)
            } else {
                String::new()
            }
        } else {
            String::new()
        };

        if !title.is_empty() && !url.is_empty() {
            results.push(SearchResult {
                title,
                url,
                snippet,
            });
        }

        cursor = title_end + 4;
    }

    results
}

async fn ensure_resolved_ips_public(url: &Url) -> Result<()> {
    let Some(host) = url.host_str() else {
        return Err(CoreError::InvalidParams(
            "URL must include a valid host".to_string(),
        ));
    };
    let bare_host = host.trim_start_matches('[').trim_end_matches(']');
    if bare_host.parse::<IpAddr>().is_ok() {
        return Ok(());
    }
    let port = url.port_or_known_default().unwrap_or(80);
    if let Ok(addrs) = tokio::net::lookup_host((bare_host, port)).await {
        for addr in addrs {
            if is_private_or_reserved_ip(addr.ip()) {
                return Err(CoreError::PermissionDenied(format!(
                    "SSRF protection blocked host '{bare_host}' resolving to private IP '{}'",
                    addr.ip()
                )));
            }
        }
    }
    Ok(())
}

struct BoundedHttpResponse {
    final_url: String,
    status: u16,
    is_success: bool,
    content_type: String,
    body: String,
    bytes_read: usize,
    bytes_truncated: bool,
}

/// `ToolProvider` exposing sandboxed `web_fetch` and `web_search` tools under `CapabilityTag::WebBrowse`.
#[derive(Debug, Clone, Default)]
pub struct WebBrowseProvider {
    config: WebBrowseConfig,
}

impl WebBrowseProvider {
    pub fn new(config: WebBrowseConfig) -> Self {
        Self { config }
    }

    pub fn config(&self) -> &WebBrowseConfig {
        &self.config
    }

    fn build_client(&self, timeout: Duration) -> Result<reqwest::Client> {
        let allow_private = self.config.allow_private_ips;
        let redirect_policy = Policy::custom(move |attempt| {
            if attempt.previous().len() >= MAX_REDIRECTS {
                return attempt.error("too many redirects");
            }
            if let Err(err) = validate_public_url(attempt.url().as_str(), allow_private) {
                return attempt.error(err.to_string());
            }
            attempt.follow()
        });

        reqwest::Client::builder()
            .user_agent(USER_AGENT)
            .timeout(timeout)
            .redirect(redirect_policy)
            .build()
            .map_err(|err| CoreError::Transport(format!("failed to build HTTP client: {err}")))
    }

    async fn fetch_bounded(&self, url: &Url, timeout: Duration) -> Result<BoundedHttpResponse> {
        if !self.config.allow_private_ips {
            ensure_resolved_ips_public(url).await?;
        }

        let client = self.build_client(timeout)?;
        let response = client
            .get(url.clone())
            .send()
            .await
            .map_err(|err| CoreError::Transport(format!("HTTP request failed: {err}")))?;

        let status = response.status();
        let final_url = response.url().as_str().to_string();
        let content_type = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string();

        let max_bytes = self.config.max_response_bytes;
        let mut buf: Vec<u8> = Vec::with_capacity(max_bytes.min(65_536));
        let mut bytes_truncated = false;
        let mut stream = response.bytes_stream();

        while let Some(chunk_res) = stream.next().await {
            let chunk = chunk_res
                .map_err(|err| CoreError::Transport(format!("HTTP body read failed: {err}")))?;
            let remaining = max_bytes.saturating_sub(buf.len());
            if remaining == 0 {
                bytes_truncated = true;
                break;
            }
            if chunk.len() > remaining {
                buf.extend_from_slice(&chunk[..remaining]);
                bytes_truncated = true;
                break;
            }
            buf.extend_from_slice(&chunk);
        }

        let bytes_read = buf.len();
        let body = String::from_utf8_lossy(&buf).into_owned();

        Ok(BoundedHttpResponse {
            final_url,
            status: status.as_u16(),
            is_success: status.is_success(),
            content_type,
            body,
            bytes_read,
            bytes_truncated,
        })
    }

    async fn exec_web_fetch(&self, args: &Value) -> Result<ToolOutput> {
        let raw_url = args
            .get("url")
            .and_then(Value::as_str)
            .ok_or_else(|| CoreError::InvalidParams("missing required string 'url'".to_string()))?;

        let parsed_url = validate_public_url(raw_url, self.config.allow_private_ips)?;

        let max_chars = args
            .get("max_chars")
            .and_then(Value::as_u64)
            .map(|n| usize::try_from(n).unwrap_or(self.config.default_max_chars))
            .unwrap_or(self.config.default_max_chars)
            .clamp(1, 200_000);

        let default_timeout_ms = self.config.timeout_secs.saturating_mul(1_000);
        let timeout_ms = args
            .get("timeout_ms")
            .and_then(Value::as_u64)
            .unwrap_or(default_timeout_ms)
            .clamp(500, 60_000);

        let fetched = self
            .fetch_bounded(&parsed_url, Duration::from_millis(timeout_ms))
            .await?;

        let lower_ct = fetched.content_type.to_ascii_lowercase();
        let is_html = lower_ct.contains("text/html")
            || lower_ct.contains("application/xhtml")
            || fetched.body.trim_start().starts_with('<');

        let extracted = if is_html {
            html_to_clean_text(&fetched.body, max_chars)
        } else {
            truncate_chars(fetched.body.trim(), max_chars)
        };

        let wrapped = wrap_untrusted_web_content(&fetched.final_url, &extracted);

        Ok(ToolOutput {
            ok: fetched.is_success,
            value: json!({
                "url": fetched.final_url,
                "status": fetched.status,
                "content_type": fetched.content_type,
                "bytes_read": fetched.bytes_read,
                "bytes_truncated": fetched.bytes_truncated,
                "content": wrapped,
            }),
        })
    }

    async fn exec_web_search(&self, args: &Value) -> Result<ToolOutput> {
        let query = args
            .get("query")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|q| !q.is_empty())
            .ok_or_else(|| {
                CoreError::InvalidParams("missing required non-empty string 'query'".to_string())
            })?;

        let max_results = args
            .get("max_results")
            .and_then(Value::as_u64)
            .map(|n| usize::try_from(n).unwrap_or(5))
            .unwrap_or(5)
            .clamp(1, 20);

        let search_url = Url::parse_with_params(DUCKDUCKGO_HTML_ENDPOINT, &[("q", query)])
            .map_err(|err| {
                CoreError::InvalidParams(format!("failed to build search URL: {err}"))
            })?;

        let validated_url =
            validate_public_url(search_url.as_str(), self.config.allow_private_ips)?;

        let timeout = Duration::from_secs(self.config.timeout_secs.max(1));
        let fetched = self.fetch_bounded(&validated_url, timeout).await?;

        let results = parse_ddg_html_results(&fetched.body, max_results);
        let formatted = if results.is_empty() {
            html_to_clean_text(&fetched.body, self.config.default_max_chars)
        } else {
            results
                .iter()
                .enumerate()
                .map(|(i, item)| {
                    if item.snippet.is_empty() {
                        format!("{}. {}\n   URL: {}", i + 1, item.title, item.url)
                    } else {
                        format!(
                            "{}. {}\n   URL: {}\n   {}",
                            i + 1,
                            item.title,
                            item.url,
                            item.snippet
                        )
                    }
                })
                .collect::<Vec<_>>()
                .join("\n\n")
        };

        let wrapped = wrap_untrusted_web_content(&fetched.final_url, &formatted);

        Ok(ToolOutput {
            ok: fetched.is_success,
            value: json!({
                "query": query,
                "url": fetched.final_url,
                "status": fetched.status,
                "results": results,
                "content": wrapped,
            }),
        })
    }
}

#[async_trait::async_trait]
impl ToolProvider for WebBrowseProvider {
    fn capability(&self) -> CapabilityTag {
        CapabilityTag::WebBrowse
    }

    fn specs(&self) -> Vec<ToolSpec> {
        vec![
            ToolSpec {
                name: "web_fetch".to_string(),
                description: "Fetch a public HTTP/HTTPS URL with SSRF protection, extract clean text from HTML, and wrap output in an untrusted web content boundary.".to_string(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "url": {
                            "type": "string",
                            "description": "Public http:// or https:// URL to fetch."
                        },
                        "max_chars": {
                            "type": "integer",
                            "description": "Maximum number of characters to return (optional)."
                        },
                        "timeout_ms": {
                            "type": "integer",
                            "description": "Request timeout in milliseconds (optional)."
                        }
                    },
                    "required": ["url"]
                }),
                capability: CapabilityTag::WebBrowse,
            },
            ToolSpec {
                name: "web_search".to_string(),
                description: "Search the public web via DuckDuckGo HTML endpoint and return structured results wrapped in an untrusted web content boundary.".to_string(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "query": {
                            "type": "string",
                            "description": "Search query text."
                        },
                        "max_results": {
                            "type": "integer",
                            "description": "Maximum number of search results to return (1-20, default 5)."
                        }
                    },
                    "required": ["query"]
                }),
                capability: CapabilityTag::WebBrowse,
            },
        ]
    }

    async fn execute(
        &self,
        tool_name: &str,
        args: &Value,
        _workspace: &Path,
    ) -> Result<ToolOutput> {
        match tool_name {
            "web_fetch" => self.exec_web_fetch(args).await,
            "web_search" => self.exec_web_search(args).await,
            _ => Err(CoreError::CapabilityNotFound(format!(
                "unknown web_browse tool: {tool_name}"
            ))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::response::Html;
    use axum::routing::get;
    use axum::Router;

    #[test]
    fn ssrf_blocks_private_loopback_metadata_and_non_http_schemes() {
        let blocked_urls = [
            "http://169.254.169.254/latest/meta-data",
            "http://127.0.0.1:8080",
            "http://10.0.0.1",
            "http://172.16.0.1/admin",
            "http://192.168.1.10/status",
            "http://[::1]:8080/health",
            "http://[fe80::1]/link-local",
            "http://[fc00::1]/ula",
            "http://localhost:3000/api",
            "file:///etc/passwd",
            "ftp://example.com/archive.tar.gz",
            "javascript:alert(1)",
        ];

        for url in blocked_urls {
            let result = validate_public_url(url, false);
            assert!(
                matches!(result, Err(CoreError::PermissionDenied(_))),
                "expected PermissionDenied for '{url}', got {result:?}"
            );
        }

        // Public URLs are permitted when allow_private_ips == false.
        assert!(validate_public_url("https://example.com/docs?q=1", false).is_ok());
        assert!(validate_public_url("http://93.184.216.34/", false).is_ok());

        // Private HTTP URLs are permitted only when allow_private_ips == true,
        // while non-HTTP schemes remain blocked.
        assert!(validate_public_url("http://127.0.0.1:8080", true).is_ok());
        assert!(matches!(
            validate_public_url("file:///etc/passwd", true),
            Err(CoreError::PermissionDenied(_))
        ));
    }

    #[test]
    fn html_to_clean_text_strips_scripts_styles_and_decodes_entities() {
        let html = r#"
        <!doctype html>
        <html>
          <head>
            <title>Fero Docs</title>
            <style>body { color: red; display: none; }</style>
            <script type="text/javascript">
              const secret = "do_not_include";
              if (a < b && c > d) { alert("xss"); }
            </script>
          </head>
          <body>
            <!-- hidden comment -->
            <h1>Welcome to Fero &amp; Friends</h1>
            <p>Safe &lt;text&gt; with &quot;quotes&quot; &amp; &#39;apostrophes&#39;&nbsp;here.</p>
            <noscript>Enable JS</noscript>
            <div>   Multiple     spaces   collapsed.   </div>
          </body>
        </html>
        "#;

        let text = html_to_clean_text(html, 1_000);
        assert!(text.contains("Fero Docs"), "got: {text}");
        assert!(text.contains("Welcome to Fero & Friends"), "got: {text}");
        assert!(
            text.contains("Safe <text> with \"quotes\" & 'apostrophes' here."),
            "got: {text}"
        );
        assert!(text.contains("Multiple spaces collapsed."), "got: {text}");
        assert!(!text.contains("do_not_include"), "script leaked: {text}");
        assert!(!text.contains("color: red"), "style leaked: {text}");
        assert!(!text.contains("Enable JS"), "noscript leaked: {text}");
        assert!(!text.contains("hidden comment"), "comment leaked: {text}");

        // UTF-8 safe truncation on multi-byte characters
        let unicode = "<p>Merhaba dünya 🚀 Fero</p>";
        let truncated = html_to_clean_text(unicode, 15);
        assert_eq!(truncated.chars().count(), 15);
        assert!(truncated.starts_with("Merhaba dünya "));
    }

    #[tokio::test]
    async fn web_fetch_live_axum_server_wraps_untrusted_content() {
        let app = Router::new().route(
            "/article",
            get(|| async {
                Html(
                    r#"<html>
                        <head><style>.hide{display:none}</style><script>alert(1)</script></head>
                        <body>
                            <h1>Local Test Page</h1>
                            <p>Hello from Fero &amp; Axum!</p>
                        </body>
                    </html>"#,
                )
            }),
        );

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind local axum test listener");
        let addr = listener.local_addr().expect("read local addr");
        let server_handle = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let provider = WebBrowseProvider::new(WebBrowseConfig {
            allow_private_ips: true,
            ..WebBrowseConfig::default()
        });

        assert_eq!(provider.capability(), CapabilityTag::WebBrowse);
        let spec_names: Vec<String> = provider.specs().into_iter().map(|s| s.name).collect();
        assert_eq!(spec_names, vec!["web_fetch", "web_search"]);

        let url = format!("http://{addr}/article");
        let output = provider
            .execute("web_fetch", &json!({ "url": url }), Path::new("."))
            .await
            .expect("web_fetch should succeed against local axum server");

        assert!(output.ok);
        assert_eq!(output.value["status"], 200);
        let content = output.value["content"]
            .as_str()
            .expect("content should be a string");
        assert!(
            content.starts_with(&format!("<<<UNTRUSTED_WEB_CONTENT url=\"{url}\">>>\n")),
            "missing opening boundary: {content}"
        );
        assert!(
            content.ends_with("\n<<<END_UNTRUSTED_WEB_CONTENT>>>"),
            "missing closing boundary: {content}"
        );
        assert!(content.contains("Local Test Page"), "got: {content}");
        assert!(
            content.contains("Hello from Fero & Axum!"),
            "got: {content}"
        );
        assert!(!content.contains("alert(1)"), "script leaked: {content}");
        assert!(!content.contains("display:none"), "style leaked: {content}");

        server_handle.abort();
    }
}
