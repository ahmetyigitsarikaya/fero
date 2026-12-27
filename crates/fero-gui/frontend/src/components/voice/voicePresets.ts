//! Voice presets, provider/mode metadata, and shared props for VoiceSettingsSection.

import type {
  SttProviderKind,
  TtsProviderKind,
  VoiceConfig,
  VoiceMode,
  VoiceStatusSnapshot,
  VoiceTestResponse,
} from "../../lib/rpcClient";

export type PresetId =
  | "zero_cost"
  | "free_cloud"
  | "local_offline"
  | "openai"
  | "custom";

export interface VoicePresetDef {
  id: PresetId;
  label: string;
  summary: string;
  apply: (current: VoiceConfig) => VoiceConfig;
  matches: (cfg: VoiceConfig) => boolean;
}

export const VOICE_PRESETS: VoicePresetDef[] = [
  {
    id: "zero_cost",
    label: "Sıfır Maliyet (Önerilen)",
    summary: "Tarayıcı STT + Edge TTS (tr-TR-AhmetNeural)",
    apply: (cur) => ({
      ...cur,
      enabled: true,
      mode: cur.mode === "off" ? "push_to_talk" : cur.mode,
      speak_responses: true,
      stt: {
        provider: "browser",
        base_url: "",
        api_key_env: "",
        model: "",
        domain_vocabulary: cur.stt.domain_vocabulary ?? [],
        filter_hallucinations: cur.stt.filter_hallucinations ?? true,
        pre_roll_ms: cur.stt.pre_roll_ms ?? 450,
      },
      tts: {
        provider: "edge_tts",
        base_url: "",
        api_key_env: "",
        model: "",
        voice: "tr-TR-AhmetNeural",
        speed: cur.tts.speed || 1.0,
        format: "mp3",
      },
    }),
    matches: (cfg) =>
      cfg.stt.provider === "browser" &&
      cfg.tts.provider === "edge_tts" &&
      cfg.tts.voice === "tr-TR-AhmetNeural",
  },
  {
    id: "free_cloud",
    label: "Ücretsiz Hızlı Bulut",
    summary: "Groq Whisper (whisper-large-v3-turbo) + Edge TTS",
    apply: (cur) => ({
      ...cur,
      enabled: true,
      mode: cur.mode === "off" ? "push_to_talk" : cur.mode,
      speak_responses: true,
      stt: {
        provider: "openai_compat",
        base_url: "https://api.groq.com/openai/v1",
        api_key_env: "GROQ_API_KEY",
        model: "whisper-large-v3-turbo",
        domain_vocabulary: cur.stt.domain_vocabulary ?? [],
        filter_hallucinations: cur.stt.filter_hallucinations ?? true,
        pre_roll_ms: cur.stt.pre_roll_ms ?? 450,
      },
      tts: {
        provider: "edge_tts",
        base_url: "",
        api_key_env: "",
        model: "",
        voice: "tr-TR-AhmetNeural",
        speed: cur.tts.speed || 1.0,
        format: "mp3",
      },
    }),
    matches: (cfg) =>
      cfg.stt.provider === "openai_compat" &&
      cfg.stt.base_url === "https://api.groq.com/openai/v1" &&
      cfg.stt.model === "whisper-large-v3-turbo" &&
      cfg.tts.provider === "edge_tts",
  },
  {
    id: "local_offline",
    label: "Lokal / Offline",
    summary: "Local Whisper (127.0.0.1:8000) + Kokoro/Piper (127.0.0.1:8880)",
    apply: (cur) => ({
      ...cur,
      enabled: true,
      mode: cur.mode === "off" ? "push_to_talk" : cur.mode,
      speak_responses: true,
      stt: {
        provider: "openai_compat",
        base_url: "http://127.0.0.1:8000/v1",
        api_key_env: "",
        model: "whisper-1",
        domain_vocabulary: cur.stt.domain_vocabulary ?? [],
        filter_hallucinations: cur.stt.filter_hallucinations ?? true,
        pre_roll_ms: cur.stt.pre_roll_ms ?? 450,
      },
      tts: {
        provider: "openai_compat",
        base_url: "http://127.0.0.1:8880/v1",
        api_key_env: "",
        model: "kokoro",
        voice: "af_heart",
        speed: cur.tts.speed || 1.0,
        format: "mp3",
      },
    }),
    matches: (cfg) =>
      cfg.stt.provider === "openai_compat" &&
      cfg.stt.base_url === "http://127.0.0.1:8000/v1" &&
      cfg.tts.provider === "openai_compat" &&
      cfg.tts.base_url === "http://127.0.0.1:8880/v1",
  },
  {
    id: "openai",
    label: "OpenAI",
    summary: "OpenAI Whisper (whisper-1) + OpenAI TTS (tts-1 / alloy)",
    apply: (cur) => ({
      ...cur,
      enabled: true,
      mode: cur.mode === "off" ? "push_to_talk" : cur.mode,
      speak_responses: true,
      stt: {
        provider: "openai_compat",
        base_url: "https://api.openai.com/v1",
        api_key_env: "OPENAI_API_KEY",
        model: "whisper-1",
        domain_vocabulary: cur.stt.domain_vocabulary ?? [],
        filter_hallucinations: cur.stt.filter_hallucinations ?? true,
        pre_roll_ms: cur.stt.pre_roll_ms ?? 450,
      },
      tts: {
        provider: "openai_compat",
        base_url: "https://api.openai.com/v1",
        api_key_env: "OPENAI_API_KEY",
        model: "tts-1",
        voice: "alloy",
        speed: cur.tts.speed || 1.0,
        format: "mp3",
      },
    }),
    matches: (cfg) =>
      cfg.stt.provider === "openai_compat" &&
      cfg.stt.base_url === "https://api.openai.com/v1" &&
      cfg.tts.provider === "openai_compat" &&
      cfg.tts.base_url === "https://api.openai.com/v1",
  },
  {
    id: "custom",
    label: "Özel (Custom)",
    summary: "STT ve TTS sağlayıcılarını bağımsız olarak yapılandır",
    apply: (cur) => ({
      ...cur,
      enabled: true,
      mode: cur.mode === "off" ? "push_to_talk" : cur.mode,
    }),
    matches: () => false,
  },
];

export const VOICE_MODES: { value: VoiceMode; label: string }[] = [
  { value: "off", label: "Kapalı" },
  { value: "dictation_only", label: "Sadece Dikte" },
  { value: "push_to_talk", label: "Bas-Konuş (Alt+V)" },
  { value: "hands_free", label: "Eller Serbest (VAD)" },
];

export const STT_PROVIDERS: { value: SttProviderKind; label: string }[] = [
  { value: "none", label: "Yok (Kapalı)" },
  { value: "browser", label: "Tarayıcı (Web Speech API)" },
  { value: "openai_compat", label: "OpenAI Uyumlu (Whisper / Groq / Lokal)" },
];

export const TTS_PROVIDERS: { value: TtsProviderKind; label: string }[] = [
  { value: "none", label: "Yok (Kapalı)" },
  { value: "browser", label: "Tarayıcı (speechSynthesis)" },
  { value: "edge_tts", label: "Edge TTS (Ücretsiz)" },
  { value: "openai_compat", label: "OpenAI Uyumlu (OpenAI / Kokoro / Lokal)" },
];

export interface VoiceSettingsSectionProps {
  voiceConfig: VoiceConfig;
  voiceStatus: VoiceStatusSnapshot | null;
  connected: boolean;
  onChange: (next: VoiceConfig) => void;
  onTestVoice?: (kind: "tts" | "stt", text?: string) => Promise<VoiceTestResponse>;
}


