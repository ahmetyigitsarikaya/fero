//! Speech text sanitization and streaming sentence chunking.
//!
//! Ensures `<think>`/`<thought>` reasoning blocks, leaked tool-call artifacts,
//! Markdown syntax, and (optionally) fenced code blocks are never spoken aloud,
//! while splitting completed sentences cleanly without breaking on versions,
//! file paths, decimal numbers, or common abbreviations.

/// Stateless sanitizer converting LLM Markdown output into natural spoken text.
pub struct SpeechTextSanitizer;

const CODE_BLOCK_NOTE: &str = "Kod değişikliğini ekranda paylaştım.";
const MIN_SENTENCE_CHARS: usize = 20;

impl SpeechTextSanitizer {
    /// Sanitize `raw` text for speech synthesis.
    pub fn sanitize(raw: &str, read_code_blocks: bool) -> String {
        sanitize_for_speech(raw, read_code_blocks)
    }
}

/// Sanitize `raw` LLM output for TTS playback.
pub fn sanitize_for_speech(raw: &str, read_code_blocks: bool) -> String {
    sanitize_internal(raw, read_code_blocks, true)
}

fn sanitize_internal(raw: &str, read_code_blocks: bool, emit_code_note: bool) -> String {
    if raw.trim().is_empty() {
        return String::new();
    }

    // 1. Strip <think>...</think> and <thought>...</thought> blocks.
    let without_think = strip_tag_block(raw, "think");
    let without_thought = strip_tag_block(&without_think, "thought");

    // 2. Strip leaked XML/JSON tool-call artifacts.
    let without_tools = strip_tool_artifacts(&without_thought);

    // 3. Handle fenced code blocks (```...```).
    let (without_code, saw_code_block) = process_code_blocks(&without_tools, read_code_blocks);

    // 4. Strip Markdown formatting line-by-line and inline.
    let cleaned = strip_markdown(&without_code);
    let collapsed = collapse_whitespace(&cleaned);

    if emit_code_note && saw_code_block && !read_code_blocks && collapsed.chars().count() < 24 {
        if collapsed.is_empty() {
            return CODE_BLOCK_NOTE.to_string();
        }
        return format!("{collapsed} {CODE_BLOCK_NOTE}");
    }

    collapsed
}

fn strip_tag_block(input: &str, tag: &str) -> String {
    let open_pat = format!("<{tag}");
    let close_pat = format!("</{tag}>");
    let lower = input.to_ascii_lowercase();
    let mut out = String::with_capacity(input.len());
    let mut cursor = 0;

    while cursor < input.len() {
        let Some(rel_open) = lower[cursor..].find(&open_pat) else {
            out.push_str(&input[cursor..]);
            break;
        };
        let open_idx = cursor + rel_open;
        let after_open = open_idx + open_pat.len();
        // Verify tag boundary (`>` or whitespace) so `<thinking>` isn't mismatched unless exact.
        let valid_tag = input[after_open..]
            .chars()
            .next()
            .map(|c| c == '>' || c.is_whitespace())
            .unwrap_or(false);
        if !valid_tag {
            out.push_str(&input[cursor..after_open]);
            cursor = after_open;
            continue;
        }

        out.push_str(&input[cursor..open_idx]);
        let Some(rel_gt) = input[after_open..].find('>') else {
            // Unclosed tag at end of buffer: drop remainder.
            break;
        };
        let body_start = after_open + rel_gt + 1;
        if let Some(rel_close) = lower[body_start..].find(&close_pat) {
            cursor = body_start + rel_close + close_pat.len();
        } else {
            // Unclosed block: drop remainder.
            break;
        }
    }

    out
}

fn strip_tool_artifacts(input: &str) -> String {
    let mut current = strip_tag_block(input, "tool_call");
    current = strip_tag_block(&current, "tool_use");
    current = strip_tag_block(&current, "function_calls");

    // Also drop standalone single-line JSON tool-call objects if leaked.
    let mut lines = Vec::new();
    for line in current.lines() {
        let trimmed = line.trim();
        let looks_like_tool_json = trimmed.starts_with('{')
            && trimmed.ends_with('}')
            && (trimmed.contains("\"tool\"")
                || trimmed.contains("\"tool_call\"")
                || (trimmed.contains("\"name\"") && trimmed.contains("\"arguments\"")));
        if !looks_like_tool_json {
            lines.push(line);
        }
    }
    lines.join("\n")
}

fn process_code_blocks(input: &str, read_code_blocks: bool) -> (String, bool) {
    let mut out = String::with_capacity(input.len());
    let mut saw_code = false;
    let mut rest = input;

    while let Some(start) = rest.find("```") {
        out.push_str(&rest[..start]);
        saw_code = true;
        let after_fence = &rest[start + 3..];
        if let Some(end) = after_fence.find("```") {
            if read_code_blocks {
                let block = &after_fence[..end];
                // Skip optional language tag on the opening fence line.
                let body = block.find('\n').map(|nl| &block[nl + 1..]).unwrap_or(block);
                out.push(' ');
                out.push_str(body.trim());
                out.push(' ');
            }
            rest = &after_fence[end + 3..];
        } else {
            // Unclosed fence at end of input.
            if read_code_blocks {
                let body = after_fence
                    .find('\n')
                    .map(|nl| &after_fence[nl + 1..])
                    .unwrap_or(after_fence);
                out.push(' ');
                out.push_str(body.trim());
            }
            rest = "";
            break;
        }
    }
    out.push_str(rest);

    (out, saw_code)
}

fn strip_markdown(input: &str) -> String {
    let mut out = Vec::new();
    for line in input.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        // Skip markdown table separator rows like |---|---|
        if trimmed.starts_with('|')
            && trimmed
                .chars()
                .all(|c| matches!(c, '|' | '-' | ':' | ' ' | '\t'))
        {
            continue;
        }
        // Skip horizontal rules
        if trimmed.len() >= 3
            && (trimmed.chars().all(|c| c == '-' || c == ' ')
                || trimmed.chars().all(|c| c == '*' || c == ' '))
        {
            continue;
        }

        // Strip heading hashes (`### Title` -> `Title`)
        let mut s = trimmed.trim_start_matches('#').trim_start();
        // Strip blockquote marker
        while let Some(after) = s.strip_prefix('>') {
            s = after.trim_start();
        }
        // Strip unordered list prefixes (`- `, `* `, `+ `)
        if let Some(after) = s
            .strip_prefix("- ")
            .or_else(|| s.strip_prefix("* "))
            .or_else(|| s.strip_prefix("+ "))
        {
            s = after.trim_start();
        }

        let inline_cleaned = strip_inline_markdown(s);
        if !inline_cleaned.trim().is_empty() {
            out.push(inline_cleaned);
        }
    }
    out.join(" ")
}

fn strip_inline_markdown(input: &str) -> String {
    // Convert `[label](url)` and `![alt](url)` -> `label`/`alt`
    let mut with_links = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(open_bracket) = rest.find('[') {
        let is_image = open_bracket > 0 && rest.as_bytes()[open_bracket - 1] == b'!';
        let prefix_end = if is_image {
            open_bracket - 1
        } else {
            open_bracket
        };
        if let Some(close_bracket_rel) = rest[open_bracket + 1..].find(']') {
            let close_bracket = open_bracket + 1 + close_bracket_rel;
            let after_bracket = &rest[close_bracket + 1..];
            if let Some(after_paren) = after_bracket.strip_prefix('(') {
                if let Some(close_paren_rel) = after_paren.find(')') {
                    with_links.push_str(&rest[..prefix_end]);
                    with_links.push_str(&rest[open_bracket + 1..close_bracket]);
                    rest = &after_paren[close_paren_rel + 1..];
                    continue;
                }
            }
        }
        with_links.push_str(&rest[..open_bracket + 1]);
        rest = &rest[open_bracket + 1..];
    }
    with_links.push_str(rest);

    // Strip bold/italic/strikethrough/inline-code/table-pipe markers.
    let mut out = String::with_capacity(with_links.len());
    let chars: Vec<char> = with_links.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        match c {
            '`' | '*' | '~' => {
                i += 1;
            }
            '|' => {
                out.push(' ');
                i += 1;
            }
            '_' => {
                // Only strip `__` or boundary `_` so `snake_case` stays intact.
                let next_is_underscore = i + 1 < chars.len() && chars[i + 1] == '_';
                let prev_alnum = i > 0 && chars[i - 1].is_alphanumeric();
                let next_alnum = i + 1 < chars.len() && chars[i + 1].is_alphanumeric();
                if next_is_underscore || !(prev_alnum && next_alnum) {
                    i += 1;
                } else {
                    out.push(c);
                    i += 1;
                }
            }
            _ => {
                out.push(c);
                i += 1;
            }
        }
    }
    out
}

fn collapse_whitespace(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut prev_space = true;
    for ch in input.chars() {
        if ch.is_whitespace() {
            if !prev_space {
                out.push(' ');
                prev_space = true;
            }
        } else {
            out.push(ch);
            prev_space = false;
        }
    }
    if out.ends_with(' ') {
        out.pop();
    }
    out
}

/// Stateful streaming sentence chunker for incremental LLM token deltas.
#[derive(Debug, Default)]
pub struct SentenceSpeechChunker {
    raw_buf: String,
    speech_buf: String,
    in_think: bool,
    think_tag: &'static str,
    in_code_block: bool,
    saw_code_block: bool,
    emitted_chars: usize,
}

impl SentenceSpeechChunker {
    pub fn new() -> Self {
        Self::default()
    }

    /// Reset all internal streaming state.
    pub fn reset(&mut self) {
        self.raw_buf.clear();
        self.speech_buf.clear();
        self.in_think = false;
        self.think_tag = "";
        self.in_code_block = false;
        self.saw_code_block = false;
        self.emitted_chars = 0;
    }

    /// Push an incremental text delta and return any newly completed spoken sentences.
    pub fn push_delta(&mut self, delta: &str, read_code_blocks: bool) -> Vec<String> {
        if !delta.is_empty() {
            self.raw_buf.push_str(delta);
        }
        self.drain_raw_buf(read_code_blocks, false);
        self.extract_completed_sentences(read_code_blocks)
    }

    /// Flush any remaining buffered text at the end of a turn.
    pub fn flush(&mut self, read_code_blocks: bool) -> Option<String> {
        self.drain_raw_buf(read_code_blocks, true);
        let remaining = std::mem::take(&mut self.speech_buf);
        let mut cleaned = sanitize_internal(&remaining, read_code_blocks, false);

        if self.saw_code_block
            && !read_code_blocks
            && (self.emitted_chars + cleaned.chars().count()) < 24
        {
            if cleaned.is_empty() {
                cleaned = CODE_BLOCK_NOTE.to_string();
            } else {
                cleaned = format!("{cleaned} {CODE_BLOCK_NOTE}");
            }
        }

        self.reset();
        if cleaned.is_empty() {
            None
        } else {
            Some(cleaned)
        }
    }

    fn drain_raw_buf(&mut self, read_code_blocks: bool, final_flush: bool) {
        loop {
            if self.raw_buf.is_empty() {
                break;
            }

            if self.in_think {
                let close_tag = if self.think_tag == "thought" {
                    "</thought>"
                } else {
                    "</think>"
                };
                let lower = self.raw_buf.to_ascii_lowercase();
                if let Some(idx) = lower.find(close_tag) {
                    self.raw_buf.drain(..idx + close_tag.len());
                    self.in_think = false;
                    self.think_tag = "";
                    continue;
                }
                if !final_flush {
                    // Keep at most `close_tag.len() - 1` trailing bytes in case the closing tag is split.
                    let keep = trailing_partial_tag_len(&lower, &[close_tag]);
                    let drop_len = self.raw_buf.len().saturating_sub(keep);
                    let safe_drop = floor_char_boundary(&self.raw_buf, drop_len);
                    self.raw_buf.drain(..safe_drop);
                } else {
                    self.raw_buf.clear();
                }
                break;
            }

            if self.in_code_block {
                if let Some(idx) = self.raw_buf.find("```") {
                    let inside = self.raw_buf[..idx].to_string();
                    self.raw_buf.drain(..idx + 3);
                    self.in_code_block = false;
                    if read_code_blocks {
                        self.speech_buf.push_str(&inside);
                        self.speech_buf.push(' ');
                    }
                    continue;
                }
                if !final_flush {
                    let keep = trailing_partial_tag_len(&self.raw_buf, &["```"]);
                    let drop_len = self.raw_buf.len().saturating_sub(keep);
                    let safe_drop = floor_char_boundary(&self.raw_buf, drop_len);
                    if safe_drop > 0 {
                        if read_code_blocks {
                            self.speech_buf.push_str(&self.raw_buf[..safe_drop]);
                        }
                        self.raw_buf.drain(..safe_drop);
                    }
                } else {
                    if read_code_blocks {
                        self.speech_buf.push_str(&self.raw_buf);
                    }
                    self.raw_buf.clear();
                }
                break;
            }

            // Normal text state: look for earliest `<think>`, `<thought>`, or ```
            let lower = self.raw_buf.to_ascii_lowercase();
            let think_pos = lower.find("<think>");
            let thought_pos = lower.find("<thought>");
            let code_pos = self.raw_buf.find("```");

            let earliest = [
                think_pos.map(|p| (p, "think")),
                thought_pos.map(|p| (p, "thought")),
                code_pos.map(|p| (p, "code")),
            ]
            .into_iter()
            .flatten()
            .min_by_key(|(pos, _)| *pos);

            if let Some((pos, kind)) = earliest {
                if pos > 0 {
                    self.speech_buf.push_str(&self.raw_buf[..pos]);
                }
                match kind {
                    "think" => {
                        self.raw_buf.drain(..pos + "<think>".len());
                        self.in_think = true;
                        self.think_tag = "think";
                    }
                    "thought" => {
                        self.raw_buf.drain(..pos + "<thought>".len());
                        self.in_think = true;
                        self.think_tag = "thought";
                    }
                    _ => {
                        self.raw_buf.drain(..pos + 3);
                        self.in_code_block = true;
                        self.saw_code_block = true;
                    }
                }
                continue;
            }

            if !final_flush {
                let keep = trailing_partial_tag_len(&lower, &["<think>", "<thought>", "```"]);
                let safe_emit = floor_char_boundary(&self.raw_buf, self.raw_buf.len() - keep);
                if safe_emit > 0 {
                    self.speech_buf.push_str(&self.raw_buf[..safe_emit]);
                    self.raw_buf.drain(..safe_emit);
                }
            } else {
                self.speech_buf.push_str(&self.raw_buf);
                self.raw_buf.clear();
            }
            break;
        }
    }

    fn extract_completed_sentences(&mut self, read_code_blocks: bool) -> Vec<String> {
        let mut out = Vec::new();
        while let Some(split_idx) = find_sentence_split(&self.speech_buf) {
            let prefix = self.speech_buf[..split_idx].to_string();
            let rest = self.speech_buf[split_idx..].trim_start().to_string();
            self.speech_buf = rest;

            let cleaned = sanitize_internal(&prefix, read_code_blocks, false);
            if !cleaned.is_empty() {
                self.emitted_chars += cleaned.chars().count();
                out.push(cleaned);
            }
        }
        out
    }
}

fn trailing_partial_tag_len(haystack: &str, patterns: &[&str]) -> usize {
    let mut max_keep = 0usize;
    for pat in patterns {
        let max_check = (pat.len().saturating_sub(1)).min(haystack.len());
        for len in 1..=max_check {
            let suffix_start = haystack.len() - len;
            if haystack.is_char_boundary(suffix_start) && pat.starts_with(&haystack[suffix_start..])
            {
                max_keep = max_keep.max(len);
            }
        }
    }
    max_keep
}

fn floor_char_boundary(s: &str, mut idx: usize) -> usize {
    idx = idx.min(s.len());
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

fn find_sentence_split(buf: &str) -> Option<usize> {
    let bytes = buf.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        // Paragraph boundary `\n\n`
        if bytes[i] == b'\n' && i + 1 < bytes.len() && bytes[i + 1] == b'\n' {
            if buf[..i].trim().chars().count() >= MIN_SENTENCE_CHARS {
                return Some(i + 2);
            }
            i += 2;
            continue;
        }

        let b = bytes[i];
        if matches!(b, b'.' | b'!' | b'?') {
            let after_idx = i + 1;
            // Must be followed by whitespace (or closing quote/paren + whitespace) to be a sentence end.
            // This immediately guards `v1.2`, `v2.1`, `src/db.js`, `3.14`, `e.g.` (middle dot).
            let followed_by_boundary = if after_idx >= bytes.len() {
                false // wait for next token/whitespace in streaming mode
            } else {
                let next_ch = buf[after_idx..].chars().next();
                match next_ch {
                    Some(c) if c.is_whitespace() => true,
                    Some(ch) if ch == '"' || ch == '\'' || ch == ')' || ch == ']' => buf
                        [after_idx + ch.len_utf8()..]
                        .chars()
                        .next()
                        .map(|c2| c2.is_whitespace())
                        .unwrap_or(false),
                    _ => false,
                }
            };

            if followed_by_boundary {
                let is_abbrev = b == b'.' && is_abbreviation_before_dot(&buf[..i]);
                if !is_abbrev && buf[..after_idx].trim().chars().count() >= MIN_SENTENCE_CHARS {
                    return Some(after_idx);
                }
            }
        }

        i += buf[i..].chars().next().map(|c| c.len_utf8()).unwrap_or(1);
    }
    None
}

fn is_abbreviation_before_dot(prefix: &str) -> bool {
    let token = prefix
        .split_whitespace()
        .last()
        .unwrap_or("")
        .trim_matches(|c: char| matches!(c, '(' | '[' | '"' | '\''));
    if token.is_empty() {
        return true;
    }

    // Numbered list item like `1.` or `12.`
    if token.chars().all(|c| c.is_ascii_digit()) {
        return true;
    }

    // Single letter initial like `A.`
    if token.chars().count() == 1 && token.chars().all(|c| c.is_alphabetic()) {
        return true;
    }

    let lower = token.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "dr" | "prof"
            | "mr"
            | "mrs"
            | "ms"
            | "st"
            | "sr"
            | "jr"
            | "vb"
            | "ör"
            | "örn"
            | "bkz"
            | "vs"
            | "etc"
            | "e.g"
            | "i.e"
            | "eg"
            | "ie"
            | "fig"
            | "eq"
            | "no"
            | "vol"
            | "pp"
            | "inc"
            | "ltd"
            | "co"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_think_and_thought_blocks_completely() {
        let raw =
            "<think>gizli akıl yürütme</think>Merhaba! <thought>another thought</thought>Nasılsın?";
        let cleaned = sanitize_for_speech(raw, false);
        assert_eq!(cleaned, "Merhaba! Nasılsın?");
    }

    #[test]
    fn skips_code_blocks_when_disabled_and_adds_note_if_short() {
        let raw = "İşte kod:\n```rust\nfn main() { println!(\"hi\"); }\n```";
        let cleaned = sanitize_for_speech(raw, false);
        assert_eq!(cleaned, "İşte kod: Kod değişikliğini ekranda paylaştım.");

        let raw_only_code = "```js\nconsole.log(1);\n```";
        assert_eq!(
            sanitize_for_speech(raw_only_code, false),
            "Kod değişikliğini ekranda paylaştım."
        );
    }

    #[test]
    fn cleans_markdown_formatting() {
        let raw = "### Başlık\n- **Kalın** ve `satır içi` [bağlantı](https://example.com) metni.\n| Col1 | Col2 |\n|---|---|\n| A | B |";
        let cleaned = sanitize_for_speech(raw, false);
        assert!(!cleaned.contains("**"));
        assert!(!cleaned.contains('`'));
        assert!(!cleaned.contains("https://"));
        assert!(cleaned.contains("Kalın ve satır içi bağlantı metni."));
    }

    #[test]
    fn chunker_does_not_split_on_paths_versions_or_abbreviations() {
        let mut chunker = SentenceSpeechChunker::new();
        let text = "Dr. Ahmet ile v2.1 sürümünü src/db.js dosyasında vb. yerlerde 3.14 oranıyla güncelledik. Şimdi testleri çalıştırıyoruz. ";
        let mut chunks = chunker.push_delta(text, false);
        if let Some(tail) = chunker.flush(false) {
            chunks.push(tail);
        }
        assert_eq!(chunks.len(), 2);
        assert_eq!(
            chunks[0],
            "Dr. Ahmet ile v2.1 sürümünü src/db.js dosyasında vb. yerlerde 3.14 oranıyla güncelledik."
        );
        assert_eq!(chunks[1], "Şimdi testleri çalıştırıyoruz.");
    }

    #[test]
    fn chunker_handles_split_think_and_code_fences_across_deltas() {
        let mut chunker = SentenceSpeechChunker::new();
        let deltas = [
            "<thi",
            "nk>hidden reasoning",
            " still hidden</thi",
            "nk>Bu ilk cümle oldukça ",
            "uzun ve net bir cümledir. ",
            "``",
            "`rust\nlet x = 42;\n``",
            "`\n",
            "İkinci cümle de burada tamamlanıyor.",
        ];
        let mut chunks = Vec::new();
        for d in deltas {
            chunks.extend(chunker.push_delta(d, false));
        }
        if let Some(tail) = chunker.flush(false) {
            chunks.push(tail);
        }
        assert_eq!(chunks.len(), 2);
        assert_eq!(chunks[0], "Bu ilk cümle oldukça uzun ve net bir cümledir.");
        assert_eq!(chunks[1], "İkinci cümle de burada tamamlanıyor.");
    }
}
