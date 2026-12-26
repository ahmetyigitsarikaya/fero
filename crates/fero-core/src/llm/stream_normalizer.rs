//! Self-healing stream normalizer:
//! - Byte-safe UTF-8 carry buffer (prevents multi-byte char corruption across TCP chunks)
//! - RFC-compliant SSE framer (`\r\n` normalization, `event:` + `data:` + `[DONE]`)
//! - Stateful `<think>...</think>` / `<thought>...</thought>` XML tag parser with boundary holdback
//! - Tool-call JSON auto-repair, deterministic fallback IDs, and fenced tool-call extraction

use serde_json::Value;

/// Byte-level UTF-8 carry buffer so multi-byte characters split across TCP frames
/// never corrupt into `U+FFFD`.
#[derive(Default)]
pub struct Utf8CarryBuffer {
    carry: Vec<u8>,
}

impl Utf8CarryBuffer {
    pub fn push(&mut self, bytes: &[u8]) -> String {
        if self.carry.is_empty() {
            match std::str::from_utf8(bytes) {
                Ok(s) => return s.to_string(),
                Err(err) => {
                    let valid = err.valid_up_to();
                    let mut out = String::new();
                    if valid > 0 {
                        if let Ok(prefix) = std::str::from_utf8(&bytes[..valid]) {
                            out.push_str(prefix);
                        }
                    }
                    if err.error_len().is_none() {
                        self.carry.extend_from_slice(&bytes[valid..]);
                    } else if let Some(len) = err.error_len() {
                        out.push('\u{FFFD}');
                        out.push_str(&self.push(&bytes[valid + len..]));
                    }
                    return out;
                }
            }
        }

        self.carry.extend_from_slice(bytes);
        let mut out = String::new();
        loop {
            match std::str::from_utf8(&self.carry) {
                Ok(s) => {
                    out.push_str(s);
                    self.carry.clear();
                    break;
                }
                Err(err) => {
                    let valid = err.valid_up_to();
                    if valid > 0 {
                        if let Ok(prefix) = std::str::from_utf8(&self.carry[..valid]) {
                            out.push_str(prefix);
                        }
                    }
                    if let Some(len) = err.error_len() {
                        out.push('\u{FFFD}');
                        self.carry.drain(..valid + len);
                    } else {
                        self.carry.drain(..valid);
                        break;
                    }
                }
            }
        }
        out
    }

    pub fn flush(&mut self) -> String {
        if self.carry.is_empty() {
            return String::new();
        }
        let s = String::from_utf8_lossy(&self.carry).into_owned();
        self.carry.clear();
        s
    }
}

/// One parsed Server-Sent Event frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SseFrame {
    pub event: Option<String>,
    pub data: String,
}

/// Incremental SSE event framer supporting `\r\n` and `\n`, `event:` headers, and multi-line `data:`.
#[derive(Default)]
pub struct SseFramer {
    buf: String,
}

impl SseFramer {
    pub fn push(&mut self, text: &str) -> Vec<SseFrame> {
        let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
        self.buf.push_str(&normalized);
        let mut frames = Vec::new();

        while let Some(idx) = self.buf.find("\n\n") {
            let raw_event = self.buf[..idx].to_string();
            self.buf.drain(..idx + 2);
            if let Some(frame) = Self::parse_block(&raw_event) {
                frames.push(frame);
            }
        }
        frames
    }

    pub fn flush(&mut self) -> Vec<SseFrame> {
        if self.buf.trim().is_empty() {
            self.buf.clear();
            return Vec::new();
        }
        let raw = std::mem::take(&mut self.buf);
        Self::parse_block(&raw).into_iter().collect()
    }

    fn parse_block(block: &str) -> Option<SseFrame> {
        let mut event: Option<String> = None;
        let mut data_lines: Vec<String> = Vec::new();

        for line in block.lines() {
            if line.is_empty() || line.starts_with(':') {
                continue;
            }
            if let Some(ev) = line.strip_prefix("event:") {
                event = Some(ev.trim().to_string());
            } else if let Some(d) = line.strip_prefix("data:") {
                let d = d.strip_prefix(' ').unwrap_or(d);
                data_lines.push(d.to_string());
            }
        }

        if data_lines.is_empty() {
            return None;
        }
        Some(SseFrame {
            event,
            data: data_lines.join("\n"),
        })
    }
}

/// Stateful streaming parser separating inline `<think>...</think>` and `<thought>...</thought>`
/// blocks from visible text across arbitrary 1-byte or multi-byte chunk boundaries.
#[derive(Debug, Default)]
pub struct ThinkTagParser {
    in_think: Option<&'static str>, // closing tag when inside think block
    pending: String,
    strip_leading_ws_after_close: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ThinkSegment {
    Text(String),
    Reasoning(String),
}

const OPEN_TAGS: &[(&str, &str)] = &[
    ("<think>", "</think>"),
    ("<thought>", "</thought>"),
    ("<|thought|>", "<|/thought|>"),
];

impl ThinkTagParser {
    pub fn push(&mut self, chunk: &str) -> Vec<ThinkSegment> {
        self.pending.push_str(chunk);
        let mut out = Vec::new();

        loop {
            if let Some(close_tag) = self.in_think {
                if let Some(pos) = self.pending.find(close_tag) {
                    if pos > 0 {
                        out.push(ThinkSegment::Reasoning(self.pending[..pos].to_string()));
                    }
                    self.pending.drain(..pos + close_tag.len());
                    self.in_think = None;
                    self.strip_leading_ws_after_close = true;
                    continue;
                }
                let hold = trailing_prefix_len(&self.pending, &[close_tag]);
                let emit_len = self.pending.len().saturating_sub(hold);
                if emit_len > 0 {
                    out.push(ThinkSegment::Reasoning(
                        self.pending[..emit_len].to_string(),
                    ));
                    self.pending.drain(..emit_len);
                }
                break;
            } else {
                if self.strip_leading_ws_after_close {
                    let trimmed = self.pending.trim_start_matches(['\n', '\r']);
                    if trimmed.len() != self.pending.len() {
                        let diff = self.pending.len() - trimmed.len();
                        self.pending.drain(..diff);
                    }
                    if !self.pending.is_empty() {
                        self.strip_leading_ws_after_close = false;
                    }
                }

                // Find earliest open tag
                let mut earliest: Option<(usize, &str, &'static str)> = None;
                for &(open, close) in OPEN_TAGS {
                    if let Some(pos) = self.pending.find(open) {
                        if earliest.map(|e| pos < e.0).unwrap_or(true) {
                            earliest = Some((pos, open, close));
                        }
                    }
                }

                if let Some((pos, open, close)) = earliest {
                    if pos > 0 {
                        out.push(ThinkSegment::Text(self.pending[..pos].to_string()));
                    }
                    self.pending.drain(..pos + open.len());
                    self.in_think = Some(close);
                    continue;
                }

                let open_strs: Vec<&str> = OPEN_TAGS.iter().map(|(o, _)| *o).collect();
                let hold = trailing_prefix_len(&self.pending, &open_strs);
                let emit_len = self.pending.len().saturating_sub(hold);
                if emit_len > 0 {
                    out.push(ThinkSegment::Text(self.pending[..emit_len].to_string()));
                    self.pending.drain(..emit_len);
                }
                break;
            }
        }

        out
    }

    pub fn flush(&mut self) -> Vec<ThinkSegment> {
        if self.pending.is_empty() {
            return Vec::new();
        }
        let rest = std::mem::take(&mut self.pending);
        if self.in_think.is_some() {
            vec![ThinkSegment::Reasoning(rest)]
        } else {
            vec![ThinkSegment::Text(rest)]
        }
    }
}

/// Returns the length of the longest suffix of `haystack` that is a strict prefix
/// of any tag in `tags`. Guaranteed to lie on a valid UTF-8 char boundary because
/// all tags are pure ASCII.
fn trailing_prefix_len(haystack: &str, tags: &[&str]) -> usize {
    let max_len = tags.iter().map(|t| t.len()).max().unwrap_or(0);
    let check_max = haystack.len().min(max_len.saturating_sub(1));
    for len in (1..=check_max).rev() {
        if !haystack.is_char_boundary(haystack.len() - len) {
            continue;
        }
        let suffix = &haystack[haystack.len() - len..];
        if tags.iter().any(|t| t.starts_with(suffix)) {
            return len;
        }
    }
    0
}

/// Synthesize a deterministic fallback tool_call_id when a provider omits it.
/// When `mistral_compat` is true, returns an exact 9-character alphanumeric ID `[a-zA-Z0-9]{9}`.
pub fn synthesize_tool_call_id(index: u32, mistral_compat: bool) -> String {
    if mistral_compat {
        let base = format!("fc{index:07}");
        base.chars().take(9).collect()
    } else {
        format!("call_fero_{index}")
    }
}

/// Translate any tool_call_id into a valid 9-char alphanumeric Mistral ID.
pub fn normalize_mistral_tool_id(id: &str, fallback_index: usize) -> String {
    let alnum: String = id.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
    if alnum.len() == 9 {
        return alnum;
    }
    use sha2::Digest;
    let mut hasher = sha2::Sha256::new();
    hasher.update(id.as_bytes());
    hasher.update(fallback_index.to_le_bytes());
    let hex = format!("{:x}", hasher.finalize());
    hex.chars().take(9).collect()
}

/// Attempt to repair minor malformed JSON tool arguments (code fences, trailing commas,
/// unclosed quotes/braces). Returns the repaired JSON string if valid, or `Err(parse_error)`.
pub fn heal_tool_arguments(raw: &str) -> std::result::Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok("{}".into());
    }
    if serde_json::from_str::<Value>(trimmed).is_ok() {
        return Ok(trimmed.to_string());
    }

    // 1. Strip markdown code fences if present
    let mut candidate = trimmed.to_string();
    if candidate.starts_with("```") {
        if let Some(first_nl) = candidate.find('\n') {
            candidate = candidate[first_nl + 1..].to_string();
        }
        if let Some(end_fence) = candidate.rfind("```") {
            candidate.truncate(end_fence);
        }
        candidate = candidate.trim().to_string();
    }

    // 2. Trim leading prose before first '{'
    if !candidate.starts_with('{') {
        if let Some(start) = candidate.find('{') {
            candidate = candidate[start..].to_string();
        }
    }

    if serde_json::from_str::<Value>(&candidate).is_ok() {
        return Ok(candidate);
    }

    // 3. Remove trailing commas before '}' or ']'
    let no_trailing = remove_trailing_commas(&candidate);
    if serde_json::from_str::<Value>(&no_trailing).is_ok() {
        return Ok(no_trailing);
    }

    // 4. Balance unclosed string quotes, braces, and brackets
    let balanced = balance_json_delimiters(&no_trailing);
    if serde_json::from_str::<Value>(&balanced).is_ok() {
        return Ok(balanced);
    }

    let err = serde_json::from_str::<Value>(trimmed)
        .err()
        .map(|e| e.to_string())
        .unwrap_or_else(|| "invalid JSON".into());
    Err(err)
}

fn remove_trailing_commas(input: &str) -> String {
    let chars: Vec<char> = input.chars().collect();
    let mut out = String::with_capacity(input.len());
    let mut in_string = false;
    let mut escaped = false;

    for (i, &c) in chars.iter().enumerate() {
        if in_string {
            out.push(c);
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                in_string = false;
            }
            continue;
        }
        if c == '"' {
            in_string = true;
            out.push(c);
            continue;
        }
        if c == ',' {
            // Look ahead past whitespace for '}' or ']'
            let mut j = i + 1;
            while j < chars.len() && chars[j].is_whitespace() {
                j += 1;
            }
            if j < chars.len() && matches!(chars[j], '}' | ']') {
                continue;
            }
        }
        out.push(c);
    }
    out
}

fn balance_json_delimiters(input: &str) -> String {
    let mut out = input.to_string();
    let mut in_string = false;
    let mut escaped = false;
    let mut stack: Vec<char> = Vec::new();

    for c in input.chars() {
        if in_string {
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                in_string = false;
            }
            continue;
        }
        match c {
            '"' => in_string = true,
            '{' => stack.push('}'),
            '[' => stack.push(']'),
            '}' | ']' if stack.last() == Some(&c) => {
                stack.pop();
            }
            _ => {}
        }
    }

    if in_string {
        if escaped {
            out.push('\\');
        }
        out.push('"');
    }
    while let Some(close) = stack.pop() {
        out.push(close);
    }
    out
}

/// Extract fallback tool calls embedded in `<tool_call>{...}</tool_call>` or
/// ````tool_call\n{...}\n```` blocks for models without native tool-calling.
pub fn extract_fenced_tool_calls(text: &str) -> Vec<(String, String)> {
    let mut results = Vec::new();

    // Pattern 1: <tool_call>...</tool_call>
    let mut rest = text;
    while let Some(start) = rest.find("<tool_call>") {
        let after = &rest[start + "<tool_call>".len()..];
        if let Some(end) = after.find("</tool_call>") {
            let body = after[..end].trim();
            if let Some(parsed) = parse_fenced_tool_json(body) {
                results.push(parsed);
            }
            rest = &after[end + "</tool_call>".len()..];
        } else {
            break;
        }
    }

    // Pattern 2: ```tool_call ... ```
    if results.is_empty() {
        let mut rest2 = text;
        while let Some(start) = rest2.find("```tool_call") {
            let after = &rest2[start + "```tool_call".len()..];
            if let Some(end) = after.find("```") {
                let body = after[..end].trim();
                if let Some(parsed) = parse_fenced_tool_json(body) {
                    results.push(parsed);
                }
                rest2 = &after[end + 3..];
            } else {
                break;
            }
        }
    }

    results
}

fn parse_fenced_tool_json(body: &str) -> Option<(String, String)> {
    let healed = heal_tool_arguments(body).ok()?;
    let val: Value = serde_json::from_str(&healed).ok()?;
    let name = val.get("name")?.as_str()?.to_string();
    let args = match val.get("arguments").or_else(|| val.get("args")) {
        Some(Value::String(s)) => s.clone(),
        Some(v) => v.to_string(),
        None => "{}".into(),
    };
    Some((name, args))
}

/// Default reasoning token budget before the loop breaker aborts runaway thinking.
pub const DEFAULT_MAX_REASONING_TOKENS: u32 = 4096;

/// Reason a streaming output or reasoning trace was aborted by [`RepetitionLoopDetector`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoopBreakerTrigger {
    RepetitionLoop(String),
    ReasoningBudgetExceeded,
}

impl LoopBreakerTrigger {
    pub fn message(&self) -> String {
        match self {
            Self::RepetitionLoop(reason) => reason.clone(),
            Self::ReasoningBudgetExceeded => {
                "Reasoning token budget exceeded before producing a response".to_string()
            }
        }
    }
}

impl std::fmt::Display for LoopBreakerTrigger {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message())
    }
}

/// Streaming repetition / infinite-think-loop detector.
/// Detects when reasoning or text output repeats the same sentence/line/paragraph
/// consecutively (`>= 4` times), floods a sliding window (`>= 6` identical >=32-char lines),
/// repeats a `>= 40`-char block `>= 3` times, collapses into low-entropy n-gram repetition,
/// or exceeds `max_reasoning_tokens` so runaway `<think>` loops are aborted cleanly.
pub struct RepetitionLoopDetector {
    pending_line: String,
    recent_lines: std::collections::VecDeque<String>,
    last_line: String,
    consecutive_repeats: usize,
    rolling_buffer: String,
    max_reasoning_tokens: u32,
    reasoning_chars: usize,
}

impl Default for RepetitionLoopDetector {
    fn default() -> Self {
        Self {
            pending_line: String::new(),
            recent_lines: std::collections::VecDeque::new(),
            last_line: String::new(),
            consecutive_repeats: 0,
            rolling_buffer: String::new(),
            max_reasoning_tokens: DEFAULT_MAX_REASONING_TOKENS,
            reasoning_chars: 0,
        }
    }
}

impl RepetitionLoopDetector {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_max_reasoning_tokens(mut self, max_reasoning_tokens: u32) -> Self {
        self.max_reasoning_tokens = max_reasoning_tokens;
        self
    }

    pub fn max_reasoning_tokens(&self) -> u32 {
        self.max_reasoning_tokens
    }

    pub fn reasoning_tokens_estimated(&self) -> u32 {
        (self.reasoning_chars / 4) as u32
    }

    /// Observe a reasoning/thinking delta: tracks the reasoning token budget AND checks
    /// for repetition loops.
    pub fn observe_reasoning(&mut self, delta: &str) -> Option<LoopBreakerTrigger> {
        self.reasoning_chars = self.reasoning_chars.saturating_add(delta.len());
        if self.reasoning_tokens_estimated() > self.max_reasoning_tokens {
            return Some(LoopBreakerTrigger::ReasoningBudgetExceeded);
        }
        self.push(delta).map(LoopBreakerTrigger::RepetitionLoop)
    }

    /// Observe a visible text delta for repetition loops.
    pub fn observe_text(&mut self, delta: &str) -> Option<LoopBreakerTrigger> {
        self.push(delta).map(LoopBreakerTrigger::RepetitionLoop)
    }

    /// Feed a newly streamed reasoning/text delta. Returns `Some(reason)` if a repetition loop
    /// is detected and the stream should be aborted immediately.
    pub fn push(&mut self, delta: &str) -> Option<String> {
        self.pending_line.push_str(delta);
        self.rolling_buffer.push_str(delta);

        if self.rolling_buffer.len() > 6000 {
            let keep_from = self.rolling_buffer.len().saturating_sub(4500);
            let mut idx = keep_from;
            while idx < self.rolling_buffer.len() && !self.rolling_buffer.is_char_boundary(idx) {
                idx += 1;
            }
            self.rolling_buffer.drain(..idx);
        }

        // Guard against single-line runaway repetition without newlines (e.g. same phrase repeated inline)
        if self.pending_line.len() > 2400 {
            let tail = &self.pending_line[self.pending_line.len().saturating_sub(1200)..];
            let sentences: Vec<&str> = tail
                .split(['.', '!', '?'])
                .map(str::trim)
                .filter(|s| s.len() >= 28)
                .collect();
            if sentences.len() >= 5 {
                let last = sentences[sentences.len() - 1];
                let matches = sentences
                    .iter()
                    .rev()
                    .take(6)
                    .filter(|s| **s == last)
                    .count();
                if matches >= 4 {
                    return Some(format!(
                        "Reasoning/output entered a repetition loop (repeated phrase {}x)",
                        matches
                    ));
                }
            }
            // Keep tail bounded
            let keep_from = self.pending_line.len().saturating_sub(600);
            let mut idx = keep_from;
            while idx < self.pending_line.len() && !self.pending_line.is_char_boundary(idx) {
                idx += 1;
            }
            self.pending_line.drain(..idx);
        }

        while let Some(pos) = self.pending_line.find('\n') {
            let raw_line = self.pending_line[..pos].to_string();
            self.pending_line.drain(..pos + 1);
            let norm = normalize_block(&raw_line);
            if norm.len() < 24 {
                continue;
            }
            if norm == self.last_line {
                self.consecutive_repeats += 1;
            } else {
                self.last_line = norm.clone();
                self.consecutive_repeats = 1;
            }
            if self.consecutive_repeats >= 4 {
                return Some(format!(
                    "Reasoning/output repeated the same line {} consecutive times",
                    self.consecutive_repeats
                ));
            }
            if self.recent_lines.len() >= 24 {
                self.recent_lines.pop_front();
            }
            self.recent_lines.push_back(norm.clone());
            let window_hits = self.recent_lines.iter().filter(|l| **l == norm).count();
            if norm.len() >= 32 && window_hits >= 6 {
                return Some(format!(
                    "Reasoning/output looped on the same block {window_hits} times in recent window"
                ));
            }
        }

        if let Some(reason) = detect_repeated_block(&self.rolling_buffer) {
            return Some(reason);
        }
        if let Some(reason) = detect_ngram_repetition(&self.rolling_buffer) {
            return Some(reason);
        }

        None
    }
}

fn normalize_block(raw: &str) -> String {
    raw.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase()
}

fn detect_repeated_block(buffer: &str) -> Option<String> {
    if buffer.len() < 120 {
        return None;
    }

    // Check paragraph blocks separated by blank lines first, then sentence/line blocks.
    for splitter in [
        buffer.split("\n\n").collect::<Vec<_>>(),
        buffer.split(['.', '!', '?', '\n']).collect::<Vec<_>>(),
    ] {
        let mut counts: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
        for raw in splitter {
            let norm = normalize_block(raw);
            if norm.len() < 40 {
                continue;
            }
            let entry = counts.entry(norm).or_insert(0);
            *entry += 1;
            if *entry >= 3 {
                return Some(format!(
                    "Reasoning/output repeated a >=40-char block {} times",
                    *entry
                ));
            }
        }
    }

    None
}

fn detect_ngram_repetition(buffer: &str) -> Option<String> {
    if buffer.len() < 120 {
        return None;
    }
    let tail_start = buffer.len().saturating_sub(1000);
    let mut idx = tail_start;
    while idx < buffer.len() && !buffer.is_char_boundary(idx) {
        idx += 1;
    }
    let tail = &buffer[idx..];
    if tail.len() < 120 {
        return None;
    }

    let words: Vec<String> = tail
        .split_whitespace()
        .map(|w| {
            w.trim_matches(|c: char| !c.is_alphanumeric())
                .to_ascii_lowercase()
        })
        .filter(|w| !w.is_empty())
        .collect();

    if words.len() < 20 {
        return None;
    }

    let total_ngrams = words.len() - 2;
    let mut unique: std::collections::HashSet<(&str, &str, &str)> =
        std::collections::HashSet::with_capacity(total_ngrams);
    for window in words.windows(3) {
        unique.insert((&window[0], &window[1], &window[2]));
    }

    let unique_ratio = unique.len() as f64 / total_ngrams as f64;
    if unique_ratio < 0.35 {
        return Some(format!(
            "Reasoning/output entered an n-gram repetition loop (unique 3-gram ratio {:.2})",
            unique_ratio
        ));
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf8_carry_buffer_handles_split_turkish_and_emoji_bytes() {
        let mut buf = Utf8CarryBuffer::default();
        let src = "Merhaba dünya ğüşiöç 🚀";
        let bytes = src.as_bytes();
        let mut reassembled = String::new();
        for chunk in bytes.chunks(2) {
            reassembled.push_str(&buf.push(chunk));
        }
        reassembled.push_str(&buf.flush());
        assert_eq!(reassembled, src);
    }

    #[test]
    fn think_tag_parser_handles_1_to_3_char_chunks_without_leaking_tags() {
        let mut parser = ThinkTagParser::default();
        let stream = "<think>First step\nsecond step</think>\n\nFinal answer!";
        let mut text = String::new();
        let mut reasoning = String::new();

        for chunk in stream.as_bytes().chunks(2) {
            let s = std::str::from_utf8(chunk).unwrap();
            for seg in parser.push(s) {
                match seg {
                    ThinkSegment::Text(t) => text.push_str(&t),
                    ThinkSegment::Reasoning(r) => reasoning.push_str(&r),
                }
            }
        }
        for seg in parser.flush() {
            match seg {
                ThinkSegment::Text(t) => text.push_str(&t),
                ThinkSegment::Reasoning(r) => reasoning.push_str(&r),
            }
        }

        assert_eq!(reasoning, "First step\nsecond step");
        assert_eq!(text, "Final answer!");
    }

    #[test]
    fn heals_fenced_trailing_comma_and_unclosed_json_tool_args() {
        let raw = "```json\n{\"path\": \"src/main.rs\", \"content\": \"hello\",}\n```";
        let healed = heal_tool_arguments(raw).unwrap();
        let v: Value = serde_json::from_str(&healed).unwrap();
        assert_eq!(v["path"], "src/main.rs");

        let truncated = "{\"path\": \"a.txt\", \"content\": \"abc";
        let healed2 = heal_tool_arguments(truncated).unwrap();
        let v2: Value = serde_json::from_str(&healed2).unwrap();
        assert_eq!(v2["path"], "a.txt");
    }

    #[test]
    fn extracts_xml_fenced_tool_calls() {
        let text = "Let me check.\n<tool_call>{\"name\":\"list_dir\",\"arguments\":{\"path\":\".\"}}</tool_call>";
        let calls = extract_fenced_tool_calls(text);
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].0, "list_dir");
    }

    #[test]
    fn repetition_loop_detector_catches_repeated_thinking_lines_without_false_positives() {
        let mut det = RepetitionLoopDetector::new();
        assert!(det.push("Step 1: inspect src/server.js\n").is_none());
        assert!(det.push("Step 2: check route handlers\n").is_none());

        let loop_line = "SSE testi için server.address() undefined oluyor. Bu, server.listen callback'i ile ilgili.\n";
        assert!(det.push(loop_line).is_none());
        assert!(det.push(loop_line).is_none());
        assert!(det.push(loop_line).is_none());
        let tripped = det.push(loop_line);
        assert!(
            tripped.is_some(),
            "must detect >= 4 consecutive identical reasoning lines"
        );
    }

    #[test]
    fn repetition_loop_detector_catches_repeated_paragraph_blocks() {
        let mut det = RepetitionLoopDetector::new();
        let block =
            "We need to inspect the configuration parser and verify all edge cases carefully.";
        assert!(det.push(block).is_none());
        assert!(det.push("\n\n").is_none());
        assert!(det.push(block).is_none());
        assert!(det.push("\n\n").is_none());
        let tripped = det.push(block);
        assert!(
            tripped.is_some(),
            "must detect >= 40-char paragraph block repeated 3+ times"
        );
    }

    #[test]
    fn repetition_loop_detector_catches_ngram_repetition_without_false_positives() {
        let mut normal = RepetitionLoopDetector::new();
        let normal_prose = "First we read the Cargo manifest to verify workspace dependencies, \
            then we inspect the async state machine loop and check how SSE frames are parsed \
            before emitting tool calls to the sandbox runner.";
        assert!(normal.push(normal_prose).is_none());

        let mut det = RepetitionLoopDetector::new();
        let phrase = "checking the next token in the stream ";
        let mut tripped = None;
        for _ in 0..8 {
            if let Some(reason) = det.push(phrase) {
                tripped = Some(reason);
                break;
            }
        }
        assert!(
            tripped.is_some(),
            "must detect low-entropy n-gram repetition loop"
        );
    }

    #[test]
    fn repetition_loop_detector_enforces_reasoning_token_budget() {
        let mut det = RepetitionLoopDetector::new().with_max_reasoning_tokens(10);
        assert_eq!(det.max_reasoning_tokens(), 10);

        // 32 chars -> 8 estimated tokens (within budget of 10)
        assert_eq!(
            det.observe_reasoning("Analyzing the request carefully."),
            None
        );

        // +16 chars -> 48 chars total -> 12 estimated tokens (> 10 budget)
        let trigger = det.observe_reasoning(" Checking files.");
        assert_eq!(trigger, Some(LoopBreakerTrigger::ReasoningBudgetExceeded));
    }

    #[test]
    fn observe_reasoning_reports_repetition_loop_variant_before_budget_exhausted() {
        let mut det = RepetitionLoopDetector::new().with_max_reasoning_tokens(4096);
        let line = "Checking the exact same line.\n";
        assert_eq!(det.observe_reasoning(line), None);
        assert_eq!(det.observe_reasoning(line), None);
        assert_eq!(det.observe_reasoning(line), None);
        let trigger = det.observe_reasoning(line);
        assert!(matches!(
            trigger,
            Some(LoopBreakerTrigger::RepetitionLoop(_))
        ));
    }
}
