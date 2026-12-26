//! Native Anthropic Messages API (`/v1/messages`) adapter with SSE streaming,
//! extended thinking (`thinking_delta`), tool_use (`input_json_delta`), prompt caching,
//! and non-streaming fallback.

use std::collections::BTreeMap;
use std::pin::Pin;

use async_trait::async_trait;
use fero_protocol::{ProviderConfig, ThinkLevel};
use futures_util::{Stream, StreamExt};
use reqwest::Client;
use serde_json::Value;

use super::catalog::{build_http_client, resolve_api_key};
use super::stream_normalizer::{heal_tool_arguments, SseFramer, Utf8CarryBuffer};
use super::types::{LlmChunk, LlmProvider, LlmRequest};
use crate::error::{CoreError, Result};
use crate::telemetry::redact_secrets;

pub struct AnthropicProvider {
    client: Client,
    config: ProviderConfig,
}

impl AnthropicProvider {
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
            .unwrap_or_else(|| "https://api.anthropic.com".into())
    }

    fn api_key(&self) -> Result<String> {
        resolve_api_key(&self.config).ok_or_else(|| {
            let env_hint = self
                .config
                .api_key_env
                .as_deref()
                .unwrap_or("ANTHROPIC_API_KEY");
            CoreError::LlmProvider(format!(
                "missing API key for Anthropic provider '{}': set {env_hint} or save key in provider settings",
                self.config.id
            ))
        })
    }

    fn build_body(&self, request: &LlmRequest, stream: bool) -> Value {
        let mut messages: Vec<Value> = Vec::new();
        for msg in &request.messages {
            match msg.role.as_str() {
                "user" => {
                    if msg.images.is_empty() {
                        messages.push(serde_json::json!({
                            "role": "user",
                            "content": msg.content.clone().unwrap_or_default(),
                        }));
                    } else {
                        let mut blocks: Vec<Value> = Vec::new();
                        if let Some(ref txt) = msg.content {
                            if !txt.is_empty() {
                                blocks.push(serde_json::json!({
                                    "type": "text",
                                    "text": txt,
                                }));
                            }
                        }
                        for img in &msg.images {
                            blocks.push(serde_json::json!({
                                "type": "image",
                                "source": {
                                    "type": "base64",
                                    "media_type": img.mime_type,
                                    "data": img.base64_data,
                                },
                            }));
                        }
                        messages.push(serde_json::json!({
                            "role": "user",
                            "content": blocks,
                        }));
                    }
                }
                "assistant" => {
                    let mut blocks: Vec<Value> = Vec::new();
                    if let Some(ref txt) = msg.content {
                        if !txt.is_empty() {
                            blocks.push(serde_json::json!({ "type": "text", "text": txt }));
                        }
                    }
                    for tc in &msg.tool_calls {
                        let input: Value = serde_json::from_str(&tc.arguments)
                            .unwrap_or_else(|_| serde_json::json!({}));
                        blocks.push(serde_json::json!({
                            "type": "tool_use",
                            "id": tc.id,
                            "name": tc.name,
                            "input": input,
                        }));
                    }
                    if blocks.is_empty() {
                        blocks.push(serde_json::json!({ "type": "text", "text": "" }));
                    }
                    messages.push(serde_json::json!({
                        "role": "assistant",
                        "content": blocks,
                    }));
                }
                "tool" => {
                    let block = serde_json::json!({
                        "type": "tool_result",
                        "tool_use_id": msg.tool_call_id.clone().unwrap_or_default(),
                        "content": msg.content.clone().unwrap_or_default(),
                    });
                    // Coalesce consecutive tool_result blocks into a single user turn per Anthropic spec
                    if let Some(last) = messages.last_mut() {
                        if last.get("role").and_then(|r| r.as_str()) == Some("user") {
                            if let Some(arr) =
                                last.get_mut("content").and_then(|c| c.as_array_mut())
                            {
                                arr.push(block);
                                continue;
                            }
                        }
                    }
                    messages.push(serde_json::json!({
                        "role": "user",
                        "content": [block],
                    }));
                }
                _ => {}
            }
        }

        let mut max_tokens = request.max_tokens.max(1024);
        let mut body = serde_json::Map::new();
        body.insert("model".into(), Value::String(request.model.clone()));
        body.insert("messages".into(), Value::Array(messages));
        body.insert("stream".into(), Value::Bool(stream));

        if let Some(ref sys) = request.system {
            if !sys.is_empty() {
                body.insert(
                    "system".into(),
                    serde_json::json!([{
                        "type": "text",
                        "text": sys,
                        "cache_control": { "type": "ephemeral" }
                    }]),
                );
            }
        }

        if request.think_level != ThinkLevel::Off {
            let budget: u32 = request
                .max_thinking_tokens
                .unwrap_or(match request.think_level {
                    ThinkLevel::Low => 1024,
                    ThinkLevel::Medium => 4096,
                    ThinkLevel::High => 10240,
                    ThinkLevel::Off => 0,
                });
            if max_tokens <= budget {
                max_tokens = budget + 2048;
            }
            body.insert(
                "thinking".into(),
                serde_json::json!({
                    "type": "enabled",
                    "budget_tokens": budget,
                }),
            );
            // Anthropic requires omitting `temperature` (or setting 1.0) when extended thinking is enabled.
        } else {
            body.insert("temperature".into(), serde_json::json!(request.temperature));
        }
        body.insert("max_tokens".into(), serde_json::json!(max_tokens));

        if !request.tools.is_empty() && self.config.supports_tools.unwrap_or(true) {
            let tools: Vec<Value> = request
                .tools
                .iter()
                .map(|t| {
                    serde_json::json!({
                        "name": t.name,
                        "description": t.description,
                        "input_schema": t.parameters,
                    })
                })
                .collect();
            body.insert("tools".into(), Value::Array(tools));
        }

        Value::Object(body)
    }

    fn parse_non_streaming(json: &Value) -> Vec<LlmChunk> {
        let mut out = Vec::new();
        if let Some(blocks) = json.get("content").and_then(|c| c.as_array()) {
            for b in blocks {
                match b.get("type").and_then(|t| t.as_str()).unwrap_or("") {
                    "thinking" => {
                        if let Some(t) = b.get("thinking").and_then(|v| v.as_str()) {
                            out.push(LlmChunk::ReasoningDelta {
                                text: t.to_string(),
                            });
                        }
                    }
                    "text" => {
                        if let Some(t) = b.get("text").and_then(|v| v.as_str()) {
                            out.push(LlmChunk::TextDelta {
                                text: t.to_string(),
                            });
                        }
                    }
                    "tool_use" => {
                        let id = b
                            .get("id")
                            .and_then(|v| v.as_str())
                            .unwrap_or("toolu_0")
                            .to_string();
                        let name = b
                            .get("name")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string();
                        let arguments = b
                            .get("input")
                            .map(|v| v.to_string())
                            .unwrap_or_else(|| "{}".into());
                        out.push(LlmChunk::ToolCallComplete {
                            id,
                            name,
                            arguments,
                        });
                    }
                    _ => {}
                }
            }
        }
        if let Some(usage) = json.get("usage") {
            let input = usage
                .get("input_tokens")
                .and_then(|v| v.as_u64())
                .unwrap_or(0) as u32;
            let output = usage
                .get("output_tokens")
                .and_then(|v| v.as_u64())
                .unwrap_or(0) as u32;
            out.push(LlmChunk::Usage {
                prompt_tokens: input,
                completion_tokens: output,
                total_tokens: input.saturating_add(output),
            });
        }
        let stop_reason = json
            .get("stop_reason")
            .and_then(|v| v.as_str())
            .unwrap_or("end_turn")
            .to_string();
        out.push(LlmChunk::Done {
            finish_reason: stop_reason,
        });
        out
    }
}

#[async_trait]
impl LlmProvider for AnthropicProvider {
    fn name(&self) -> &str {
        &self.config.id
    }

    async fn complete_stream(
        &self,
        request: LlmRequest,
    ) -> Result<Pin<Box<dyn Stream<Item = Result<LlmChunk>> + Send>>> {
        let url = format!("{}/v1/messages", self.base_url().trim_end_matches('/'));
        let key = self.api_key()?;
        let body = self.build_body(&request, request.stream);

        let mut req = self
            .client
            .post(&url)
            .header("x-api-key", &key)
            .header("anthropic-version", "2023-06-01")
            .header("anthropic-beta", "prompt-caching-2024-07-31")
            .json(&body);
        for (k, v) in &self.config.extra_headers {
            req = req.header(k.as_str(), v.as_str());
        }

        let resp = req.send().await.map_err(|e| {
            CoreError::LlmProvider(redact_secrets(&format!("Anthropic request failed: {e}")))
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
                CoreError::LlmProvider(redact_secrets(&format!("Anthropic JSON parse error: {e}")))
            })?;
            return Ok(Box::pin(futures_util::stream::iter(
                Self::parse_non_streaming(&json).into_iter().map(Ok),
            )));
        }

        let byte_stream = resp.bytes_stream();
        let assembler = AnthropicSseAssembler::default();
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
                                    "Anthropic stream error: {e}"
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
struct AnthropicToolAcc {
    id: String,
    name: String,
    partial_json: String,
}

#[derive(Default)]
pub struct AnthropicSseAssembler {
    utf8: Utf8CarryBuffer,
    framer: SseFramer,
    tools: BTreeMap<u32, AnthropicToolAcc>,
    input_tokens: u32,
    output_tokens: u32,
    stop_reason: Option<String>,
    emitted_done: bool,
}

impl AnthropicSseAssembler {
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<LlmChunk> {
        let text = self.utf8.push(bytes);
        let frames = self.framer.push(&text);
        let mut out = Vec::new();
        for frame in frames {
            self.handle_frame(frame.event.as_deref(), &frame.data, &mut out);
        }
        out
    }

    pub fn finish(&mut self) -> Vec<LlmChunk> {
        let mut out = Vec::new();
        let tail = self.utf8.flush();
        if !tail.is_empty() {
            for frame in self.framer.push(&tail) {
                self.handle_frame(frame.event.as_deref(), &frame.data, &mut out);
            }
        }
        for frame in self.framer.flush() {
            self.handle_frame(frame.event.as_deref(), &frame.data, &mut out);
        }
        self.flush_remaining_tools(&mut out);
        if !self.emitted_done {
            self.emitted_done = true;
            if self.input_tokens > 0 || self.output_tokens > 0 {
                out.push(LlmChunk::Usage {
                    prompt_tokens: self.input_tokens,
                    completion_tokens: self.output_tokens,
                    total_tokens: self.input_tokens.saturating_add(self.output_tokens),
                });
            }
            out.push(LlmChunk::Done {
                finish_reason: self
                    .stop_reason
                    .clone()
                    .unwrap_or_else(|| "end_turn".into()),
            });
        }
        out
    }

    fn flush_remaining_tools(&mut self, out: &mut Vec<LlmChunk>) {
        let pending = std::mem::take(&mut self.tools);
        for (_, tc) in pending {
            let args = heal_tool_arguments(&tc.partial_json).unwrap_or_else(|_| {
                if tc.partial_json.is_empty() {
                    "{}".into()
                } else {
                    tc.partial_json
                }
            });
            out.push(LlmChunk::ToolCallComplete {
                id: tc.id,
                name: tc.name,
                arguments: args,
            });
        }
    }

    fn handle_frame(&mut self, event: Option<&str>, data: &str, out: &mut Vec<LlmChunk>) {
        let Ok(json) = serde_json::from_str::<Value>(data.trim()) else {
            return;
        };
        let ev_type = event
            .or_else(|| json.get("type").and_then(|t| t.as_str()))
            .unwrap_or("");

        match ev_type {
            "message_start" => {
                if let Some(u) = json.pointer("/message/usage") {
                    self.input_tokens =
                        u.get("input_tokens").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
                }
            }
            "content_block_start" => {
                let idx = json.get("index").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
                if let Some(cb) = json.get("content_block") {
                    if cb.get("type").and_then(|v| v.as_str()) == Some("tool_use") {
                        let id = cb
                            .get("id")
                            .and_then(|v| v.as_str())
                            .unwrap_or("toolu_0")
                            .to_string();
                        let name = cb
                            .get("name")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string();
                        self.tools.insert(
                            idx,
                            AnthropicToolAcc {
                                id,
                                name,
                                partial_json: String::new(),
                            },
                        );
                    }
                }
            }
            "content_block_delta" => {
                let idx = json.get("index").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
                if let Some(delta) = json.get("delta") {
                    match delta.get("type").and_then(|v| v.as_str()).unwrap_or("") {
                        "thinking_delta" => {
                            if let Some(t) = delta.get("thinking").and_then(|v| v.as_str()) {
                                if !t.is_empty() {
                                    out.push(LlmChunk::ReasoningDelta {
                                        text: t.to_string(),
                                    });
                                }
                            }
                        }
                        "text_delta" => {
                            if let Some(t) = delta.get("text").and_then(|v| v.as_str()) {
                                if !t.is_empty() {
                                    out.push(LlmChunk::TextDelta {
                                        text: t.to_string(),
                                    });
                                }
                            }
                        }
                        "input_json_delta" => {
                            if let Some(pj) = delta.get("partial_json").and_then(|v| v.as_str()) {
                                if let Some(acc) = self.tools.get_mut(&idx) {
                                    acc.partial_json.push_str(pj);
                                    out.push(LlmChunk::ToolCallDelta {
                                        index: idx,
                                        name: acc.name.clone(),
                                        arguments: pj.to_string(),
                                    });
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
            "content_block_stop" => {
                let idx = json.get("index").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
                if let Some(tc) = self.tools.remove(&idx) {
                    let args = heal_tool_arguments(&tc.partial_json).unwrap_or_else(|_| {
                        if tc.partial_json.is_empty() {
                            "{}".into()
                        } else {
                            tc.partial_json
                        }
                    });
                    out.push(LlmChunk::ToolCallComplete {
                        id: tc.id,
                        name: tc.name,
                        arguments: args,
                    });
                }
            }
            "message_delta" => {
                if let Some(sr) = json.pointer("/delta/stop_reason").and_then(|v| v.as_str()) {
                    self.stop_reason = Some(sr.to_string());
                }
                if let Some(out_tok) = json
                    .pointer("/usage/output_tokens")
                    .and_then(|v| v.as_u64())
                {
                    self.output_tokens = out_tok as u32;
                }
            }
            "message_stop" => {
                self.flush_remaining_tools(out);
                if !self.emitted_done {
                    self.emitted_done = true;
                    if self.input_tokens > 0 || self.output_tokens > 0 {
                        out.push(LlmChunk::Usage {
                            prompt_tokens: self.input_tokens,
                            completion_tokens: self.output_tokens,
                            total_tokens: self.input_tokens.saturating_add(self.output_tokens),
                        });
                    }
                    out.push(LlmChunk::Done {
                        finish_reason: self
                            .stop_reason
                            .clone()
                            .unwrap_or_else(|| "end_turn".into()),
                    });
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;
    use crate::llm::types::{LlmImageAttachment, LlmMessage};
    use fero_protocol::ProviderKind;

    fn test_provider() -> AnthropicProvider {
        let cfg = ProviderConfig {
            id: "anthropic-test".into(),
            kind: ProviderKind::Anthropic,
            base_url: Some("https://api.anthropic.com".into()),
            model: "claude-sonnet-4-20250514".into(),
            models: vec![],
            api_key_env: Some("ANTHROPIC_API_KEY".into()),
            fallback: None,
            preset: Some("anthropic".into()),
            context_window: None,
            supports_tools: Some(true),
            supports_thinking: Some(true),
            extra_headers: HashMap::new(),
            max_retries: 1,
            temperature: 0.2,
            max_tokens: 1024,
        };
        AnthropicProvider::new(cfg).expect("provider init")
    }

    fn test_request(messages: Vec<LlmMessage>) -> LlmRequest {
        LlmRequest {
            model: "claude-sonnet-4-20250514".into(),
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
    fn build_body_preserves_plain_string_content_when_images_empty() {
        let provider = test_provider();
        let req = test_request(vec![LlmMessage {
            role: "user".into(),
            content: Some("Hello Claude".into()),
            tool_calls: vec![],
            tool_call_id: None,
            images: vec![],
        }]);

        let body = provider.build_body(&req, false);
        assert_eq!(body["messages"][0]["role"], "user");
        assert_eq!(
            body["messages"][0]["content"],
            Value::String("Hello Claude".into())
        );
    }

    #[test]
    fn build_body_serializes_multimodal_images_with_text() {
        let provider = test_provider();
        let req = test_request(vec![LlmMessage {
            role: "user".into(),
            content: Some("Inspect this UI".into()),
            tool_calls: vec![],
            tool_call_id: None,
            images: vec![LlmImageAttachment {
                mime_type: "image/jpeg".into(),
                base64_data: "/9j/4AAQ".into(),
            }],
        }]);

        let body = provider.build_body(&req, false);
        assert_eq!(
            body["messages"][0]["content"],
            serde_json::json!([
                { "type": "text", "text": "Inspect this UI" },
                {
                    "type": "image",
                    "source": {
                        "type": "base64",
                        "media_type": "image/jpeg",
                        "data": "/9j/4AAQ"
                    }
                }
            ])
        );
    }

    #[test]
    fn build_body_serializes_image_only_without_empty_text_block() {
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

        let body = provider.build_body(&req, false);
        assert_eq!(
            body["messages"][0]["content"],
            serde_json::json!([
                {
                    "type": "image",
                    "source": {
                        "type": "base64",
                        "media_type": "image/png",
                        "data": "iVBORw0KGgo="
                    }
                }
            ])
        );
    }
}
