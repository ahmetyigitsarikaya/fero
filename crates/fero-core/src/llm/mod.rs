//! Modular universal LLM provider engine:
//! - `types`: normalized `LlmChunk`, `LlmRequest`, `LlmProvider`, `ModelOption`, presets & discovery types
//! - `stream_normalizer`: UTF-8 carry buffer, SSE framer, stateful `<think>` parser, JSON tool-call healer
//! - `openai_compat`: universal OpenAI-compatible adapter (OpenAI, OpenRouter, DeepSeek, Groq, xAI, Mistral, NIM, Ollama, LM Studio, llama.cpp, vLLM, Custom)
//! - `anthropic`: native Anthropic Messages API (`/v1/messages`) adapter
//! - `gemini`: native Google Gemini (`streamGenerateContent?alt=sse`) adapter
//! - `catalog`: built-in presets, `~/.fero/secrets.json`, live model discovery, connectivity tester
//! - `router`: live provider/model/think hot-switching, `Retry-After` backoff, and fallback failover
//! - `mock`: deterministic offline mock provider

pub mod anthropic;
pub mod catalog;
pub mod gemini;
pub mod mock;
pub mod openai_compat;
pub mod router;
pub mod stream_normalizer;
pub mod types;

pub use anthropic::{AnthropicProvider, AnthropicSseAssembler};
pub use catalog::{
    builtin_presets, delete_local_secret, discover_models, has_api_key_configured,
    infer_model_metadata, is_local_endpoint, resolve_api_key, save_local_secret,
    test_provider_connection, InferredModelMetadata,
};
pub use gemini::{GeminiProvider, GeminiSseAssembler};
pub use mock::MockLlmProvider;
pub use openai_compat::{OpenAiCompatProvider, OpenAiSseAssembler as SseAssembler};
pub use router::ProviderRouter;
pub use stream_normalizer::{
    extract_fenced_tool_calls, heal_tool_arguments, normalize_mistral_tool_id,
    synthesize_tool_call_id, RepetitionLoopDetector, SseFrame, SseFramer, ThinkSegment,
    ThinkTagParser, Utf8CarryBuffer,
};
pub use types::{
    DiscoveredModel, LlmChunk, LlmMessage, LlmProvider, LlmRequest, LlmTool, LlmToolCall,
    ModelOption, ProviderPreset, ProviderTestResult,
};
