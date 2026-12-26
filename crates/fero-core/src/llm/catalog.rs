//! Built-in provider presets, secure local API key lookup/storage (`~/.fero/secrets.json`),
//! live model discovery, and connectivity testing.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use fero_protocol::{ProviderConfig, ProviderKind, ThinkLevel};
use reqwest::Client;
use serde_json::Value;

use super::types::{DiscoveredModel, ProviderPreset, ProviderTestResult};
use crate::error::{CoreError, Result};
use crate::telemetry::{redact_secrets, register_secret_for_redaction};

/// Built-in presets covering every major local and cloud provider.
pub fn builtin_presets() -> Vec<ProviderPreset> {
    vec![
        ProviderPreset {
            id: "openai".into(),
            label: "OpenAI".into(),
            kind: "openai_compat".into(),
            default_base_url: "https://api.openai.com/v1".into(),
            default_model: "gpt-4o".into(),
            default_api_key_env: Some("OPENAI_API_KEY".into()),
            is_local: false,
            default_context_window: 128_000,
            supports_tools: true,
            supports_thinking: true,
        },
        ProviderPreset {
            id: "anthropic".into(),
            label: "Anthropic (Claude)".into(),
            kind: "anthropic".into(),
            default_base_url: "https://api.anthropic.com".into(),
            default_model: "claude-sonnet-4-20250514".into(),
            default_api_key_env: Some("ANTHROPIC_API_KEY".into()),
            is_local: false,
            default_context_window: 200_000,
            supports_tools: true,
            supports_thinking: true,
        },
        ProviderPreset {
            id: "gemini".into(),
            label: "Google Gemini".into(),
            kind: "gemini".into(),
            default_base_url: "https://generativelanguage.googleapis.com".into(),
            default_model: "gemini-2.5-pro".into(),
            default_api_key_env: Some("GEMINI_API_KEY".into()),
            is_local: false,
            default_context_window: 1_000_000,
            supports_tools: true,
            supports_thinking: true,
        },
        ProviderPreset {
            id: "openrouter".into(),
            label: "OpenRouter".into(),
            kind: "openai_compat".into(),
            default_base_url: "https://openrouter.ai/api/v1".into(),
            default_model: "anthropic/claude-sonnet-4".into(),
            default_api_key_env: Some("OPENROUTER_API_KEY".into()),
            is_local: false,
            default_context_window: 200_000,
            supports_tools: true,
            supports_thinking: true,
        },
        ProviderPreset {
            id: "deepseek".into(),
            label: "DeepSeek".into(),
            kind: "openai_compat".into(),
            default_base_url: "https://api.deepseek.com/v1".into(),
            default_model: "deepseek-reasoner".into(),
            default_api_key_env: Some("DEEPSEEK_API_KEY".into()),
            is_local: false,
            default_context_window: 128_000,
            supports_tools: true,
            supports_thinking: true,
        },
        ProviderPreset {
            id: "groq".into(),
            label: "Groq".into(),
            kind: "openai_compat".into(),
            default_base_url: "https://api.groq.com/openai/v1".into(),
            default_model: "llama-3.3-70b-versatile".into(),
            default_api_key_env: Some("GROQ_API_KEY".into()),
            is_local: false,
            default_context_window: 128_000,
            supports_tools: true,
            supports_thinking: false,
        },
        ProviderPreset {
            id: "xai".into(),
            label: "xAI (Grok)".into(),
            kind: "openai_compat".into(),
            default_base_url: "https://api.x.ai/v1".into(),
            default_model: "grok-3-mini".into(),
            default_api_key_env: Some("XAI_API_KEY".into()),
            is_local: false,
            default_context_window: 131_072,
            supports_tools: true,
            supports_thinking: true,
        },
        ProviderPreset {
            id: "mistral".into(),
            label: "Mistral".into(),
            kind: "openai_compat".into(),
            default_base_url: "https://api.mistral.ai/v1".into(),
            default_model: "codestral-latest".into(),
            default_api_key_env: Some("MISTRAL_API_KEY".into()),
            is_local: false,
            default_context_window: 256_000,
            supports_tools: true,
            supports_thinking: false,
        },
        ProviderPreset {
            id: "nvidia".into(),
            label: "NVIDIA NIM".into(),
            kind: "openai_compat".into(),
            default_base_url: "https://integrate.api.nvidia.com/v1".into(),
            default_model: "meta/llama-3.3-70b-instruct".into(),
            default_api_key_env: Some("NVIDIA_API_KEY".into()),
            is_local: false,
            default_context_window: 128_000,
            supports_tools: true,
            supports_thinking: true,
        },
        ProviderPreset {
            id: "together".into(),
            label: "Together AI".into(),
            kind: "openai_compat".into(),
            default_base_url: "https://api.together.xyz/v1".into(),
            default_model: "Qwen/Qwen2.5-Coder-32B-Instruct".into(),
            default_api_key_env: Some("TOGETHER_API_KEY".into()),
            is_local: false,
            default_context_window: 128_000,
            supports_tools: true,
            supports_thinking: false,
        },
        ProviderPreset {
            id: "fireworks".into(),
            label: "Fireworks AI".into(),
            kind: "openai_compat".into(),
            default_base_url: "https://api.fireworks.ai/inference/v1".into(),
            default_model: "accounts/fireworks/models/deepseek-r1".into(),
            default_api_key_env: Some("FIREWORKS_API_KEY".into()),
            is_local: false,
            default_context_window: 128_000,
            supports_tools: true,
            supports_thinking: true,
        },
        ProviderPreset {
            id: "ollama".into(),
            label: "Ollama (Local)".into(),
            kind: "openai_compat".into(),
            default_base_url: "http://127.0.0.1:11434/v1".into(),
            default_model: "qwen2.5-coder:14b".into(),
            default_api_key_env: None,
            is_local: true,
            default_context_window: 32_768,
            supports_tools: true,
            supports_thinking: true,
        },
        ProviderPreset {
            id: "lmstudio".into(),
            label: "LM Studio (Local)".into(),
            kind: "openai_compat".into(),
            default_base_url: "http://127.0.0.1:1234/v1".into(),
            default_model: "local-model".into(),
            default_api_key_env: None,
            is_local: true,
            default_context_window: 32_768,
            supports_tools: true,
            supports_thinking: true,
        },
        ProviderPreset {
            id: "llamacpp".into(),
            label: "llama.cpp / llama-server (Local)".into(),
            kind: "openai_compat".into(),
            default_base_url: "http://127.0.0.1:18080/v1".into(),
            default_model: "qwen3.5-9b".into(),
            default_api_key_env: None,
            is_local: true,
            default_context_window: 32_768,
            supports_tools: true,
            supports_thinking: true,
        },
        ProviderPreset {
            id: "vllm".into(),
            label: "vLLM (Local/Self-Hosted)".into(),
            kind: "openai_compat".into(),
            default_base_url: "http://127.0.0.1:8000/v1".into(),
            default_model: "Qwen/Qwen2.5-Coder-32B-Instruct".into(),
            default_api_key_env: None,
            is_local: true,
            default_context_window: 65_536,
            supports_tools: true,
            supports_thinking: true,
        },
        ProviderPreset {
            id: "custom".into(),
            label: "Custom OpenAI-Compatible".into(),
            kind: "openai_compat".into(),
            default_base_url: "http://127.0.0.1:8080/v1".into(),
            default_model: "default".into(),
            default_api_key_env: None,
            is_local: false,
            default_context_window: 32_768,
            supports_tools: true,
            supports_thinking: false,
        },
    ]
}

pub fn is_local_endpoint(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    lower.contains("://127.0.0.1") || lower.contains("://localhost") || lower.contains("://[::1]")
}

fn secrets_file_path() -> Option<PathBuf> {
    crate::config::resolve_fero_home().map(|h| h.join(".fero").join("secrets.json"))
}

/// Load stored provider API keys from `~/.fero/secrets.json` (user-only local secrets file).
pub fn load_local_secrets() -> HashMap<String, String> {
    let Some(path) = secrets_file_path() else {
        return HashMap::new();
    };
    let Ok(text) = std::fs::read_to_string(&path) else {
        return HashMap::new();
    };
    let map = serde_json::from_str::<HashMap<String, String>>(&text).unwrap_or_default();
    for val in map.values() {
        register_secret_for_redaction(val);
    }
    map
}

/// Save a provider API key into `~/.fero/secrets.json` atomically with restrictive permissions.
pub fn save_local_secret(provider_id: &str, api_key: &str) -> Result<()> {
    let path = secrets_file_path()
        .ok_or_else(|| CoreError::Config("cannot resolve FERO_HOME for secrets.json".into()))?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut map = load_local_secrets();
    let trimmed = api_key.trim();
    if trimmed.is_empty() {
        map.remove(provider_id);
    } else {
        register_secret_for_redaction(trimmed);
        map.insert(provider_id.to_string(), trimmed.to_string());
    }
    let json = serde_json::to_string_pretty(&map)?;
    crate::config::atomic_write_string(&path, &json)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

/// Delete a stored provider API key from `~/.fero/secrets.json`.
pub fn delete_local_secret(provider_id: &str) -> Result<()> {
    let Some(path) = secrets_file_path() else {
        return Ok(());
    };
    if !path.exists() {
        return Ok(());
    }
    let mut map = load_local_secrets();
    if map.remove(provider_id).is_some() {
        let json = serde_json::to_string_pretty(&map)?;
        crate::config::atomic_write_string(&path, &json)?;
    }
    Ok(())
}

/// Look up an env var from process environment or `~/.fero/.env`.
pub fn lookup_env_key(env_name: &str) -> Option<String> {
    if let Ok(key) = std::env::var(env_name) {
        let trimmed = key.trim();
        if !trimmed.is_empty() {
            register_secret_for_redaction(trimmed);
            return Some(trimmed.to_string());
        }
    }
    if let Some(home) = crate::config::resolve_fero_home() {
        let dotenv = home.join(".fero").join(".env");
        if let Ok(text) = std::fs::read_to_string(dotenv) {
            for line in text.lines() {
                let trimmed = line.trim_start_matches('\u{feff}').trim();
                if trimmed.is_empty() || trimmed.starts_with('#') {
                    continue;
                }
                if let Some((k, v)) = trimmed.split_once('=') {
                    if k.trim() == env_name {
                        let val = v.trim().trim_matches('"').trim_matches('\'');
                        if !val.is_empty() {
                            register_secret_for_redaction(val);
                            return Some(val.to_string());
                        }
                    }
                }
            }
        }
    }
    None
}

/// Resolve the effective API key for a provider (never returned to UI or logs):
/// 1. `~/.fero/secrets.json` entry for `config.id`
/// 2. `config.api_key_env` (from process env or `~/.fero/.env`)
/// 3. `FERO_API_KEY` global override
pub fn resolve_api_key(config: &ProviderConfig) -> Option<String> {
    let secrets = load_local_secrets();
    if let Some(val) = secrets.get(&config.id) {
        if !val.trim().is_empty() {
            register_secret_for_redaction(val);
            return Some(val.clone());
        }
    }
    if let Some(ref env_name) = config.api_key_env {
        if let Some(val) = lookup_env_key(env_name) {
            return Some(val);
        }
    }
    if let Some(val) = lookup_env_key("FERO_API_KEY") {
        return Some(val);
    }
    None
}

/// Whether a provider has an API key configured (or is a local/mock endpoint that needs none).
pub fn has_api_key_configured(config: &ProviderConfig) -> bool {
    if config.kind == ProviderKind::Mock {
        return true;
    }
    if resolve_api_key(config).is_some() {
        return true;
    }
    config
        .base_url
        .as_deref()
        .map(is_local_endpoint)
        .unwrap_or(false)
}

/// Build a shared hardened reqwest HTTP client without panicking.
pub fn build_http_client(timeout_secs: u64) -> Result<Client> {
    Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .read_timeout(Duration::from_secs(timeout_secs))
        .build()
        .map_err(|e| CoreError::LlmProvider(format!("failed to build HTTP client: {e}")))
}

/// Automatically inferred capabilities and token limits for a specific `(kind, preset, model_id)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InferredModelMetadata {
    pub context_window: u32,
    pub max_output_tokens: u32,
    pub supports_tools: bool,
    pub supports_thinking: bool,
    pub supported_think_levels: Vec<ThinkLevel>,
}

/// Infer whether a model ID supports multimodal image inputs (`images` / `image_url`).
pub fn model_supports_vision(kind: ProviderKind, model_id: &str) -> bool {
    match kind {
        ProviderKind::Anthropic | ProviderKind::Gemini | ProviderKind::Mock => true,
        ProviderKind::OpenAiCompat => {
            let m = model_id.trim().to_ascii_lowercase();
            m.contains("vl")
                || m.contains("vision")
                || m.contains("4o")
                || m.contains("gpt-4.1")
                || m.contains("gpt-4.5")
                || m.contains("gpt-5")
                || m.starts_with("o1")
                || m.starts_with("o3")
                || m.starts_with("o4")
                || m.contains("pixtral")
                || m.contains("llava")
                || m.contains("gemma-3")
                || m.contains("gemini")
                || m.contains("claude")
                || m.contains("qwen3.5")
        }
    }
}

/// Infer context window, output token cap, and per-model thinking capabilities from
/// model ID + provider dialect/preset (OpenCode-style automatic defaults).
pub fn infer_model_metadata(
    kind: ProviderKind,
    preset: Option<&str>,
    model_id: &str,
) -> InferredModelMetadata {
    let m = model_id.trim().to_ascii_lowercase();
    let p = preset.unwrap_or("").trim().to_ascii_lowercase();
    let all_levels = vec![
        ThinkLevel::Off,
        ThinkLevel::Low,
        ThinkLevel::Medium,
        ThinkLevel::High,
    ];

    if kind == ProviderKind::Mock {
        return InferredModelMetadata {
            context_window: 32_768,
            max_output_tokens: 4_096,
            supports_tools: true,
            supports_thinking: false,
            supported_think_levels: Vec::new(),
        };
    }

    // 1. Anthropic / Claude
    if kind == ProviderKind::Anthropic || m.contains("claude") {
        let thinking = m.contains("claude-sonnet-4")
            || m.contains("claude-opus-4")
            || m.contains("claude-3-7")
            || m.contains("claude-3.7")
            || m.contains("thinking");
        return InferredModelMetadata {
            context_window: 200_000,
            max_output_tokens: if thinking { 16_384 } else { 8_192 },
            supports_tools: true,
            supports_thinking: thinking,
            supported_think_levels: if thinking { all_levels } else { Vec::new() },
        };
    }

    // 2. Google Gemini
    if kind == ProviderKind::Gemini || m.contains("gemini") {
        let thinking = m.contains("2.5") || m.contains("gemini-3") || m.contains("thinking");
        return InferredModelMetadata {
            context_window: if m.contains("1.5-pro") {
                2_000_000
            } else {
                1_048_576
            },
            max_output_tokens: 8_192,
            supports_tools: true,
            supports_thinking: thinking,
            supported_think_levels: if thinking { all_levels } else { Vec::new() },
        };
    }

    // 3. OpenAI o-series / GPT-5 / GPT-4 families
    if m.starts_with("o1")
        || m.starts_with("o3")
        || m.starts_with("o4")
        || m.contains("/o1")
        || m.contains("/o3")
        || m.contains("/o4")
        || m.contains("gpt-5")
    {
        return InferredModelMetadata {
            context_window: if m.contains("gpt-5") {
                400_000
            } else {
                200_000
            },
            max_output_tokens: 16_384,
            supports_tools: true,
            supports_thinking: true,
            supported_think_levels: all_levels,
        };
    }
    if m.contains("gpt-4.1") {
        return InferredModelMetadata {
            context_window: 1_047_576,
            max_output_tokens: 16_384,
            supports_tools: true,
            supports_thinking: false,
            supported_think_levels: Vec::new(),
        };
    }
    if m.contains("gpt-4o") || m.contains("gpt-4-turbo") {
        return InferredModelMetadata {
            context_window: 128_000,
            max_output_tokens: 16_384,
            supports_tools: true,
            supports_thinking: false,
            supported_think_levels: Vec::new(),
        };
    }

    // 4. DeepSeek
    if m.contains("deepseek-reasoner") || m.contains("deepseek-r1") || m.contains("/r1") {
        return InferredModelMetadata {
            context_window: 128_000,
            max_output_tokens: 8_192,
            supports_tools: true,
            supports_thinking: true,
            supported_think_levels: vec![ThinkLevel::Off, ThinkLevel::Medium, ThinkLevel::High],
        };
    }
    if m.contains("deepseek") {
        return InferredModelMetadata {
            context_window: 128_000,
            max_output_tokens: 8_192,
            supports_tools: true,
            supports_thinking: false,
            supported_think_levels: Vec::new(),
        };
    }

    // 5. Qwen3 / Qwen3.5 / QwQ
    if m.contains("qwen3") || m.contains("qwq") {
        return InferredModelMetadata {
            context_window: if p == "llamacpp" || p == "ollama" || p == "lmstudio" {
                32_768
            } else {
                131_072
            },
            max_output_tokens: 8_192,
            supports_tools: true,
            supports_thinking: true,
            supported_think_levels: all_levels,
        };
    }
    if m.contains("qwen2.5") {
        return InferredModelMetadata {
            context_window: if p == "llamacpp" || p == "ollama" || p == "lmstudio" {
                32_768
            } else {
                128_000
            },
            max_output_tokens: 8_192,
            supports_tools: true,
            supports_thinking: false,
            supported_think_levels: Vec::new(),
        };
    }

    // 6. xAI Grok
    if m.contains("grok-3-mini") {
        return InferredModelMetadata {
            context_window: 131_072,
            max_output_tokens: 8_192,
            supports_tools: true,
            supports_thinking: true,
            supported_think_levels: vec![ThinkLevel::Off, ThinkLevel::Low, ThinkLevel::High],
        };
    }
    if m.contains("grok") {
        return InferredModelMetadata {
            context_window: 131_072,
            max_output_tokens: 8_192,
            supports_tools: true,
            supports_thinking: false,
            supported_think_levels: Vec::new(),
        };
    }

    // 7. Mistral / Codestral
    if m.contains("codestral") || m.contains("mistral-large") || m.contains("devstral") {
        return InferredModelMetadata {
            context_window: 256_000,
            max_output_tokens: 8_192,
            supports_tools: true,
            supports_thinking: m.contains("magistral"),
            supported_think_levels: if m.contains("magistral") {
                all_levels
            } else {
                Vec::new()
            },
        };
    }

    // 8. NVIDIA Nemotron / general reasoning models
    let generic_thinking = m.contains("thinking")
        || m.contains("reasoner")
        || m.contains("nemotron-3.5")
        || m.contains("nemotron-ultra")
        || m.contains("gpt-oss");
    let default_ctx = match p.as_str() {
        "ollama" | "lmstudio" | "llamacpp" => 32_768,
        "vllm" => 65_536,
        _ => 128_000,
    };

    InferredModelMetadata {
        context_window: default_ctx,
        max_output_tokens: 8_192,
        supports_tools: true,
        supports_thinking: generic_thinking,
        supported_think_levels: if generic_thinking {
            all_levels
        } else {
            Vec::new()
        },
    }
}

/// Curated Anthropic model catalog (used when `/v1/models` is unavailable or unauthorized).
pub fn curated_anthropic_models() -> Vec<DiscoveredModel> {
    let entries = [
        ("claude-opus-4-20250514", "Claude Opus 4"),
        ("claude-sonnet-4-20250514", "Claude Sonnet 4"),
        ("claude-3-7-sonnet-20250219", "Claude 3.7 Sonnet"),
        ("claude-3-5-haiku-20241022", "Claude 3.5 Haiku"),
    ];
    entries
        .into_iter()
        .map(|(id, name)| {
            let meta = infer_model_metadata(ProviderKind::Anthropic, Some("anthropic"), id);
            DiscoveredModel {
                id: id.into(),
                display_name: Some(name.into()),
                context_window: Some(meta.context_window),
                max_output_tokens: Some(meta.max_output_tokens),
                supports_tools: meta.supports_tools,
                supports_thinking: meta.supports_thinking,
                supported_think_levels: meta.supported_think_levels,
            }
        })
        .collect()
}

/// Live-fetch available models for any provider (OpenAI `/v1/models`, Ollama `/api/tags`,
/// Gemini `/v1beta/models`, Anthropic `/v1/models` with curated fallback).
pub async fn discover_models(config: &ProviderConfig) -> Result<Vec<DiscoveredModel>> {
    if config.kind == ProviderKind::Mock {
        return Ok(vec![DiscoveredModel {
            id: config.model.clone(),
            display_name: Some("Mock Echo Provider".into()),
            context_window: Some(32_768),
            max_output_tokens: Some(4_096),
            supports_tools: true,
            supports_thinking: false,
            supported_think_levels: Vec::new(),
        }]);
    }

    let client = build_http_client(15)?;
    let api_key = resolve_api_key(config);

    match config.kind {
        ProviderKind::Anthropic => {
            let base = config
                .base_url
                .clone()
                .unwrap_or_else(|| "https://api.anthropic.com".into());
            let url = format!("{}/v1/models", base.trim_end_matches('/'));
            if let Some(key) = api_key {
                let resp = client
                    .get(&url)
                    .header("x-api-key", key)
                    .header("anthropic-version", "2023-06-01")
                    .timeout(Duration::from_secs(8))
                    .send()
                    .await;
                if let Ok(r) = resp {
                    if r.status().is_success() {
                        if let Ok(json) = r.json::<Value>().await {
                            if let Some(arr) = json.get("data").and_then(|d| d.as_array()) {
                                let models: Vec<DiscoveredModel> = arr
                                    .iter()
                                    .filter_map(|m| {
                                        let id = m.get("id")?.as_str()?.to_string();
                                        let display = m
                                            .get("display_name")
                                            .and_then(|d| d.as_str())
                                            .map(String::from);
                                        let meta = infer_model_metadata(
                                            ProviderKind::Anthropic,
                                            config.preset.as_deref(),
                                            &id,
                                        );
                                        Some(DiscoveredModel {
                                            supports_thinking: meta.supports_thinking,
                                            supported_think_levels: meta.supported_think_levels,
                                            id,
                                            display_name: display,
                                            context_window: Some(meta.context_window),
                                            max_output_tokens: Some(meta.max_output_tokens),
                                            supports_tools: meta.supports_tools,
                                        })
                                    })
                                    .collect();
                                if !models.is_empty() {
                                    return Ok(models);
                                }
                            }
                        }
                    }
                }
            }
            Ok(curated_anthropic_models())
        }
        ProviderKind::Gemini => {
            let base = config
                .base_url
                .clone()
                .unwrap_or_else(|| "https://generativelanguage.googleapis.com".into());
            let url = format!("{}/v1beta/models", base.trim_end_matches('/'));
            let mut req = client.get(&url).timeout(Duration::from_secs(8));
            if let Some(key) = api_key {
                req = req.header("x-goog-api-key", key);
            }
            let resp = req.send().await.map_err(|e| {
                CoreError::LlmProvider(redact_secrets(&format!(
                    "Gemini models request failed: {e}"
                )))
            })?;
            if !resp.status().is_success() {
                let status = resp.status();
                let body = resp.text().await.unwrap_or_default();
                return Err(CoreError::LlmProvider(redact_secrets(&format!(
                    "Gemini models HTTP {status}: {body}"
                ))));
            }
            let json: Value = resp
                .json()
                .await
                .map_err(|e| CoreError::LlmProvider(format!("invalid Gemini models JSON: {e}")))?;
            let models = json
                .get("models")
                .and_then(|m| m.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|m| {
                            let raw_name = m.get("name")?.as_str()?;
                            let id = raw_name
                                .strip_prefix("models/")
                                .unwrap_or(raw_name)
                                .to_string();
                            let display_name = m
                                .get("displayName")
                                .and_then(|v| v.as_str())
                                .map(String::from);
                            let meta = infer_model_metadata(
                                ProviderKind::Gemini,
                                config.preset.as_deref(),
                                &id,
                            );
                            let context_window = m
                                .get("inputTokenLimit")
                                .and_then(|v| v.as_u64())
                                .map(|n| n as u32)
                                .or(Some(meta.context_window));
                            let max_output_tokens = m
                                .get("outputTokenLimit")
                                .and_then(|v| v.as_u64())
                                .map(|n| n as u32)
                                .or(Some(meta.max_output_tokens));
                            Some(DiscoveredModel {
                                id,
                                display_name,
                                context_window,
                                max_output_tokens,
                                supports_tools: meta.supports_tools,
                                supports_thinking: meta.supports_thinking,
                                supported_think_levels: meta.supported_think_levels,
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            Ok(models)
        }
        ProviderKind::OpenAiCompat => {
            let base = config
                .base_url
                .clone()
                .unwrap_or_else(|| "https://api.openai.com/v1".into());
            let trimmed = base.trim_end_matches('/');

            // Special Ollama native `/api/tags` discovery when pointing at Ollama port 11434 or preset=ollama
            let is_ollama =
                config.preset.as_deref() == Some("ollama") || trimmed.contains(":11434");
            if is_ollama {
                let root = trimmed.strip_suffix("/v1").unwrap_or(trimmed);
                let tags_url = format!("{root}/api/tags");
                if let Ok(resp) = client
                    .get(&tags_url)
                    .timeout(Duration::from_secs(5))
                    .send()
                    .await
                {
                    if resp.status().is_success() {
                        if let Ok(json) = resp.json::<Value>().await {
                            if let Some(arr) = json.get("models").and_then(|m| m.as_array()) {
                                let models: Vec<DiscoveredModel> = arr
                                    .iter()
                                    .filter_map(|m| {
                                        let id = m.get("name")?.as_str()?.to_string();
                                        let meta = infer_model_metadata(
                                            ProviderKind::OpenAiCompat,
                                            Some("ollama"),
                                            &id,
                                        );
                                        Some(DiscoveredModel {
                                            supports_thinking: meta.supports_thinking,
                                            supported_think_levels: meta.supported_think_levels,
                                            id,
                                            display_name: None,
                                            context_window: Some(meta.context_window),
                                            max_output_tokens: Some(meta.max_output_tokens),
                                            supports_tools: meta.supports_tools,
                                        })
                                    })
                                    .collect();
                                if !models.is_empty() {
                                    return Ok(models);
                                }
                            }
                        }
                    }
                }
            }

            let url = format!("{trimmed}/models");
            let mut req = client.get(&url).timeout(Duration::from_secs(8));
            if let Some(key) = api_key {
                req = req.header("Authorization", format!("Bearer {key}"));
            }
            for (k, v) in &config.extra_headers {
                req = req.header(k.as_str(), v.as_str());
            }
            let resp = req.send().await.map_err(|e| {
                CoreError::LlmProvider(redact_secrets(&format!("models request failed: {e}")))
            })?;
            if !resp.status().is_success() {
                let status = resp.status();
                let body = resp.text().await.unwrap_or_default();
                return Err(CoreError::LlmProvider(redact_secrets(&format!(
                    "models HTTP {status}: {body}"
                ))));
            }
            let json: Value = resp
                .json()
                .await
                .map_err(|e| CoreError::LlmProvider(format!("invalid models JSON: {e}")))?;
            let list = json
                .get("data")
                .or_else(|| json.get("models"))
                .and_then(|d| d.as_array());
            let models = list
                .map(|arr| {
                    arr.iter()
                        .filter_map(|m| {
                            let id = m.get("id").or_else(|| m.get("name"))?.as_str()?.to_string();
                            let display_name = m
                                .get("name")
                                .and_then(|v| v.as_str())
                                .filter(|s| *s != id)
                                .map(String::from);
                            let meta =
                                infer_model_metadata(config.kind, config.preset.as_deref(), &id);
                            let context_window = m
                                .get("context_length")
                                .or_else(|| m.get("n_ctx_train"))
                                .or_else(|| m.get("max_model_len"))
                                .and_then(|v| v.as_u64())
                                .map(|n| n as u32)
                                .or(Some(meta.context_window));
                            let max_output_tokens = m
                                .get("top_provider")
                                .and_then(|tp| tp.get("max_completion_tokens"))
                                .or_else(|| m.get("max_output_tokens"))
                                .and_then(|v| v.as_u64())
                                .map(|n| n as u32)
                                .or(Some(meta.max_output_tokens));
                            Some(DiscoveredModel {
                                id,
                                display_name,
                                context_window,
                                max_output_tokens,
                                supports_tools: meta.supports_tools,
                                supports_thinking: meta.supports_thinking,
                                supported_think_levels: meta.supported_think_levels,
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            Ok(models)
        }
        ProviderKind::Mock => unreachable!(),
    }
}

/// Test connectivity + latency + model discovery for a provider.
pub async fn test_provider_connection(config: &ProviderConfig) -> ProviderTestResult {
    let start = Instant::now();
    if config.kind == ProviderKind::Mock {
        return ProviderTestResult {
            ok: true,
            latency_ms: 1,
            discovered_models: vec![DiscoveredModel {
                id: config.model.clone(),
                display_name: Some("Mock Echo Provider".into()),
                context_window: Some(32_768),
                max_output_tokens: Some(4_096),
                supports_tools: true,
                supports_thinking: false,
                supported_think_levels: Vec::new(),
            }],
            error: None,
        };
    }

    match discover_models(config).await {
        Ok(models) => ProviderTestResult {
            ok: true,
            latency_ms: start.elapsed().as_millis() as u64,
            discovered_models: models,
            error: None,
        },
        Err(err) => ProviderTestResult {
            ok: false,
            latency_ms: start.elapsed().as_millis() as u64,
            discovered_models: Vec::new(),
            error: Some(redact_secrets(&err.to_string())),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_supports_vision_identifies_multimodal_vs_text_only() {
        assert!(model_supports_vision(
            ProviderKind::OpenAiCompat,
            "nvidia/nemotron-3.5-super-vl-120b-a12b"
        ));
        assert!(model_supports_vision(ProviderKind::OpenAiCompat, "gpt-4o"));
        assert!(model_supports_vision(
            ProviderKind::Anthropic,
            "claude-sonnet-4"
        ));
        assert!(model_supports_vision(
            ProviderKind::Gemini,
            "gemini-2.5-flash"
        ));
        assert!(!model_supports_vision(
            ProviderKind::OpenAiCompat,
            "deepseek-r1"
        ));
        assert!(!model_supports_vision(
            ProviderKind::OpenAiCompat,
            "qwen3-coder-480b"
        ));
    }
}
