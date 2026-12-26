//! Native Google Gemini API (`streamGenerateContent?alt=sse`) adapter with
//! `x-goog-api-key` auth, `thinkingConfig`, `thought: true` reasoning parts,
//! `functionCall`/`functionResponse` round-trips, schema sanitization, and usage metadata.

use std::pin::Pin;

use async_trait::async_trait;
use fero_protocol::{ProviderConfig, ThinkLevel};
use futures_util::{Stream, StreamExt};
use reqwest::Client;
use serde_json::Value;

use super::catalog::{build_http_client, resolve_api_key};
use super::stream_normalizer::{synthesize_tool_call_id, SseFramer, Utf8CarryBuffer};
use super::types::{LlmChunk, LlmProvider, LlmRequest};
use crate::error::{CoreError, Result};
use crate::telemetry::redact_secrets;

pub struct GeminiProvider {
    client: Client,
    config: ProviderConfig,
}

impl GeminiProvider {
    pub fn new(config: ProviderConfig) -> Result<Self> {
        Ok(Self {
            client: build_http_client(180)?,
            config,
        })
    }

    fn base_url(&self) -> String {
        self.config
            .base_url
            .clone()
            .unwrap_or_else(|| "https://generativelanguage.googleapis.com".into())
    }

    fn api_key(&self) -> Result<String> {
        resolve_api_key(&self.config).ok_or_else(|| {
            let env_hint = self
                .config
                .api_key_env
                .as_deref()
                .unwrap_or("GEMINI_API_KEY");
            CoreError::LlmProvider(format!(
                "missing API key for Gemini provider '{}': set {env_hint} or save key in provider settings",
                self.config.id
            ))
        })
    }

    /// Recursively strip JSON Schema keys unsupported by Gemini (`additionalProperties`, `$schema`, `default`, `title`, `const`, `$defs`).
    fn sanitize_schema(val: &Value) -> Value {
        match val {
            Value::Object(map) => {
                let mut out = serde_json::Map::new();
                for (k, v) in map {
                    if matches!(
                        k.as_str(),
                        "additionalProperties"
                            | "$schema"
                            | "default"
                            | "title"
                            | "const"
                            | "$defs"
                    ) {
                        continue;
                    }
                    out.insert(k.clone(), Self::sanitize_schema(v));
                }
                Value::Object(out)
            }
            Value::Array(arr) => Value::Array(arr.iter().map(Self::sanitize_schema).collect()),
            other => other.clone(),
        }
    }

    fn build_body(&self, request: &LlmRequest) -> Value {
        let mut contents: Vec<Value> = Vec::new();
        for msg in &request.messages {
            match msg.role.as_str() {
                "user" => {
                    let mut parts: Vec<Value> = Vec::new();
                    if msg.images.is_empty() {
                        parts.push(serde_json::json!({
                            "text": msg.content.clone().unwrap_or_default(),
                        }));
                    } else {
                        if let Some(ref txt) = msg.content {
                            if !txt.is_empty() {
                                parts.push(serde_json::json!({ "text": txt }));
                            }
                        }
                        for img in &msg.images {
                            parts.push(serde_json::json!({
                                "inlineData": {
                                    "mimeType": img.mime_type,
                                    "data": img.base64_data,
                                }
                            }));
                        }
                    }
                    contents.push(serde_json::json!({
                        "role": "user",
                        "parts": parts,
                    }));
                }
                "assistant" => {
                    let mut parts: Vec<Value> = Vec::new();
                    if let Some(ref txt) = msg.content {
                        if !txt.is_empty() {
                            parts.push(serde_json::json!({ "text": txt }));
                        }
                    }
                    for tc in &msg.tool_calls {
                        let args: Value = serde_json::from_str(&tc.arguments)
                            .unwrap_or_else(|_| serde_json::json!({}));
                        parts.push(serde_json::json!({
                            "functionCall": {
                                "name": tc.name,
                                "args": args,
                            }
                        }));
                    }
                    if !parts.is_empty() {
                        contents.push(serde_json::json!({
                            "role": "model",
                            "parts": parts,
                        }));
                    }
                }
                "tool" => {
                    let resp_val: Value = msg
                        .content
                        .as_deref()
                        .and_then(|s| serde_json::from_str(s).ok())
                        .unwrap_or_else(|| {
                            serde_json::json!({ "result": msg.content.clone().unwrap_or_default() })
                        });
                    let name = msg
                        .tool_call_id
                        .clone()
                        .unwrap_or_else(|| "tool_response".into());
                    contents.push(serde_json::json!({
                        "role": "user",
                        "parts": [{
                            "functionResponse": {
                                "name": name,
                                "response": resp_val,
                            }
                        }],
                    }));
                }
                _ => {}
            }
        }

        let mut gen_cfg = serde_json::Map::new();
        gen_cfg.insert("temperature".into(), serde_json::json!(request.temperature));
        gen_cfg.insert(
            "maxOutputTokens".into(),
            serde_json::json!(request.max_tokens),
        );

        if request.think_level != ThinkLevel::Off {
            let budget: u32 = request
                .max_thinking_tokens
                .unwrap_or(match request.think_level {
                    ThinkLevel::Low => 1024,
                    ThinkLevel::Medium => 4096,
                    ThinkLevel::High => 10240,
                    ThinkLevel::Off => 0,
                });
            gen_cfg.insert(
                "thinkingConfig".into(),
                serde_json::json!({
                    "includeThoughts": true,
                    "thinkingBudget": budget,
                }),
            );
        }

        let mut body = serde_json::Map::new();
        body.insert("contents".into(), Value::Array(contents));
        body.insert("generationConfig".into(), Value::Object(gen_cfg));

        if let Some(ref sys) = request.system {
            if !sys.is_empty() {
                body.insert(
                    "systemInstruction".into(),
                    serde_json::json!({ "parts": [{ "text": sys }] }),
                );
            }
        }

        if !request.tools.is_empty() && self.config.supports_tools.unwrap_or(true) {
            let decls: Vec<Value> = request
                .tools
                .iter()
                .map(|t| {
                    serde_json::json!({
                        "name": t.name,
                        "description": t.description,
                        "parameters": Self::sanitize_schema(&t.parameters),
                    })
                })
                .collect();
            body.insert(
                "tools".into(),
                serde_json::json!([{ "functionDeclarations": decls }]),
            );
        }

        Value::Object(body)
    }

    fn extract_chunks_from_payload(json: &Value, call_counter: &mut u32) -> Vec<LlmChunk> {
        let mut out = Vec::new();
        if let Some(parts) = json
            .pointer("/candidates/0/content/parts")
            .and_then(|p| p.as_array())
        {
            for part in parts {
                let is_thought = part
                    .get("thought")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                if let Some(txt) = part.get("text").and_then(|v| v.as_str()) {
                    if !txt.is_empty() {
                        if is_thought {
                            out.push(LlmChunk::ReasoningDelta {
                                text: txt.to_string(),
                            });
                        } else {
                            out.push(LlmChunk::TextDelta {
                                text: txt.to_string(),
                            });
                        }
                    }
                }
                if let Some(fc) = part.get("functionCall") {
                    let name = fc
                        .get("name")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                    let args = fc
                        .get("args")
                        .map(|v| v.to_string())
                        .unwrap_or_else(|| "{}".into());
                    let id = synthesize_tool_call_id(*call_counter, false);
                    *call_counter += 1;
                    out.push(LlmChunk::ToolCallComplete {
                        id,
                        name,
                        arguments: args,
                    });
                }
            }
        }

        if let Some(u) = json.get("usageMetadata") {
            let prompt = u
                .get("promptTokenCount")
                .and_then(|v| v.as_u64())
                .unwrap_or(0) as u32;
            let candidates = u
                .get("candidatesTokenCount")
                .and_then(|v| v.as_u64())
                .unwrap_or(0) as u32;
            let total = u
                .get("totalTokenCount")
                .and_then(|v| v.as_u64())
                .unwrap_or((prompt + candidates) as u64) as u32;
            if prompt > 0 || candidates > 0 || total > 0 {
                out.push(LlmChunk::Usage {
                    prompt_tokens: prompt,
                    completion_tokens: candidates,
                    total_tokens: total,
                });
            }
        }
        out
    }
}

#[async_trait]
impl LlmProvider for GeminiProvider {
    fn name(&self) -> &str {
        &self.config.id
    }

    async fn complete_stream(
        &self,
        request: LlmRequest,
    ) -> Result<Pin<Box<dyn Stream<Item = Result<LlmChunk>> + Send>>> {
        let base = self.base_url();
        let trimmed = base.trim_end_matches('/');
        let model = request
            .model
            .strip_prefix("models/")
            .unwrap_or(&request.model);
        let url = if request.stream {
            format!("{trimmed}/v1beta/models/{model}:streamGenerateContent?alt=sse")
        } else {
            format!("{trimmed}/v1beta/models/{model}:generateContent")
        };
        let key = self.api_key()?;
        let body = self.build_body(&request);

        let mut req = self
            .client
            .post(&url)
            .header("x-goog-api-key", &key)
            .json(&body);
        for (k, v) in &self.config.extra_headers {
            req = req.header(k.as_str(), v.as_str());
        }

        let resp = req.send().await.map_err(|e| {
            CoreError::LlmProvider(redact_secrets(&format!("Gemini request failed: {e}")))
        })?;

        if !resp.status().is_success() {
            let status = resp.status();
            let retry_after = resp
                .headers()
                .get("retry-after")
                .and_then(|v| v.to_str().ok())
                .map(String::from);
            let text = resp.text().await.unwrap_or_default();
            let suffix = retry_after
                .map(|ra| format!(" [retry-after={ra}]"))
                .unwrap_or_default();
            return Err(CoreError::LlmProvider(redact_secrets(&format!(
                "HTTP {}{}: {}",
                status.as_u16(),
                suffix,
                text
            ))));
        }

        let content_type = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_ascii_lowercase();
        if !request.stream || content_type.contains("application/json") {
            let json: Value = resp.json().await.map_err(|e| {
                CoreError::LlmProvider(redact_secrets(&format!("Gemini JSON parse error: {e}")))
            })?;
            let mut counter = 0u32;
            let mut chunks = Self::extract_chunks_from_payload(&json, &mut counter);
            chunks.push(LlmChunk::Done {
                finish_reason: "STOP".into(),
            });
            return Ok(Box::pin(futures_util::stream::iter(
                chunks.into_iter().map(Ok),
            )));
        }

        let byte_stream = resp.bytes_stream();
        let assembler = GeminiSseAssembler::default();
        let chunk_stream = futures_util::stream::unfold(
            (byte_stream, assembler, Vec::<LlmChunk>::new(), false),
            |(mut stream, mut asm, mut queue, finished)| async move {
                loop {
                    if !queue.is_empty() {
                        let next = queue.remove(0);
                        return Some((Ok(next), (stream, asm, queue, finished)));
                    }
                    if finished {
                        return None;
                    }
                    match stream.next().await {
                        Some(Ok(bytes)) => {
                            queue.extend(asm.feed(&bytes));
                        }
                        Some(Err(e)) => {
                            return Some((
                                Err(CoreError::LlmProvider(redact_secrets(&format!(
                                    "Gemini stream error: {e}"
                                )))),
                                (stream, asm, queue, true),
                            ));
                        }
                        None => {
                            queue.extend(asm.finish());
                            if !queue.is_empty() {
                                let next = queue.remove(0);
                                return Some((Ok(next), (stream, asm, queue, true)));
                            }
                            return None;
                        }
                    }
                }
            },
        );
        Ok(Box::pin(chunk_stream))
    }
}

#[derive(Default)]
pub struct GeminiSseAssembler {
    utf8: Utf8CarryBuffer,
    framer: SseFramer,
    call_counter: u32,
    finish_reason: Option<String>,
    emitted_done: bool,
}

impl GeminiSseAssembler {
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<LlmChunk> {
        let text = self.utf8.push(bytes);
        let frames = self.framer.push(&text);
        let mut out = Vec::new();
        for frame in frames {
            self.process(&frame.data, &mut out);
        }
        out
    }

    pub fn finish(&mut self) -> Vec<LlmChunk> {
        let mut out = Vec::new();
        let tail = self.utf8.flush();
        if !tail.is_empty() {
            for frame in self.framer.push(&tail) {
                self.process(&frame.data, &mut out);
            }
        }
        for frame in self.framer.flush() {
            self.process(&frame.data, &mut out);
        }
        if !self.emitted_done {
            self.emitted_done = true;
            out.push(LlmChunk::Done {
                finish_reason: self.finish_reason.clone().unwrap_or_else(|| "STOP".into()),
            });
        }
        out
    }

    fn process(&mut self, data: &str, out: &mut Vec<LlmChunk>) {
        let Ok(json) = serde_json::from_str::<Value>(data.trim()) else {
            return;
        };
        if let Some(fr) = json
            .pointer("/candidates/0/finishReason")
            .and_then(|v| v.as_str())
        {
            self.finish_reason = Some(fr.to_string());
        }
        out.extend(GeminiProvider::extract_chunks_from_payload(
            &json,
            &mut self.call_counter,
        ));
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;
    use crate::llm::types::{LlmImageAttachment, LlmMessage};
    use fero_protocol::ProviderKind;

    fn test_provider() -> GeminiProvider {
        let cfg = ProviderConfig {
            id: "gemini-test".into(),
            kind: ProviderKind::Gemini,
            base_url: Some("https://generativelanguage.googleapis.com".into()),
            model: "gemini-2.5-pro".into(),
            models: vec![],
            api_key_env: Some("GEMINI_API_KEY".into()),
            fallback: None,
            preset: Some("gemini".into()),
            context_window: None,
            supports_tools: Some(true),
            supports_thinking: Some(true),
            extra_headers: HashMap::new(),
            max_retries: 1,
            temperature: 0.2,
            max_tokens: 1024,
        };
        GeminiProvider::new(cfg).expect("provider init")
    }

    fn test_request(messages: Vec<LlmMessage>) -> LlmRequest {
        LlmRequest {
            model: "gemini-2.5-pro".into(),
            system: None,
            messages,
            tools: vec![],
            temperature: 0.2,
            max_tokens: 1024,
            stream: false,
            think_level: ThinkLevel::Off,
            max_thinking_tokens: None,
            tool_choice_required: false,
            suppress_thinking: false,
        }
    }

    #[test]
    fn build_body_preserves_text_only_parts_when_images_empty() {
        let provider = test_provider();
        let req = test_request(vec![LlmMessage {
            role: "user".into(),
            content: Some("Hello Gemini".into()),
            tool_calls: vec![],
            tool_call_id: None,
            images: vec![],
        }]);

        let body = provider.build_body(&req);
        assert_eq!(body["contents"][0]["role"], "user");
        assert_eq!(
            body["contents"][0]["parts"],
            serde_json::json!([{ "text": "Hello Gemini" }])
        );
    }

    #[test]
    fn build_body_serializes_multimodal_inline_data_with_text() {
        let provider = test_provider();
        let req = test_request(vec![LlmMessage {
            role: "user".into(),
            content: Some("Analyze this image".into()),
            tool_calls: vec![],
            tool_call_id: None,
            images: vec![LlmImageAttachment {
                mime_type: "image/webp".into(),
                base64_data: "UklGRg==".into(),
            }],
        }]);

        let body = provider.build_body(&req);
        assert_eq!(
            body["contents"][0]["parts"],
            serde_json::json!([
                { "text": "Analyze this image" },
                {
                    "inlineData": {
                        "mimeType": "image/webp",
                        "data": "UklGRg=="
                    }
                }
            ])
        );
    }

    #[test]
    fn build_body_serializes_image_only_without_empty_text_part() {
        let provider = test_provider();
        let req = test_request(vec![LlmMessage {
            role: "user".into(),
            content: None,
            tool_calls: vec![],
            tool_call_id: None,
            images: vec![LlmImageAttachment {
                mime_type: "image/png".into(),
                base64_data: "iVBORw0KGgo=".into(),
            }],
        }]);

        let body = provider.build_body(&req);
        assert_eq!(
            body["contents"][0]["parts"],
            serde_json::json!([
                {
                    "inlineData": {
                        "mimeType": "image/png",
                        "data": "iVBORw0KGgo="
                    }
                }
            ])
        );
    }
}
