//! Universal OpenAI-compatible wire adapter supporting:
//! OpenAI, OpenRouter, DeepSeek, Groq, Together, Fireworks, xAI (Grok), Mistral,
//! NVIDIA NIM, Ollama, LM Studio, llama.cpp / llama-server, vLLM, and Custom endpoints.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use async_trait::async_trait;
use fero_protocol::{ProviderConfig, ThinkLevel};
use futures_util::{Stream, StreamExt};
use reqwest::Client;
use serde_json::Value;

use super::catalog::{build_http_client, is_local_endpoint, resolve_api_key};
use super::stream_normalizer::{
    extract_fenced_tool_calls, heal_tool_arguments, normalize_mistral_tool_id,
    synthesize_tool_call_id, SseFramer, ThinkSegment, ThinkTagParser, Utf8CarryBuffer,
};
use super::types::{LlmChunk, LlmProvider, LlmRequest};
use crate::error::{CoreError, Result};
use crate::telemetry::redact_secrets;

pub struct OpenAiCompatProvider {
    client: Client,
    config: ProviderConfig,
    /// Session-cached capability flag: disabled automatically if server returns HTTP 400 for `stream_options`.
    supports_stream_options: Arc<AtomicBool>,
    /// Session-cached capability flag: disabled automatically if server returns HTTP 400 for reasoning params.
    supports_reasoning_param: Arc<AtomicBool>,
    /// Session-cached capability flag: disabled automatically if server returns HTTP 400/422 for `tool_choice: "required"`.
    supports_tool_choice_required: Arc<AtomicBool>,
}

impl OpenAiCompatProvider {
    pub fn new(config: ProviderConfig) -> Result<Self> {
        let client = build_http_client(180)?;
        let is_nim = config.preset.as_deref() == Some("nvidia")
            || config
                .base_url
                .as_deref()
                .map(|u| u.contains("nvidia.com"))
                .unwrap_or(false);
        Ok(Self {
            client,
            config,
            supports_stream_options: Arc::new(AtomicBool::new(!is_nim)),
            supports_reasoning_param: Arc::new(AtomicBool::new(true)),
            supports_tool_choice_required: Arc::new(AtomicBool::new(true)),
        })
    }

    fn base_url(&self) -> String {
        self.config
            .base_url
            .clone()
            .unwrap_or_else(|| "https://api.openai.com/v1".into())
    }

    fn is_mistral(&self) -> bool {
        self.config.preset.as_deref() == Some("mistral")
            || self.base_url().to_ascii_lowercase().contains("mistral.ai")
    }

    fn is_openrouter(&self) -> bool {
        self.config.preset.as_deref() == Some("openrouter")
            || self
                .base_url()
                .to_ascii_lowercase()
                .contains("openrouter.ai")
    }

    fn uses_max_completion_tokens(model: &str) -> bool {
        let m = model.to_ascii_lowercase();
        m.starts_with("o1")
            || m.starts_with("o3")
            || m.starts_with("o4")
            || m.starts_with("gpt-5")
            || m.contains("/o1")
            || m.contains("/o3")
            || m.contains("/o4")
            || m.contains("/gpt-5")
    }

    fn is_strict_o_series(model: &str) -> bool {
        let m = model.to_ascii_lowercase();
        m.starts_with("o1") || m.starts_with("o3") || m.starts_with("o4")
    }

    fn auth_header(&self) -> Result<Option<String>> {
        if let Some(key) = resolve_api_key(&self.config) {
            return Ok(Some(format!("Bearer {key}")));
        }
        if !is_local_endpoint(&self.base_url()) {
            let env_hint = self.config.api_key_env.as_deref().unwrap_or("FERO_API_KEY");
            return Err(CoreError::LlmProvider(format!(
                "missing API key for provider '{}': set {env_hint}, save a key via provider settings, or add it to ~/.fero/.env",
                self.config.id
            )));
        }
        Ok(None)
    }

    fn build_openai_body(
        &self,
        request: &LlmRequest,
        stream: bool,
        include_stream_options: bool,
        include_reasoning_param: bool,
        use_tool_choice_required: bool,
        include_suppress_thinking: bool,
    ) -> Value {
        let mistral = self.is_mistral();
        let mut mistral_id_map: HashMap<String, String> = HashMap::new();
        let mut next_mistral_idx = 0usize;

        let mut messages = Vec::new();
        if let Some(ref sys) = request.system {
            if !sys.is_empty() {
                let role = if Self::is_strict_o_series(&request.model) {
                    "developer"
                } else {
                    "system"
                };
                messages.push(serde_json::json!({
                    "role": role,
                    "content": sys,
                }));
            }
        }

        for msg in &request.messages {
            let mut obj = serde_json::Map::new();
            obj.insert("role".into(), Value::String(msg.role.clone()));
            if msg.images.is_empty() {
                if let Some(ref content) = msg.content {
                    obj.insert("content".into(), Value::String(content.clone()));
                }
            } else {
                let mut parts: Vec<Value> = Vec::new();
                if let Some(ref content) = msg.content {
                    if !content.is_empty() {
                        parts.push(serde_json::json!({
                            "type": "text",
                            "text": content,
                        }));
                    }
                }
                for img in &msg.images {
                    parts.push(serde_json::json!({
                        "type": "image_url",
                        "image_url": {
                            "url": format!("data:{};base64,{}", img.mime_type, img.base64_data),
                        },
                    }));
                }
                obj.insert("content".into(), Value::Array(parts));
            }
            if !msg.tool_calls.is_empty() {
                let tcs: Vec<Value> = msg
                    .tool_calls
                    .iter()
                    .map(|tc| {
                        let wire_id = if mistral {
                            let mapped = normalize_mistral_tool_id(&tc.id, next_mistral_idx);
                            next_mistral_idx += 1;
                            mistral_id_map.insert(tc.id.clone(), mapped.clone());
                            mapped
                        } else {
                            tc.id.clone()
                        };
                        serde_json::json!({
                            "id": wire_id,
                            "type": "function",
                            "function": {
                                "name": tc.name,
                                "arguments": tc.arguments,
                            }
                        })
                    })
                    .collect();
                obj.insert("tool_calls".into(), Value::Array(tcs));
            }
            if let Some(ref id) = msg.tool_call_id {
                let wire_id = if mistral {
                    mistral_id_map
                        .get(id)
                        .cloned()
                        .unwrap_or_else(|| normalize_mistral_tool_id(id, next_mistral_idx))
                } else {
                    id.clone()
                };
                obj.insert("tool_call_id".into(), Value::String(wire_id));
            }
            messages.push(Value::Object(obj));
        }

        let mut body = serde_json::Map::new();
        body.insert("model".into(), Value::String(request.model.clone()));
        body.insert("messages".into(), Value::Array(messages));
        body.insert("stream".into(), Value::Bool(stream));

        if !Self::is_strict_o_series(&request.model) {
            body.insert("temperature".into(), serde_json::json!(request.temperature));
        }
        if Self::uses_max_completion_tokens(&request.model) {
            body.insert(
                "max_completion_tokens".into(),
                serde_json::json!(request.max_tokens),
            );
        } else {
            body.insert("max_tokens".into(), serde_json::json!(request.max_tokens));
        }

        if stream && include_stream_options {
            body.insert(
                "stream_options".into(),
                serde_json::json!({ "include_usage": true }),
            );
        }

        if include_suppress_thinking && request.suppress_thinking {
            if Self::uses_max_completion_tokens(&request.model) {
                body.insert("reasoning_effort".into(), Value::String("low".into()));
            } else {
                body.insert(
                    "chat_template_kwargs".into(),
                    serde_json::json!({ "enable_thinking": false }),
                );
            }
        } else if include_reasoning_param && request.think_level != ThinkLevel::Off {
            let effort = request.think_level.as_str();
            if self.is_openrouter() {
                body.insert("reasoning".into(), serde_json::json!({ "effort": effort }));
            } else if is_local_endpoint(&self.base_url()) {
                body.insert(
                    "chat_template_kwargs".into(),
                    serde_json::json!({ "enable_thinking": true }),
                );
            } else if self.config.preset.as_deref() == Some("xai") {
                let xai_effort = if request.think_level == ThinkLevel::High {
                    "high"
                } else {
                    "low"
                };
                body.insert("reasoning_effort".into(), Value::String(xai_effort.into()));
            } else if Self::uses_max_completion_tokens(&request.model)
                || self.config.supports_thinking.unwrap_or(false)
            {
                body.insert("reasoning_effort".into(), Value::String(effort.into()));
            }
        }

        if !request.tools.is_empty() && self.config.supports_tools.unwrap_or(true) {
            let tools: Vec<Value> = request
                .tools
                .iter()
                .map(|t| {
                    serde_json::json!({
                        "type": "function",
                        "function": {
                            "name": t.name,
                            "description": t.description,
                            "parameters": t.parameters,
                        }
                    })
                })
                .collect();
            body.insert("tools".into(), Value::Array(tools));
            if request.tool_choice_required {
                let choice = if use_tool_choice_required {
                    "required"
                } else {
                    "auto"
                };
                body.insert("tool_choice".into(), Value::String(choice.into()));
            }
        }

        Value::Object(body)
    }

    async fn send_request(
        &self,
        url: &str,
        body: &Value,
        auth: Option<&str>,
    ) -> Result<reqwest::Response> {
        let mut req = self.client.post(url).json(body);
        if let Some(a) = auth {
            req = req.header("Authorization", a);
        }
        if self.is_openrouter() {
            req = req
                .header("HTTP-Referer", "https://fero.dev")
                .header("X-Title", "Fero AI Workbench");
        }
        for (k, v) in &self.config.extra_headers {
            req = req.header(k.as_str(), v.as_str());
        }
        req.send().await.map_err(|e| {
            CoreError::LlmProvider(redact_secrets(&format!("HTTP request failed: {e}")))
        })
    }

    fn parse_non_streaming_json(json: &Value, mistral: bool) -> Vec<LlmChunk> {
        let mut out = Vec::new();
        let mut think_parser = ThinkTagParser::default();

        if let Some(choice) = json
            .get("choices")
            .and_then(|c| c.as_array())
            .and_then(|a| a.first())
        {
            if let Some(msg) = choice.get("message") {
                if let Some(reasoning) = msg
                    .get("reasoning_content")
                    .or_else(|| msg.get("reasoning"))
                    .and_then(|r| r.as_str())
                {
                    if !reasoning.is_empty() {
                        out.push(LlmChunk::ReasoningDelta {
                            text: reasoning.to_string(),
                        });
                    }
                }
                let mut visible_text = String::new();
                if let Some(content) = msg.get("content").and_then(|c| c.as_str()) {
                    for seg in think_parser.push(content) {
                        match seg {
                            ThinkSegment::Reasoning(r) => {
                                out.push(LlmChunk::ReasoningDelta { text: r })
                            }
                            ThinkSegment::Text(t) => {
                                visible_text.push_str(&t);
                                out.push(LlmChunk::TextDelta { text: t });
                            }
                        }
                    }
                    for seg in think_parser.flush() {
                        match seg {
                            ThinkSegment::Reasoning(r) => {
                                out.push(LlmChunk::ReasoningDelta { text: r })
                            }
                            ThinkSegment::Text(t) => {
                                visible_text.push_str(&t);
                                out.push(LlmChunk::TextDelta { text: t });
                            }
                        }
                    }
                }

                let mut had_native_tools = false;
                if let Some(tcs) = msg.get("tool_calls").and_then(|t| t.as_array()) {
                    for (idx, tc) in tcs.iter().enumerate() {
                        had_native_tools = true;
                        let id = tc
                            .get("id")
                            .and_then(|i| i.as_str())
                            .filter(|s| !s.is_empty())
                            .map(String::from)
                            .unwrap_or_else(|| synthesize_tool_call_id(idx as u32, mistral));
                        let name = tc
                            .pointer("/function/name")
                            .and_then(|n| n.as_str())
                            .unwrap_or("")
                            .to_string();
                        let raw_args = tc
                            .pointer("/function/arguments")
                            .and_then(|a| a.as_str())
                            .unwrap_or("{}");
                        let arguments =
                            heal_tool_arguments(raw_args).unwrap_or_else(|_| raw_args.to_string());
                        out.push(LlmChunk::ToolCallComplete {
                            id,
                            name,
                            arguments,
                        });
                    }
                }

                if !had_native_tools && !visible_text.is_empty() {
                    for (idx, (name, args)) in extract_fenced_tool_calls(&visible_text)
                        .into_iter()
                        .enumerate()
                    {
                        out.push(LlmChunk::ToolCallComplete {
                            id: synthesize_tool_call_id(idx as u32, mistral),
                            name,
                            arguments: args,
                        });
                    }
                }
            }

            let finish_reason = choice
                .get("finish_reason")
                .and_then(|f| f.as_str())
                .unwrap_or("stop")
                .to_string();
            if let Some(usage) = json.get("usage") {
                out.push(LlmChunk::Usage {
                    prompt_tokens: usage
                        .get("prompt_tokens")
                        .and_then(|v| v.as_u64())
                        .unwrap_or(0) as u32,
                    completion_tokens: usage
                        .get("completion_tokens")
                        .and_then(|v| v.as_u64())
                        .unwrap_or(0) as u32,
                    total_tokens: usage
                        .get("total_tokens")
                        .and_then(|v| v.as_u64())
                        .unwrap_or(0) as u32,
                });
            }
            out.push(LlmChunk::Done { finish_reason });
        }

        out
    }
}

#[async_trait]
impl LlmProvider for OpenAiCompatProvider {
    fn name(&self) -> &str {
        &self.config.id
    }

    async fn complete_stream(
        &self,
        request: LlmRequest,
    ) -> Result<Pin<Box<dyn Stream<Item = Result<LlmChunk>> + Send>>> {
        let url = format!("{}/chat/completions", self.base_url().trim_end_matches('/'));
        let auth = self.auth_header()?;
        let mistral = self.is_mistral();

        let mut include_stream_opts = self.supports_stream_options.load(Ordering::Relaxed);
        let mut include_reasoning = self.supports_reasoning_param.load(Ordering::Relaxed);
        let mut use_tool_choice_required =
            self.supports_tool_choice_required.load(Ordering::Relaxed);
        let mut include_suppress_thinking = request.suppress_thinking;
        let mut want_stream = request.stream;

        let resp = loop {
            let body = self.build_openai_body(
                &request,
                want_stream,
                include_stream_opts,
                include_reasoning,
                use_tool_choice_required,
                include_suppress_thinking,
            );
            let total_body_bytes = serde_json::to_string(&body).map(|s| s.len()).unwrap_or(0);
            let message_bytes: Vec<usize> = body
                .get("messages")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .map(|m| serde_json::to_string(m).map(|s| s.len()).unwrap_or(0))
                        .collect()
                })
                .unwrap_or_default();
            let tools_count = body
                .get("tools")
                .and_then(|v| v.as_array())
                .map(|a| a.len())
                .unwrap_or(0);
            tracing::info!(
                model = %request.model,
                total_body_bytes,
                messages_count = message_bytes.len(),
                ?message_bytes,
                tools_count,
                "OpenAI-compat outgoing wire payload"
            );
            write_wire_request_dump(&url, &request.model, &body);
            let resp = self.send_request(&url, &body, auth.as_deref()).await?;

            if resp.status().is_success() {
                break resp;
            }

            let status = resp.status();
            let retry_after = resp
                .headers()
                .get("retry-after")
                .and_then(|v| v.to_str().ok())
                .map(String::from);
            let body_text = resp.text().await.unwrap_or_default();
            let lower = body_text.to_ascii_lowercase();

            // Automatic 400/422 fallback for unsupported `tool_choice: "required"` -> `"auto"`
            if matches!(status.as_u16(), 400 | 422)
                && use_tool_choice_required
                && request.tool_choice_required
                && (lower.contains("tool_choice") || lower.contains("required"))
            {
                self.supports_tool_choice_required
                    .store(false, Ordering::Relaxed);
                use_tool_choice_required = false;
                continue;
            }

            // Automatic 400/422 fallback for unsupported thinking suppression params
            if matches!(status.as_u16(), 400 | 422)
                && include_suppress_thinking
                && (lower.contains("chat_template_kwargs")
                    || lower.contains("enable_thinking")
                    || lower.contains("reasoning_effort"))
            {
                include_suppress_thinking = false;
                continue;
            }

            // Automatic 400/422 fallback for unsupported `stream_options`
            if matches!(status.as_u16(), 400 | 422)
                && include_stream_opts
                && (lower.contains("stream_options") || lower.contains("include_usage"))
            {
                self.supports_stream_options.store(false, Ordering::Relaxed);
                include_stream_opts = false;
                continue;
            }

            // Automatic 400/422 fallback for unsupported reasoning params
            if matches!(status.as_u16(), 400 | 422)
                && include_reasoning
                && request.think_level != ThinkLevel::Off
                && (lower.contains("reasoning_effort")
                    || lower.contains("chat_template_kwargs")
                    || lower.contains("reasoning"))
            {
                self.supports_reasoning_param
                    .store(false, Ordering::Relaxed);
                include_reasoning = false;
                continue;
            }

            // Automatic non-streaming fallback when server rejects `stream: true`
            if matches!(status.as_u16(), 400 | 422 | 501) && want_stream && lower.contains("stream")
            {
                want_stream = false;
                include_stream_opts = false;
                continue;
            }

            let suffix = retry_after
                .map(|ra| format!(" [retry-after={ra}]"))
                .unwrap_or_default();
            return Err(CoreError::LlmProvider(redact_secrets(&format!(
                "HTTP {}{}: {}",
                status.as_u16(),
                suffix,
                body_text
            ))));
        };

        // Handle servers returning `application/json` (non-streaming) even when `stream: true` was requested
        let content_type = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_ascii_lowercase();
        if !want_stream || content_type.contains("application/json") {
            let json: Value = resp.json().await.map_err(|e| {
                CoreError::LlmProvider(redact_secrets(&format!(
                    "failed to parse JSON completion: {e}"
                )))
            })?;
            if let Some(usage) = json.get("usage").filter(|u| !u.is_null()) {
                append_wire_usage_dump(usage);
            }
            let chunks = Self::parse_non_streaming_json(&json, mistral);
            return Ok(Box::pin(futures_util::stream::iter(
                chunks.into_iter().map(Ok),
            )));
        }

        let byte_stream = resp.bytes_stream();
        let assembler = OpenAiSseAssembler::new(mistral);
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
                            let produced = asm.feed(&bytes);
                            queue.extend(produced);
                        }
                        Some(Err(e)) => {
                            return Some((
                                Err(CoreError::LlmProvider(redact_secrets(&format!(
                                    "stream read error: {e}"
                                )))),
                                (stream, asm, queue, true),
                            ));
                        }
                        None => {
                            let flushed = asm.finish();
                            queue.extend(flushed);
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
struct PendingToolCall {
    id: String,
    name: String,
    arguments: String,
}

/// Self-healing OpenAI-compatible SSE assembler with UTF-8 carry buffer,
/// `<think>` parser, `reasoning_content` support, and `BTreeMap` tool-call assembly.
pub struct OpenAiSseAssembler {
    utf8: Utf8CarryBuffer,
    framer: SseFramer,
    think: ThinkTagParser,
    pending_calls: BTreeMap<u32, PendingToolCall>,
    visible_text: String,
    had_native_tools: bool,
    emitted_done: bool,
    finish_reason: Option<String>,
    mistral: bool,
}

impl OpenAiSseAssembler {
    pub fn new(mistral: bool) -> Self {
        Self {
            utf8: Utf8CarryBuffer::default(),
            framer: SseFramer::default(),
            think: ThinkTagParser::default(),
            pending_calls: BTreeMap::new(),
            visible_text: String::new(),
            had_native_tools: false,
            emitted_done: false,
            finish_reason: None,
            mistral,
        }
    }

    pub fn feed(&mut self, bytes: &[u8]) -> Vec<LlmChunk> {
        let text = self.utf8.push(bytes);
        let frames = self.framer.push(&text);
        let mut out = Vec::new();
        for frame in frames {
            self.process_data(&frame.data, &mut out);
        }
        out
    }

    pub fn finish(&mut self) -> Vec<LlmChunk> {
        let mut out = Vec::new();
        let tail_utf8 = self.utf8.flush();
        if !tail_utf8.is_empty() {
            for frame in self.framer.push(&tail_utf8) {
                self.process_data(&frame.data, &mut out);
            }
        }
        for frame in self.framer.flush() {
            self.process_data(&frame.data, &mut out);
        }
        for seg in self.think.flush() {
            match seg {
                ThinkSegment::Reasoning(r) => out.push(LlmChunk::ReasoningDelta { text: r }),
                ThinkSegment::Text(t) => {
                    self.visible_text.push_str(&t);
                    out.push(LlmChunk::TextDelta { text: t });
                }
            }
        }
        self.flush_pending_tools(&mut out);
        if !self.emitted_done {
            self.emitted_done = true;
            out.push(LlmChunk::Done {
                finish_reason: self.finish_reason.clone().unwrap_or_else(|| "stop".into()),
            });
        }
        out
    }

    fn flush_pending_tools(&mut self, out: &mut Vec<LlmChunk>) {
        let calls = std::mem::take(&mut self.pending_calls);
        for (idx, tc) in calls {
            let id = if tc.id.is_empty() {
                synthesize_tool_call_id(idx, self.mistral)
            } else {
                tc.id
            };
            let arguments =
                heal_tool_arguments(&tc.arguments).unwrap_or_else(|_| tc.arguments.clone());
            out.push(LlmChunk::ToolCallComplete {
                id,
                name: tc.name,
                arguments,
            });
        }

        if !self.had_native_tools && !self.visible_text.is_empty() {
            let fenced = extract_fenced_tool_calls(&self.visible_text);
            if !fenced.is_empty() {
                self.had_native_tools = true;
                for (idx, (name, args)) in fenced.into_iter().enumerate() {
                    out.push(LlmChunk::ToolCallComplete {
                        id: synthesize_tool_call_id(idx as u32, self.mistral),
                        name,
                        arguments: args,
                    });
                }
            }
        }
    }

    fn process_data(&mut self, data: &str, out: &mut Vec<LlmChunk>) {
        let trimmed = data.trim();
        if trimmed.is_empty() {
            return;
        }
        if trimmed == "[DONE]" {
            for seg in self.think.flush() {
                match seg {
                    ThinkSegment::Reasoning(r) => out.push(LlmChunk::ReasoningDelta { text: r }),
                    ThinkSegment::Text(t) => {
                        self.visible_text.push_str(&t);
                        out.push(LlmChunk::TextDelta { text: t });
                    }
                }
            }
            self.flush_pending_tools(out);
            if !self.emitted_done {
                self.emitted_done = true;
                out.push(LlmChunk::Done {
                    finish_reason: self.finish_reason.clone().unwrap_or_else(|| "stop".into()),
                });
            }
            return;
        }

        let Ok(json) = serde_json::from_str::<Value>(trimmed) else {
            return;
        };

        // Handle usage (including final `choices: []` chunk when `stream_options.include_usage` is true)
        if let Some(usage) = json.get("usage").filter(|u| !u.is_null()) {
            let prompt_tokens = usage
                .get("prompt_tokens")
                .and_then(|v| v.as_u64())
                .unwrap_or(0) as u32;
            let completion_tokens = usage
                .get("completion_tokens")
                .and_then(|v| v.as_u64())
                .unwrap_or(0) as u32;
            let total_tokens = usage
                .get("total_tokens")
                .and_then(|v| v.as_u64())
                .unwrap_or(0) as u32;
            tracing::info!(
                prompt_tokens,
                completion_tokens,
                total_tokens,
                "OpenAI-compat API usage reported"
            );
            append_wire_usage_dump(usage);
            out.push(LlmChunk::Usage {
                prompt_tokens,
                completion_tokens,
                total_tokens,
            });
        }

        let Some(choice) = json
            .get("choices")
            .and_then(|c| c.as_array())
            .and_then(|a| a.first())
        else {
            return;
        };

        if let Some(fr) = choice.get("finish_reason").and_then(|v| v.as_str()) {
            self.finish_reason = Some(fr.to_string());
        }

        if let Some(delta) = choice.get("delta") {
            // 1. Explicit reasoning fields (DeepSeek, OpenRouter, llama.cpp, vLLM, xAI)
            if let Some(reasoning) = delta
                .get("reasoning_content")
                .or_else(|| delta.get("reasoning"))
                .and_then(|r| r.as_str())
            {
                if !reasoning.is_empty() {
                    out.push(LlmChunk::ReasoningDelta {
                        text: reasoning.to_string(),
                    });
                }
            }

            // 2. Content text (passed through stateful `<think>` parser)
            if let Some(content) = delta.get("content").and_then(|c| c.as_str()) {
                if !content.is_empty() {
                    for seg in self.think.push(content) {
                        match seg {
                            ThinkSegment::Reasoning(r) => {
                                out.push(LlmChunk::ReasoningDelta { text: r })
                            }
                            ThinkSegment::Text(t) => {
                                self.visible_text.push_str(&t);
                                out.push(LlmChunk::TextDelta { text: t });
                            }
                        }
                    }
                }
            }

            // 3. Split tool_calls chunks keyed by index in a BTreeMap (OOM-safe)
            if let Some(tool_calls) = delta.get("tool_calls").and_then(|t| t.as_array()) {
                for (pos, tc) in tool_calls.iter().enumerate() {
                    self.had_native_tools = true;
                    let idx = tc
                        .get("index")
                        .and_then(|v| v.as_u64())
                        .map(|n| n as u32)
                        .unwrap_or(pos as u32);
                    let entry = self.pending_calls.entry(idx).or_default();
                    if let Some(id) = tc.get("id").and_then(|v| v.as_str()) {
                        if !id.is_empty() {
                            entry.id = id.to_string();
                        }
                    }
                    if let Some(func) = tc.get("function") {
                        if let Some(name) = func.get("name").and_then(|v| v.as_str()) {
                            if !name.is_empty() {
                                entry.name.push_str(name);
                            }
                        }
                        if let Some(args) = func.get("arguments").and_then(|v| v.as_str()) {
                            entry.arguments.push_str(args);
                            out.push(LlmChunk::ToolCallDelta {
                                index: idx,
                                name: entry.name.clone(),
                                arguments: args.to_string(),
                            });
                        }
                    }
                }
            }
        }
    }
}

fn wire_debug_enabled() -> bool {
    std::env::var("FERO_WIRE_DEBUG")
        .map(|v| v.trim() == "1")
        .unwrap_or(false)
}

fn wire_debug_dirs() -> Vec<PathBuf> {
    let mut dirs = vec![std::env::temp_dir().join("fero_wire_debug")];
    if let Ok(cwd) = std::env::current_dir() {
        if cwd.join(".fero").is_dir() {
            dirs.push(cwd.join(".fero").join("debug"));
        }
    }
    dirs
}

fn atomic_write_file(path: &Path, contents: &[u8]) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let tmp = path.with_extension("tmp");
    if std::fs::write(&tmp, contents).is_ok() && std::fs::rename(&tmp, path).is_err() {
        let _ = std::fs::write(path, contents);
        let _ = std::fs::remove_file(&tmp);
    }
}

fn preview_head_tail(text: &str, head_chars: usize, tail_chars: usize) -> String {
    let total_chars = text.chars().count();
    if total_chars <= head_chars + tail_chars + 16 {
        return text.to_string();
    }
    let head: String = text.chars().take(head_chars).collect();
    let tail: String = text
        .chars()
        .skip(total_chars.saturating_sub(tail_chars))
        .collect();
    format!("{head} ... [+{total_chars} chars] ... {tail}")
}

fn write_wire_request_dump(endpoint: &str, model: &str, body: &Value) {
    if !wire_debug_enabled() {
        return;
    }
    let pretty_json = serde_json::to_string_pretty(body).unwrap_or_else(|_| body.to_string());
    let compact_len = serde_json::to_string(body).map(|s| s.len()).unwrap_or(0);
    let profile = if cfg!(debug_assertions) {
        "debug"
    } else {
        "release"
    };
    let ts = chrono::Utc::now().to_rfc3339();
    let mut audit = String::with_capacity(2048);
    audit.push_str(&format!(
        "timestamp: {ts}\n\
         binary_version: {} ({profile})\n\
         model: {model}\n\
         endpoint: {endpoint}\n\
         total_body_bytes: {compact_len}\n\n",
        env!("CARGO_PKG_VERSION"),
    ));

    audit.push_str("=== MESSAGES ===\n");
    if let Some(msgs) = body.get("messages").and_then(Value::as_array) {
        for (i, m) in msgs.iter().enumerate() {
            let role = m.get("role").and_then(Value::as_str).unwrap_or("?");
            let m_bytes = serde_json::to_string(m).map(|s| s.len()).unwrap_or(0);
            let content_str = m
                .get("content")
                .map(|c| {
                    c.as_str()
                        .map(str::to_string)
                        .unwrap_or_else(|| c.to_string())
                })
                .unwrap_or_default();
            let chars = content_str.chars().count();
            let preview = preview_head_tail(&content_str, 200, 120);
            audit.push_str(&format!(
                "messages[{i}] role={role} bytes={m_bytes} chars={chars}\n  {preview}\n"
            ));
        }
    }

    audit.push_str("\n=== TOOLS ===\n");
    if let Some(tools) = body.get("tools").and_then(Value::as_array) {
        let tools_total_bytes = serde_json::to_string(tools).map(|s| s.len()).unwrap_or(0);
        audit.push_str(&format!(
            "tools_count: {}\ntools_total_bytes: {tools_total_bytes}\n",
            tools.len()
        ));
        let mut by_size: Vec<(String, usize)> = tools
            .iter()
            .map(|t| {
                let name = t
                    .get("function")
                    .and_then(|f| f.get("name"))
                    .and_then(Value::as_str)
                    .unwrap_or("?")
                    .to_string();
                let sz = serde_json::to_string(t).map(|s| s.len()).unwrap_or(0);
                (name, sz)
            })
            .collect();
        by_size.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        for (name, sz) in by_size {
            audit.push_str(&format!("  - {name}: {sz} B\n"));
        }
    } else {
        audit.push_str("tools_count: 0\ntools_total_bytes: 0\n");
    }

    for dir in wire_debug_dirs() {
        atomic_write_file(&dir.join("last_llm_request.json"), pretty_json.as_bytes());
        atomic_write_file(&dir.join("last_llm_audit.txt"), audit.as_bytes());
    }
}

fn append_wire_usage_dump(raw_usage: &Value) {
    if !wire_debug_enabled() {
        return;
    }
    let pretty_usage =
        serde_json::to_string_pretty(raw_usage).unwrap_or_else(|_| raw_usage.to_string());
    let block = format!("\n=== RAW USAGE ===\n{pretty_usage}\n");
    for dir in wire_debug_dirs() {
        let audit_path = dir.join("last_llm_audit.txt");
        if audit_path.exists() {
            if let Ok(mut existing) = std::fs::read_to_string(&audit_path) {
                if !existing.contains("=== RAW USAGE ===") {
                    existing.push_str(&block);
                    atomic_write_file(&audit_path, existing.as_bytes());
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::llm::types::{LlmImageAttachment, LlmMessage};
    use fero_protocol::ProviderKind;

    fn test_provider() -> OpenAiCompatProvider {
        let cfg = ProviderConfig {
            id: "openai-test".into(),
            kind: ProviderKind::OpenAiCompat,
            base_url: Some("https://api.openai.com/v1".into()),
            model: "gpt-4o".into(),
            models: vec![],
            api_key_env: Some("OPENAI_API_KEY".into()),
            fallback: None,
            preset: Some("openai".into()),
            context_window: None,
            supports_tools: Some(true),
            supports_thinking: Some(false),
            extra_headers: HashMap::new(),
            max_retries: 1,
            temperature: 0.2,
            max_tokens: 1024,
        };
        OpenAiCompatProvider::new(cfg).expect("provider init")
    }

    fn test_request(messages: Vec<LlmMessage>) -> LlmRequest {
        LlmRequest {
            model: "gpt-4o".into(),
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
    fn build_openai_body_preserves_plain_string_content_when_images_empty() {
        let provider = test_provider();
        let req = test_request(vec![LlmMessage {
            role: "user".into(),
            content: Some("Hello world".into()),
            tool_calls: vec![],
            tool_call_id: None,
            images: vec![],
        }]);

        let body = provider.build_openai_body(&req, false, false, false, false, false);
        assert_eq!(body["messages"][0]["role"], "user");
        assert_eq!(
            body["messages"][0]["content"],
            Value::String("Hello world".into())
        );
    }

    #[test]
    fn build_openai_body_serializes_multimodal_images_with_text() {
        let provider = test_provider();
        let req = test_request(vec![LlmMessage {
            role: "user".into(),
            content: Some("What is in this screenshot?".into()),
            tool_calls: vec![],
            tool_call_id: None,
            images: vec![LlmImageAttachment {
                mime_type: "image/png".into(),
                base64_data: "iVBORw0KGgo=".into(),
            }],
        }]);

        let body = provider.build_openai_body(&req, false, false, false, false, false);
        assert_eq!(
            body["messages"][0]["content"],
            serde_json::json!([
                { "type": "text", "text": "What is in this screenshot?" },
                {
                    "type": "image_url",
                    "image_url": {
                        "url": "data:image/png;base64,iVBORw0KGgo="
                    }
                }
            ])
        );
    }

    #[test]
    fn build_openai_body_serializes_image_only_without_empty_text_part() {
        let provider = test_provider();
        let req = test_request(vec![LlmMessage {
            role: "user".into(),
            content: Some(String::new()),
            tool_calls: vec![],
            tool_call_id: None,
            images: vec![LlmImageAttachment {
                mime_type: "image/jpeg".into(),
                base64_data: "/9j/4AAQ".into(),
            }],
        }]);

        let body = provider.build_openai_body(&req, false, false, false, false, false);
        assert_eq!(
            body["messages"][0]["content"],
            serde_json::json!([
                {
                    "type": "image_url",
                    "image_url": {
                        "url": "data:image/jpeg;base64,/9j/4AAQ"
                    }
                }
            ])
        );
    }
}
