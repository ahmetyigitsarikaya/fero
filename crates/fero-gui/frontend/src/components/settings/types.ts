//! Shared types, section metadata, and config cloning helpers for SettingsView.

import {
  Cpu,
  GitBranch,
  Mic,
  MousePointerClick,
  Puzzle,
  Shield,
  Sliders,
  Stethoscope,
  Zap,
} from "lucide-react";
import type {
  BrainMemoryStatus,
  CapabilityDescriptor,
  ConfigUpdatePatch,
  CostTier,
  DaemonHealth,
  DoctorReport,
  FeroFullConfig,
  LogLevel,
  McpServerStatus,
  ModelOption,
  ModelPoolEntry,
  PermissionProfile,
  PermissionRule,
  ThinkLevel,
  UiPreferences,
} from "../../lib/protocol";
import {
  createDefaultInteractionConfig,
  createDefaultSwarmConfig,
  createDefaultVoiceConfig,
} from "../../store/useFeroStore";
import type {
  InteractionConfig,
  VoiceConfig,
  VoiceStatusSnapshot,
  VoiceTestResponse,
} from "../../lib/rpcClient";
import type { SwarmSubTab } from "../SwarmWorktreeView";

export type SettingsSection =
  | "general"
  | "providers"
  | "voice"
  | "interaction"
  | "swarm"
  | "permissions"
  | "capabilities"
  | "automations"
  | "diagnostics";

export interface SettingsViewProps {
  fullConfig: (FeroFullConfig & {
    voice?: VoiceConfig;
    interaction?: InteractionConfig;
  }) | null;
  health: DaemonHealth | null;
  modelOptions?: ModelOption[];
  modelPool: ModelPoolEntry[];
  permissionRules: PermissionRule[];
  capabilities: CapabilityDescriptor[];
  mcpServers: McpServerStatus[];
  brainMemory?: BrainMemoryStatus;
  doctorReport: DoctorReport | null;
  uiPrefs: UiPreferences;
  voiceStatus?: VoiceStatusSnapshot | null;
  initialSection?: SettingsSection;
  connected: boolean;
  onRefreshConfig: () => Promise<void>;
  onUpdateConfig: (
    patch: ConfigUpdatePatch & {
      voice?: Partial<VoiceConfig>;
      interaction?: Partial<InteractionConfig>;
    },
  ) => Promise<{ saved_path: string } | void>;
  onTestVoice?: (kind: "tts" | "stt", text?: string) => Promise<VoiceTestResponse>;
  onAddPermissionRule: (action: string, target: string) => Promise<void>;
  onDeletePermissionRule: (action: string, target: string) => Promise<void>;
  onRunDoctor: () => Promise<DoctorReport | null>;
  onSetUiPrefs: (patch: Partial<UiPreferences>) => void;
  onOpenModelsModal: () => void;
  onOpenSwarmTab: (tab: SwarmSubTab) => void;
  onOpenCapabilities: () => void;
  onOpenAutomations: () => void;
  onReindexCapabilities: () => Promise<void>;
  onRefreshMcp: () => Promise<void>;
  onOpenLogsFolder: (dir: string) => void;
}

export const SECTIONS: {
  id: SettingsSection;
  label: string;
  icon: typeof Sliders;
}[] = [
  { id: "general", label: "General & Workspace", icon: Sliders },
  { id: "providers", label: "Providers & Models", icon: Cpu },
  { id: "voice", label: "Sesli Sohbet", icon: Mic },
  { id: "interaction", label: "Masaüstü Kontrolü", icon: MousePointerClick },
  { id: "swarm", label: "Swarm & Multi-Agent", icon: GitBranch },
  { id: "permissions", label: "Permissions & Safety", icon: Shield },
  { id: "capabilities", label: "Capabilities, Skills & MCP", icon: Puzzle },
  { id: "automations", label: "Automations & Budgets", icon: Zap },
  { id: "diagnostics", label: "Logs & Doctor", icon: Stethoscope },
];

export const PROFILES: PermissionProfile[] = ["safe", "dev", "turbo"];
export const THINK_LEVELS: { value: ThinkLevel; label: string }[] = [
  { value: "off", label: "Off" },
  { value: "low", label: "Low" },
  { value: "medium", label: "Medium" },
  { value: "high", label: "High" },
];
export const COST_TIERS: { value: CostTier; label: string }[] = [
  { value: "free", label: "Free" },
  { value: "low", label: "Low" },
  { value: "mid", label: "Mid" },
  { value: "high", label: "High" },
];
export const LOG_LEVELS: LogLevel[] = ["debug", "info", "warn", "error"];
export const RULE_ACTIONS = [
  "run_shell",
  "write_file",
  "edit_file",
  "append_file",
  "delete_file",
  "mcp_tool",
  "spawn_subagent",
];

export type FullConfigWithVoice = FeroFullConfig & {
  voice: VoiceConfig;
  interaction: InteractionConfig;
};

export function fallbackFullConfig(health: DaemonHealth | null): FullConfigWithVoice {
  return {
    general: {
      default_profile: health?.profile ?? "dev",
      auto_seed_skills_on_project_add: true,
      workspace_root: health?.project_root ?? "",
      global_config_path: "~/.fero/config.toml",
      project_config_path: ".fero/config.toml",
    },
    llm: {
      active_provider: health?.active_provider ?? health?.provider ?? "",
      active_model: health?.active_model ?? health?.model ?? "",
      has_api_key: false,
      api_key_env: null,
      think_level: health?.think_level ?? "off",
      max_context_tokens: health?.max_context_tokens ?? 32768,
      compaction_threshold_ratio: 0.75,
      stream_enabled: true,
      request_timeout_sec: 120,
      max_agent_turns: 40,
      max_auto_continues: 3,
    },
    swarm: createDefaultSwarmConfig(),
    permissions: {
      active_profile: health?.profile ?? "dev",
      shell_default_timeout_ms: 30_000,
      shell_max_timeout_ms: 300_000,
      allow_always_rules: [],
    },
    automations: {
      enabled: true,
      default_cooldown_sec: 60,
      default_daily_token_budget: 200_000,
    },
    telemetry: {
      log_level: "info",
      log_dir: health?.log_dir ?? "",
      max_log_file_mb: 25,
      retain_days: 14,
    },
    voice: createDefaultVoiceConfig(),
    interaction: createDefaultInteractionConfig(),
  };
}

export function cloneVoiceConfig(v?: VoiceConfig | null): VoiceConfig {
  const base = v ?? createDefaultVoiceConfig();
  return {
    ...base,
    stt: { ...base.stt },
    tts: { ...base.tts },
  };
}

export function cloneInteractionConfig(
  cfg?: InteractionConfig | null,
): InteractionConfig {
  return {
    ...createDefaultInteractionConfig(),
    ...(cfg ?? {}),
  };
}

export function cloneConfig(
  cfg: FullConfigWithVoice,
): FullConfigWithVoice & {
  voice: VoiceConfig;
  interaction: InteractionConfig;
} {
  return {
    general: { ...cfg.general },
    llm: { ...cfg.llm },
    swarm: {
      ...cfg.swarm,
      allowed_providers: [...(cfg.swarm.allowed_providers ?? [])],
    },
    permissions: {
      ...cfg.permissions,
      allow_always_rules: [...(cfg.permissions.allow_always_rules ?? [])],
    },
    automations: { ...cfg.automations },
    telemetry: { ...cfg.telemetry },
    voice: cloneVoiceConfig(cfg.voice),
    interaction: cloneInteractionConfig(cfg.interaction),
  };
}


