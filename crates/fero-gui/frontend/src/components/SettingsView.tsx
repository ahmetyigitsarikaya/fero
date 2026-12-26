import { useEffect, useMemo, useState } from "react";
import {
  Activity,
  Check,
  Copy,
  Cpu,
  FolderOpen,
  GitBranch,
  Loader2,
  Mic,
  MousePointerClick,
  Plus,
  Puzzle,
  RefreshCw,
  RotateCcw,
  Save,
  Shield,
  Sliders,
  Stethoscope,
  Trash2,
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
  SwarmConfig,
  ThinkLevel,
  UiPreferences,
} from "../lib/protocol";
import {
  createDefaultInteractionConfig,
  createDefaultSwarmConfig,
  createDefaultVoiceConfig,
  resolveActiveModelCapabilities,
} from "../store/useFeroStore";
import type {
  InteractionConfig,
  InteractionMode,
  VoiceConfig,
  VoiceStatusSnapshot,
  VoiceTestResponse,
} from "../lib/rpcClient";
import type { SwarmSubTab } from "./SwarmWorktreeView";
import { VoiceSettingsSection } from "./VoiceSettingsSection";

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

interface SettingsViewProps {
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

const SECTIONS: {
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

const PROFILES: PermissionProfile[] = ["safe", "dev", "turbo"];
const THINK_LEVELS: { value: ThinkLevel; label: string }[] = [
  { value: "off", label: "Off" },
  { value: "low", label: "Low" },
  { value: "medium", label: "Medium" },
  { value: "high", label: "High" },
];
const COST_TIERS: { value: CostTier; label: string }[] = [
  { value: "free", label: "Free" },
  { value: "low", label: "Low" },
  { value: "mid", label: "Mid" },
  { value: "high", label: "High" },
];
const LOG_LEVELS: LogLevel[] = ["debug", "info", "warn", "error"];
const RULE_ACTIONS = [
  "run_shell",
  "write_file",
  "edit_file",
  "append_file",
  "delete_file",
  "mcp_tool",
  "spawn_subagent",
];

type FullConfigWithVoice = FeroFullConfig & {
  voice?: VoiceConfig;
  interaction?: InteractionConfig;
};

function fallbackFullConfig(health: DaemonHealth | null): FullConfigWithVoice {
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

function cloneVoiceConfig(v?: VoiceConfig | null): VoiceConfig {
  const base = v ?? createDefaultVoiceConfig();
  return {
    ...base,
    stt: { ...base.stt },
    tts: { ...base.tts },
  };
}

function cloneInteractionConfig(
  cfg?: InteractionConfig | null,
): InteractionConfig {
  return {
    ...createDefaultInteractionConfig(),
    ...(cfg ?? {}),
  };
}

function cloneConfig(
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

export function SettingsView({
  fullConfig,
  health,
  modelOptions = [],
  modelPool,
  permissionRules,
  capabilities,
  mcpServers,
  brainMemory,
  doctorReport,
  uiPrefs,
  voiceStatus = null,
  initialSection = "general",
  connected,
  onRefreshConfig,
  onUpdateConfig,
  onTestVoice,
  onAddPermissionRule,
  onDeletePermissionRule,
  onRunDoctor,
  onSetUiPrefs,
  onOpenModelsModal,
  onOpenSwarmTab,
  onOpenCapabilities,
  onOpenAutomations,
  onReindexCapabilities,
  onRefreshMcp,
  onOpenLogsFolder,
}: SettingsViewProps) {
  const [activeSection, setActiveSection] = useState<SettingsSection>(initialSection);
  const [scope, setScope] = useState<"project" | "global">("project");
  const baseline = useMemo<
    FullConfigWithVoice & {
      voice: VoiceConfig;
      interaction: InteractionConfig;
    }
  >(() => {
    const base = fullConfig ?? fallbackFullConfig(health);
    return {
      ...base,
      voice: cloneVoiceConfig(base.voice ?? voiceStatus?.config),
      interaction: cloneInteractionConfig(base.interaction),
    };
  }, [fullConfig, health, voiceStatus?.config]);
  const [draft, setDraft] = useState(() => cloneConfig(baseline));
  const [saving, setSaving] = useState(false);
  const [busyAction, setBusyAction] = useState<string | null>(null);
  const [statusMsg, setStatusMsg] = useState<{ kind: "ok" | "err"; text: string } | null>(
    null,
  );
  const [copiedBundle, setCopiedBundle] = useState(false);

  // AllowAlways rule add form
  const [newRuleAction, setNewRuleAction] = useState("run_shell");
  const [newRuleTarget, setNewRuleTarget] = useState("");

  useEffect(() => {
    setActiveSection(initialSection);
  }, [initialSection]);

  useEffect(() => {
    setDraft(cloneConfig(baseline));
  }, [baseline]);

  const isDirty = useMemo(() => {
    return (
      JSON.stringify({
        general: draft.general,
        llm: draft.llm,
        swarm: draft.swarm,
        permissions: {
          active_profile: draft.permissions.active_profile,
          shell_default_timeout_ms: draft.permissions.shell_default_timeout_ms,
          shell_max_timeout_ms: draft.permissions.shell_max_timeout_ms,
        },
        automations: draft.automations,
        telemetry: draft.telemetry,
        voice: draft.voice,
        interaction: draft.interaction,
      }) !==
      JSON.stringify({
        general: baseline.general,
        llm: baseline.llm,
        swarm: baseline.swarm,
        permissions: {
          active_profile: baseline.permissions.active_profile,
          shell_default_timeout_ms: baseline.permissions.shell_default_timeout_ms,
          shell_max_timeout_ms: baseline.permissions.shell_max_timeout_ms,
        },
        automations: baseline.automations,
        telemetry: baseline.telemetry,
        voice: baseline.voice,
        interaction: baseline.interaction,
      })
    );
  }, [draft, baseline]);

  const availableProviders = useMemo(() => {
    const set = new Set<string>();
    for (const entry of modelPool) {
      set.add(entry.provider);
    }
    for (const prov of draft.swarm.allowed_providers) {
      set.add(prov);
    }
    return Array.from(set).sort((a, b) => a.localeCompare(b));
  }, [modelPool, draft.swarm.allowed_providers]);

  const updateSwarmDraft = (patch: Partial<SwarmConfig>) => {
    setDraft((prev) => ({
      ...prev,
      swarm: { ...prev.swarm, ...patch },
    }));
  };

  const toggleAllowedProvider = (provider: string) => {
    const current = draft.swarm.allowed_providers;
    const next = current.includes(provider)
      ? current.filter((p) => p !== provider)
      : [...current, provider];
    updateSwarmDraft({ allowed_providers: next });
  };

  const handleSave = async () => {
    if (!connected) return;
    setSaving(true);
    setStatusMsg(null);
    try {
      const patch: ConfigUpdatePatch & {
        voice?: Partial<VoiceConfig>;
        interaction?: Partial<InteractionConfig>;
      } = {
        scope,
        general: {
          default_profile: draft.general.default_profile,
          auto_seed_skills_on_project_add:
            draft.general.auto_seed_skills_on_project_add,
        },
        llm: {
          think_level: draft.llm.think_level,
          max_context_tokens: draft.llm.max_context_tokens,
          compaction_threshold_ratio: draft.llm.compaction_threshold_ratio,
          stream_enabled: draft.llm.stream_enabled,
          request_timeout_sec: draft.llm.request_timeout_sec,
          max_agent_turns: draft.llm.max_agent_turns ?? 40,
          max_auto_continues: draft.llm.max_auto_continues ?? 3,
        },
        swarm: { ...draft.swarm },
        permissions: {
          active_profile: draft.permissions.active_profile,
          shell_default_timeout_ms: draft.permissions.shell_default_timeout_ms,
          shell_max_timeout_ms: draft.permissions.shell_max_timeout_ms,
        },
        automations: { ...draft.automations },
        telemetry: {
          log_level: draft.telemetry.log_level,
          max_log_file_mb: draft.telemetry.max_log_file_mb,
          retain_days: draft.telemetry.retain_days,
        },
        voice: cloneVoiceConfig(draft.voice),
        interaction: cloneInteractionConfig(draft.interaction),
      };
      const res = await onUpdateConfig(patch);
      setStatusMsg({
        kind: "ok",
        text: res?.saved_path
          ? `Saved ${scope} configuration to ${res.saved_path}.`
          : `Saved ${scope} configuration.`,
      });
    } catch (err) {
      setStatusMsg({
        kind: "err",
        text: err instanceof Error ? err.message : String(err),
      });
    } finally {
      setSaving(false);
    }
  };

  const handleReset = () => {
    setDraft(cloneConfig(baseline));
    setStatusMsg(null);
  };

  const handleAddRule = async () => {
    const action = newRuleAction.trim();
    const target = newRuleTarget.trim();
    if (!action || !target) return;
    setBusyAction("add-rule");
    setStatusMsg(null);
    try {
      await onAddPermissionRule(action, target);
      setNewRuleTarget("");
      setStatusMsg({ kind: "ok", text: `Added AllowAlways rule for ${action} (${target}).` });
    } catch (err) {
      setStatusMsg({
        kind: "err",
        text: err instanceof Error ? err.message : String(err),
      });
    } finally {
      setBusyAction(null);
    }
  };

  const handleDeleteRule = async (rule: PermissionRule) => {
    setBusyAction(`del-${rule.action}-${rule.target}`);
    setStatusMsg(null);
    try {
      await onDeletePermissionRule(rule.action, rule.target);
    } catch (err) {
      setStatusMsg({
        kind: "err",
        text: err instanceof Error ? err.message : String(err),
      });
    } finally {
      setBusyAction(null);
    }
  };

  const handleRunDoctor = async () => {
    setBusyAction("doctor");
    setStatusMsg(null);
    try {
      await onRunDoctor();
    } catch (err) {
      setStatusMsg({
        kind: "err",
        text: err instanceof Error ? err.message : String(err),
      });
    } finally {
      setBusyAction(null);
    }
  };

  const handleCopyBundle = async () => {
    const bundle = {
      exported_at: new Date().toISOString(),
      health,
      config: fullConfig,
      doctor: doctorReport,
      ui_preferences: uiPrefs,
    };
    try {
      await navigator.clipboard.writeText(JSON.stringify(bundle, null, 2));
      setCopiedBundle(true);
      setTimeout(() => setCopiedBundle(false), 1800);
    } catch {
      setStatusMsg({ kind: "err", text: "Could not access system clipboard." });
    }
  };

  const capCounts = health?.capabilities ?? {
    total: capabilities.length,
    skills: capabilities.filter((c) => c.kind === "skill").length,
    python_tools: capabilities.filter((c) => c.kind === "python_tool").length,
    mcp_tools: capabilities.filter((c) => c.kind === "mcp_tool").length,
    slash_commands: capabilities.filter((c) => c.kind === "slash_command").length,
    automations: capabilities.filter((c) => c.kind === "automation").length,
  };

  const uvAvailable = doctorReport?.uv_available ?? health?.uv_available ?? false;
  const effectiveBrain = brainMemory ?? doctorReport?.brain_memory ?? health?.brain_memory;
  const compactionPercent = Math.round(draft.llm.compaction_threshold_ratio * 100);
  const activeModelCaps = useMemo(
    () =>
      resolveActiveModelCapabilities(
        modelOptions,
        draft.llm.active_provider || health?.active_provider || health?.provider,
        draft.llm.active_model || health?.active_model || health?.model,
        health,
      ),
    [modelOptions, draft.llm.active_provider, draft.llm.active_model, health],
  );
  const visibleThinkLevels = useMemo(
    () =>
      activeModelCaps.supportsThinking
        ? THINK_LEVELS.filter((lvl) =>
            activeModelCaps.supportedThinkLevels.includes(lvl.value),
          )
        : [],
    [activeModelCaps.supportsThinking, activeModelCaps.supportedThinkLevels],
  );

  return (
    <div className="settings-shell">
      {/* Left Category Nav */}
      <nav className="settings-nav" aria-label="Settings categories">
        <div className="rail-section-header" style={{ padding: "4px 6px 8px" }}>
          <span>Settings</span>
          <button
            type="button"
            className="icon-btn"
            title="Reload configuration from daemon"
            aria-label="Reload configuration from daemon"
            onClick={() => void onRefreshConfig()}
          >
            <RefreshCw size={12} />
          </button>
        </div>

        {SECTIONS.map((sec) => {
          const Icon = sec.icon;
          const active = activeSection === sec.id;
          return (
            <button
              key={sec.id}
              type="button"
              className={`rail-item ${active ? "active" : ""}`}
              aria-current={active ? "page" : undefined}
              onClick={() => setActiveSection(sec.id)}
            >
              <span className="rail-item-main">
                <Icon size={14} strokeWidth={1.7} />
                <span className="rail-item-label">{sec.label}</span>
              </span>
            </button>
          );
        })}
      </nav>

      {/* Right Scrollable Settings Workspace */}
      <div className="settings-main">
        {/* Sticky Save / Scope Bar */}
        <div className="settings-sticky-bar">
          <div style={{ display: "flex", alignItems: "center", gap: 10, flexWrap: "wrap" }}>
            <span className="form-label" style={{ margin: 0 }}>
              Scope
            </span>
            <div className="segmented-track" role="radiogroup" aria-label="Configuration save scope">
              <button
                type="button"
                role="radio"
                aria-checked={scope === "project"}
                className={`segmented-btn ${scope === "project" ? "active" : ""}`}
                onClick={() => setScope("project")}
              >
                Project (.fero)
              </button>
              <button
                type="button"
                role="radio"
                aria-checked={scope === "global"}
                className={`segmented-btn ${scope === "global" ? "active" : ""}`}
                onClick={() => setScope("global")}
              >
                Global (~/.fero)
              </button>
            </div>

            {isDirty && (
              <span className="settings-unsaved-pill">Unsaved changes</span>
            )}
          </div>

          <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
            <button
              type="button"
              className="btn"
              disabled={!isDirty || saving}
              onClick={handleReset}
            >
              <RotateCcw size={12} />
              Reset
            </button>
            <button
              type="button"
              className="btn btn-primary"
              disabled={!connected || !isDirty || saving}
              onClick={() => void handleSave()}
            >
              {saving ? <Loader2 size={12} className="spin" /> : <Save size={12} />}
              {saving ? "Saving..." : "Save Changes"}
            </button>
          </div>
        </div>

        <div className="settings-content">
          {statusMsg && (
            <div
              role="status"
              className={`notice-line ${statusMsg.kind === "err" ? "error" : ""}`}
              style={{
                borderLeftColor:
                  statusMsg.kind === "ok" ? "var(--emerald)" : "var(--crimson)",
                color:
                  statusMsg.kind === "ok" ? "var(--emerald-text)" : "var(--crimson-text)",
              }}
            >
              {statusMsg.text}
            </div>
          )}

          {/* 1. General & Workspace */}
          {activeSection === "general" && (
            <>
              <section className="card-surface settings-card">
                <h3 className="settings-card-title">General &amp; Workspace</h3>
                <p className="settings-card-desc">
                  Default workspace behavior and config file locations for this project.
                </p>

                <div className="settings-row">
                  <div>
                    <div className="settings-row-label">Default Permission Profile</div>
                    <div className="settings-row-help">
                      Applied automatically when starting a new session.
                    </div>
                  </div>
                  <div className="segmented-track" role="radiogroup" aria-label="Default permission profile">
                    {PROFILES.map((p) => (
                      <button
                        key={p}
                        type="button"
                        role="radio"
                        aria-checked={draft.general.default_profile === p}
                        className={`profile-btn ${
                          draft.general.default_profile === p ? `active-${p}` : ""
                        }`}
                        onClick={() =>
                          setDraft((prev) => ({
                            ...prev,
                            general: { ...prev.general, default_profile: p },
                          }))
                        }
                      >
                        {p.toUpperCase()}
                      </button>
                    ))}
                  </div>
                </div>

                <div className="settings-row">
                  <div>
                    <label htmlFor="cfg-auto-seed" className="settings-row-label">
                      Auto-seed workspace skills on project add
                    </label>
                    <div className="settings-row-help">
                      Copies baseline skill definitions into .fero/skills when adding a new folder.
                    </div>
                  </div>
                  <label className="switch-control" htmlFor="cfg-auto-seed">
                    <input
                      id="cfg-auto-seed"
                      type="checkbox"
                      role="switch"
                      checked={draft.general.auto_seed_skills_on_project_add}
                      onChange={(e) =>
                        setDraft((prev) => ({
                          ...prev,
                          general: {
                            ...prev.general,
                            auto_seed_skills_on_project_add: e.target.checked,
                          },
                        }))
                      }
                    />
                    <span className="switch-track" aria-hidden="true" />
                  </label>
                </div>

                <div className="settings-kv-grid mono">
                  <div>
                    <span className="diag-label">Workspace Root</span>
                    <div className="settings-path-val">{draft.general.workspace_root || "—"}</div>
                  </div>
                  <div>
                    <span className="diag-label">Project Config</span>
                    <div className="settings-path-val">{draft.general.project_config_path || "—"}</div>
                  </div>
                  <div>
                    <span className="diag-label">Global Config</span>
                    <div className="settings-path-val">{draft.general.global_config_path || "—"}</div>
                  </div>
                </div>
              </section>

              <section className="card-surface settings-card">
                <h3 className="settings-card-title">UI Preferences (Local)</h3>
                <p className="settings-card-desc">
                  Saved immediately in your local workbench browser profile.
                </p>

                <div className="settings-row">
                  <div>
                    <label htmlFor="pref-follow-edits" className="settings-row-label">
                      Follow AI Edits
                    </label>
                    <div className="settings-row-help">
                      Automatically switch the center editor to files while the agent writes them.
                    </div>
                  </div>
                  <label className="switch-control" htmlFor="pref-follow-edits">
                    <input
                      id="pref-follow-edits"
                      type="checkbox"
                      role="switch"
                      checked={uiPrefs.followAiEdits}
                      onChange={(e) => onSetUiPrefs({ followAiEdits: e.target.checked })}
                    />
                    <span className="switch-track" aria-hidden="true" />
                  </label>
                </div>

                <div className="settings-row">
                  <div>
                    <label htmlFor="pref-auto-scroll" className="settings-row-label">
                      Auto-scroll Chat
                    </label>
                    <div className="settings-row-help">
                      Keep the chat stream pinned to the latest token as responses arrive.
                    </div>
                  </div>
                  <label className="switch-control" htmlFor="pref-auto-scroll">
                    <input
                      id="pref-auto-scroll"
                      type="checkbox"
                      role="switch"
                      checked={uiPrefs.autoScrollChat}
                      onChange={(e) => onSetUiPrefs({ autoScrollChat: e.target.checked })}
                    />
                    <span className="switch-track" aria-hidden="true" />
                  </label>
                </div>

                <div className="settings-row">
                  <div>
                    <label htmlFor="pref-expand-reasoning" className="settings-row-label">
                      Show Reasoning Expanded by Default
                    </label>
                    <div className="settings-row-help">
                      Open thinking blocks automatically instead of collapsing them.
                    </div>
                  </div>
                  <label className="switch-control" htmlFor="pref-expand-reasoning">
                    <input
                      id="pref-expand-reasoning"
                      type="checkbox"
                      role="switch"
                      checked={uiPrefs.expandReasoningByDefault}
                      onChange={(e) =>
                        onSetUiPrefs({ expandReasoningByDefault: e.target.checked })
                      }
                    />
                    <span className="switch-track" aria-hidden="true" />
                  </label>
                </div>

                <div className="settings-row">
                  <div>
                    <div className="settings-row-label">Chat Density</div>
                    <div className="settings-row-help">
                      Adjust vertical spacing between messages and tool cards.
                    </div>
                  </div>
                  <div className="segmented-track" role="radiogroup" aria-label="Chat density">
                    {(["comfortable", "compact"] as const).map((density) => (
                      <button
                        key={density}
                        type="button"
                        role="radio"
                        aria-checked={uiPrefs.chatDensity === density}
                        className={`segmented-btn ${
                          uiPrefs.chatDensity === density ? "active" : ""
                        }`}
                        onClick={() => onSetUiPrefs({ chatDensity: density })}
                      >
                        {density === "comfortable" ? "Comfortable" : "Compact"}
                      </button>
                    ))}
                  </div>
                </div>
              </section>
            </>
          )}

          {/* 2. Providers & Models */}
          {activeSection === "providers" && (
            <section className="card-surface settings-card">
              <div
                style={{
                  display: "flex",
                  alignItems: "center",
                  justifyContent: "space-between",
                  gap: 12,
                  flexWrap: "wrap",
                }}
              >
                <div>
                  <h3 className="settings-card-title">Providers &amp; Models</h3>
                  <p className="settings-card-desc">
                    Active model:{" "}
                    <span className="mono" style={{ color: "var(--accent-cyan)" }}>
                      {draft.llm.active_provider || "none"}/{draft.llm.active_model || "none"}
                    </span>
                  </p>
                </div>
                <button
                  type="button"
                  className="btn btn-primary"
                  onClick={onOpenModelsModal}
                >
                  <Cpu size={13} />
                  Open Provider &amp; Model Manager
                </button>
              </div>

              {visibleThinkLevels.length > 0 && (
                <div className="settings-row">
                  <div>
                    <div className="settings-row-label">Default Think Level</div>
                    <div className="settings-row-help">
                      Reasoning depth requested for models that support extended thinking.
                    </div>
                  </div>
                  <div className="segmented-track" role="radiogroup" aria-label="Default think level">
                    {visibleThinkLevels.map((lvl) => (
                      <button
                        key={lvl.value}
                        type="button"
                        role="radio"
                        aria-checked={draft.llm.think_level === lvl.value}
                        className={`segmented-btn ${
                          draft.llm.think_level === lvl.value ? "active" : ""
                        }`}
                        onClick={() =>
                          setDraft((prev) => ({
                            ...prev,
                            llm: { ...prev.llm, think_level: lvl.value },
                          }))
                        }
                      >
                        {lvl.label}
                      </button>
                    ))}
                  </div>
                </div>
              )}

              <div className="form-grid-3">
                <div className="form-field">
                  <label htmlFor="cfg-max-ctx" className="form-label">
                    Max Context Tokens
                  </label>
                  <input
                    id="cfg-max-ctx"
                    type="number"
                    min={2048}
                    step={1024}
                    className="input-field mono"
                    value={draft.llm.max_context_tokens}
                    onChange={(e) => {
                      const val = Number.parseInt(e.target.value, 10);
                      if (Number.isFinite(val)) {
                        setDraft((prev) => ({
                          ...prev,
                          llm: { ...prev.llm, max_context_tokens: val },
                        }));
                      }
                    }}
                  />
                </div>

                <div className="form-field">
                  <label htmlFor="cfg-compact-pct" className="form-label">
                    Auto-Compaction Threshold (%)
                  </label>
                  <input
                    id="cfg-compact-pct"
                    type="number"
                    min={20}
                    max={98}
                    className="input-field mono"
                    value={compactionPercent}
                    onChange={(e) => {
                      const pct = Number.parseInt(e.target.value, 10);
                      if (Number.isFinite(pct)) {
                        const clamped = Math.max(20, Math.min(98, pct));
                        setDraft((prev) => ({
                          ...prev,
                          llm: {
                            ...prev.llm,
                            compaction_threshold_ratio: clamped / 100,
                          },
                        }));
                      }
                    }}
                  />
                </div>

                <div className="form-field">
                  <label htmlFor="cfg-req-timeout" className="form-label">
                    LLM Request Timeout (sec)
                  </label>
                  <input
                    id="cfg-req-timeout"
                    type="number"
                    min={10}
                    max={1200}
                    className="input-field mono"
                    value={draft.llm.request_timeout_sec}
                    onChange={(e) => {
                      const val = Number.parseInt(e.target.value, 10);
                      if (Number.isFinite(val)) {
                        setDraft((prev) => ({
                          ...prev,
                          llm: { ...prev.llm, request_timeout_sec: val },
                        }));
                      }
                    }}
                  />
                </div>
              </div>

              <div className="form-grid-2">
                <div className="form-field">
                  <label htmlFor="cfg-max-agent-turns" className="form-label">
                    Max Agent Turns (10–150)
                  </label>
                  <input
                    id="cfg-max-agent-turns"
                    type="number"
                    min={10}
                    max={150}
                    className="input-field mono"
                    value={draft.llm.max_agent_turns ?? 40}
                    onChange={(e) => {
                      const val = Number.parseInt(e.target.value, 10);
                      if (Number.isFinite(val)) {
                        const clamped = Math.max(10, Math.min(150, val));
                        setDraft((prev) => ({
                          ...prev,
                          llm: { ...prev.llm, max_agent_turns: clamped },
                        }));
                      }
                    }}
                  />
                </div>

                <div className="form-field">
                  <label htmlFor="cfg-max-auto-continues" className="form-label">
                    Max Auto-Continues (0–15)
                  </label>
                  <input
                    id="cfg-max-auto-continues"
                    type="number"
                    min={0}
                    max={15}
                    className="input-field mono"
                    value={draft.llm.max_auto_continues ?? 3}
                    onChange={(e) => {
                      const val = Number.parseInt(e.target.value, 10);
                      if (Number.isFinite(val)) {
                        const clamped = Math.max(0, Math.min(15, val));
                        setDraft((prev) => ({
                          ...prev,
                          llm: { ...prev.llm, max_auto_continues: clamped },
                        }));
                      }
                    }}
                  />
                </div>
              </div>

              <div className="settings-row">
                <div>
                  <label htmlFor="cfg-stream-enabled" className="settings-row-label">
                    Stream Responses
                  </label>
                  <div className="settings-row-help">
                    Deliver tokens incrementally over WebSocket instead of waiting for full completion.
                  </div>
                </div>
                <label className="switch-control" htmlFor="cfg-stream-enabled">
                  <input
                    id="cfg-stream-enabled"
                    type="checkbox"
                    role="switch"
                    checked={draft.llm.stream_enabled}
                    onChange={(e) =>
                      setDraft((prev) => ({
                        ...prev,
                        llm: { ...prev.llm, stream_enabled: e.target.checked },
                      }))
                    }
                  />
                  <span className="switch-track" aria-hidden="true" />
                </label>
              </div>
            </section>
          )}

          {activeSection === "voice" && (
            <VoiceSettingsSection
              voiceConfig={draft.voice}
              voiceStatus={voiceStatus}
              connected={connected}
              onChange={(nextVoice) =>
                setDraft((prev) => ({ ...prev, voice: nextVoice }))
              }
              onTestVoice={
                onTestVoice ??
                (async () => ({
                  ok: false,
                  detail: "Ses testi işleyicisi bağlı değil.",
                }))
              }
            />
          )}

          {activeSection === "interaction" && (
            <>
              <section className="card-surface settings-card">
                <h3 className="settings-card-title">Masaüstü Kontrolü</h3>
                <p className="settings-card-desc">
                  Şeffaf masaüstü katmanı, yüzen Skydive HUD ve çoklu ajan imleç/otopilot davranışları.
                </p>

                <div className="settings-row">
                  <div>
                    <label htmlFor="cfg-interaction-enabled" className="settings-row-label">
                      Masaüstü Kontrolünü Etkinleştir
                    </label>
                    <div className="settings-row-help">
                      Açıldığında şeffaf overlay katmanı ve üst-orta Skydive HUD penceresi otomatik başlatılır.
                    </div>
                  </div>
                  <label className="switch-control" htmlFor="cfg-interaction-enabled">
                    <input
                      id="cfg-interaction-enabled"
                      type="checkbox"
                      role="switch"
                      checked={draft.interaction.enabled}
                      onChange={(e) =>
                        setDraft((prev) => ({
                          ...prev,
                          interaction: {
                            ...prev.interaction,
                            enabled: e.target.checked,
                          },
                        }))
                      }
                    />
                    <span className="switch-track" aria-hidden="true" />
                  </label>
                </div>

                <div className="settings-row">
                  <div>
                    <div className="settings-row-label">Varsayılan Mod</div>
                    <div className="settings-row-help">
                      Rehber yalnızca ekranda işaret eder; Otopilot fare ve klavye eylemlerini yürütür.
                    </div>
                  </div>
                  <div className="segmented-track" role="radiogroup" aria-label="Varsayılan masaüstü kontrol modu">
                    {(
                      [
                        { id: "off", label: "Kapalı" },
                        { id: "guide", label: "Rehber" },
                        { id: "autopilot", label: "Otopilot" },
                      ] as { id: InteractionMode; label: string }[]
                    ).map((m) => (
                      <button
                        key={m.id}
                        type="button"
                        role="radio"
                        aria-checked={draft.interaction.default_mode === m.id}
                        className={`segmented-btn ${
                          draft.interaction.default_mode === m.id ? "active" : ""
                        }`}
                        onClick={() =>
                          setDraft((prev) => ({
                            ...prev,
                            interaction: {
                              ...prev.interaction,
                              default_mode: m.id,
                            },
                          }))
                        }
                      >
                        {m.label}
                      </button>
                    ))}
                  </div>
                </div>

                <div className="settings-row">
                  <div>
                    <label htmlFor="cfg-interaction-uia" className="settings-row-label">
                      UIA Erişilebilirlik Ağacını Görünüm Yerine Tercih Et
                    </label>
                    <div className="settings-row-help">
                      Mümkün olduğunda ekran görüntüsü yerine yerel Windows UI Automation koordinatlarını kullanır.
                    </div>
                  </div>
                  <label className="switch-control" htmlFor="cfg-interaction-uia">
                    <input
                      id="cfg-interaction-uia"
                      type="checkbox"
                      role="switch"
                      checked={draft.interaction.prefer_uia_over_vision}
                      onChange={(e) =>
                        setDraft((prev) => ({
                          ...prev,
                          interaction: {
                            ...prev.interaction,
                            prefer_uia_over_vision: e.target.checked,
                          },
                        }))
                      }
                    />
                    <span className="switch-track" aria-hidden="true" />
                  </label>
                </div>

                <div className="form-grid-3">
                  <div className="form-field">
                    <label htmlFor="cfg-cursor-speed" className="form-label">
                      İmleç Hızı (0.25–3.0x)
                    </label>
                    <input
                      id="cfg-cursor-speed"
                      type="number"
                      min={0.25}
                      max={3.0}
                      step={0.1}
                      className="input-field mono"
                      value={draft.interaction.cursor_speed}
                      onChange={(e) => {
                        const val = Number.parseFloat(e.target.value);
                        if (Number.isFinite(val)) {
                          const clamped = Math.max(0.25, Math.min(3.0, val));
                          setDraft((prev) => ({
                            ...prev,
                            interaction: {
                              ...prev.interaction,
                              cursor_speed: clamped,
                            },
                          }));
                        }
                      }}
                    />
                  </div>

                  <div className="form-field">
                    <label htmlFor="cfg-confirm-secs" className="form-label">
                      Yıkıcı Eylem Onay Süresi (sn)
                    </label>
                    <input
                      id="cfg-confirm-secs"
                      type="number"
                      min={1}
                      max={30}
                      className="input-field mono"
                      value={draft.interaction.confirm_destructive_secs}
                      onChange={(e) => {
                        const val = Number.parseInt(e.target.value, 10);
                        if (Number.isFinite(val)) {
                          const clamped = Math.max(1, Math.min(30, val));
                          setDraft((prev) => ({
                            ...prev,
                            interaction: {
                              ...prev.interaction,
                              confirm_destructive_secs: clamped,
                            },
                          }));
                        }
                      }}
                    />
                  </div>

                  <div className="form-field">
                    <label htmlFor="cfg-max-overlay-agents" className="form-label">
                      Maks. Eşzamanlı İmleç
                    </label>
                    <input
                      id="cfg-max-overlay-agents"
                      type="number"
                      min={1}
                      max={12}
                      className="input-field mono"
                      value={draft.interaction.max_concurrent_overlay_agents}
                      onChange={(e) => {
                        const val = Number.parseInt(e.target.value, 10);
                        if (Number.isFinite(val)) {
                          const clamped = Math.max(1, Math.min(12, val));
                          setDraft((prev) => ({
                            ...prev,
                            interaction: {
                              ...prev.interaction,
                              max_concurrent_overlay_agents: clamped,
                            },
                          }));
                        }
                      }}
                    />
                  </div>
                </div>
              </section>

              <section className="card-surface settings-card">
                <h3 className="settings-card-title">Ekran Yakalama &amp; Görsel Bellek</h3>
                <p className="settings-card-desc">
                  Otopilot sırasında LLM&apos;e gönderilen rolling vision kare boyutlarını ve kalitesini ayarlar.
                </p>

                <div className="form-grid-3">
                  <div className="form-field">
                    <label htmlFor="cfg-vision-frames" className="form-label">
                      Rolling Vision Kare Sayısı
                    </label>
                    <input
                      id="cfg-vision-frames"
                      type="number"
                      min={1}
                      max={10}
                      className="input-field mono"
                      value={draft.interaction.rolling_vision_max_frames}
                      onChange={(e) => {
                        const val = Number.parseInt(e.target.value, 10);
                        if (Number.isFinite(val)) {
                          const clamped = Math.max(1, Math.min(10, val));
                          setDraft((prev) => ({
                            ...prev,
                            interaction: {
                              ...prev.interaction,
                              rolling_vision_max_frames: clamped,
                            },
                          }));
                        }
                      }}
                    />
                  </div>

                  <div className="form-field">
                    <label htmlFor="cfg-vision-width" className="form-label">
                      Maks. Genişlik (px)
                    </label>
                    <input
                      id="cfg-vision-width"
                      type="number"
                      min={640}
                      max={3840}
                      step={64}
                      className="input-field mono"
                      value={draft.interaction.vision_max_width}
                      onChange={(e) => {
                        const val = Number.parseInt(e.target.value, 10);
                        if (Number.isFinite(val)) {
                          const clamped = Math.max(640, Math.min(3840, val));
                          setDraft((prev) => ({
                            ...prev,
                            interaction: {
                              ...prev.interaction,
                              vision_max_width: clamped,
                            },
                          }));
                        }
                      }}
                    />
                  </div>

                  <div className="form-field">
                    <label htmlFor="cfg-vision-quality" className="form-label">
                      JPEG Kalitesi (30–100)
                    </label>
                    <input
                      id="cfg-vision-quality"
                      type="number"
                      min={30}
                      max={100}
                      className="input-field mono"
                      value={draft.interaction.vision_jpeg_quality}
                      onChange={(e) => {
                        const val = Number.parseInt(e.target.value, 10);
                        if (Number.isFinite(val)) {
                          const clamped = Math.max(30, Math.min(100, val));
                          setDraft((prev) => ({
                            ...prev,
                            interaction: {
                              ...prev.interaction,
                              vision_jpeg_quality: clamped,
                            },
                          }));
                        }
                      }}
                    />
                  </div>
                </div>
              </section>
            </>
          )}

          {/* 3. Swarm & Multi-Agent (ALL 14 [swarm] knobs) */}
          {activeSection === "swarm" && (
            <section className="card-surface settings-card">
              <div
                style={{
                  display: "flex",
                  alignItems: "center",
                  justifyContent: "space-between",
                  gap: 10,
                  flexWrap: "wrap",
                }}
              >
                <div>
                  <h3 className="settings-card-title">Swarm &amp; Multi-Agent</h3>
                  <p className="settings-card-desc">
                    Configure parallel subagent budgets, timeouts, routing, and automatic failover.
                  </p>
                </div>
                <div style={{ display: "flex", gap: 6 }}>
                  <button
                    type="button"
                    className="btn"
                    onClick={() => onOpenSwarmTab("profiles")}
                  >
                    Agent Profiles
                  </button>
                  <button
                    type="button"
                    className="btn"
                    onClick={() => onOpenSwarmTab("routing")}
                  >
                    Circuit Breaker Pool
                  </button>
                </div>
              </div>

              <div className="settings-row">
                <div>
                  <label htmlFor="cfg-swarm-enabled" className="settings-row-label">
                    Swarm Enabled
                  </label>
                  <div className="settings-row-help">
                    Master switch allowing the orchestrator to spawn parallel specialist subagents.
                  </div>
                </div>
                <label className="switch-control" htmlFor="cfg-swarm-enabled">
                  <input
                    id="cfg-swarm-enabled"
                    type="checkbox"
                    role="switch"
                    checked={draft.swarm.enabled}
                    onChange={(e) => updateSwarmDraft({ enabled: e.target.checked })}
                  />
                  <span className="switch-track" aria-hidden="true" />
                </label>
              </div>

              <div className="settings-row">
                <div>
                  <label htmlFor="cfg-swarm-multi" className="settings-row-label">
                    Multi-Provider Routing (Opt-In)
                  </label>
                  <div className="settings-row-help">
                    Off by default. When enabled, subagents can be routed to different providers from the allowed list.
                  </div>
                </div>
                <label className="switch-control" htmlFor="cfg-swarm-multi">
                  <input
                    id="cfg-swarm-multi"
                    type="checkbox"
                    role="switch"
                    checked={draft.swarm.multi_provider_routing}
                    onChange={(e) =>
                      updateSwarmDraft({ multi_provider_routing: e.target.checked })
                    }
                  />
                  <span className="switch-track" aria-hidden="true" />
                </label>
              </div>

              <div className="form-field">
                <span className="form-label">
                  Allowed Providers (empty = all healthy configured providers)
                </span>
                <div style={{ display: "flex", flexWrap: "wrap", gap: 8 }}>
                  {availableProviders.length === 0 ? (
                    <span style={{ fontSize: 12, color: "var(--text-muted)" }}>
                      No providers discovered in model pool yet.
                    </span>
                  ) : (
                    availableProviders.map((prov) => {
                      const checked = draft.swarm.allowed_providers.includes(prov);
                      return (
                        <label
                          key={prov}
                          className={`swarm-chip mono ${checked ? "active" : ""}`}
                          style={{ cursor: "pointer" }}
                        >
                          <input
                            type="checkbox"
                            checked={checked}
                            onChange={() => toggleAllowedProvider(prov)}
                          />
                          {prov}
                        </label>
                      );
                    })
                  )}
                </div>
              </div>

              <div className="settings-row">
                <div>
                  <label htmlFor="cfg-swarm-failover" className="settings-row-label">
                    Auto-Failover
                  </label>
                  <div className="settings-row-help">
                    Automatically move a subagent to a healthy fallback model on rate-limit or server errors.
                  </div>
                </div>
                <label className="switch-control" htmlFor="cfg-swarm-failover">
                  <input
                    id="cfg-swarm-failover"
                    type="checkbox"
                    role="switch"
                    checked={draft.swarm.auto_failover}
                    onChange={(e) => updateSwarmDraft({ auto_failover: e.target.checked })}
                  />
                  <span className="switch-track" aria-hidden="true" />
                </label>
              </div>

              <div className="settings-row">
                <div>
                  <div className="settings-row-label">Max Cost Tier</div>
                  <div className="settings-row-help">
                    Upper cost bound for automatic multi-model selection.
                  </div>
                </div>
                <div className="segmented-track" role="radiogroup" aria-label="Swarm max cost tier">
                  {COST_TIERS.map((tier) => (
                    <button
                      key={tier.value}
                      type="button"
                      role="radio"
                      aria-checked={draft.swarm.max_cost_tier === tier.value}
                      className={`segmented-btn ${
                        draft.swarm.max_cost_tier === tier.value ? "active" : ""
                      }`}
                      onClick={() => updateSwarmDraft({ max_cost_tier: tier.value })}
                    >
                      {tier.label}
                    </button>
                  ))}
                </div>
              </div>

              <div className="form-grid-3">
                <div className="form-field">
                  <label htmlFor="cfg-swarm-parallel" className="form-label">
                    Max Parallel Agents
                  </label>
                  <input
                    id="cfg-swarm-parallel"
                    type="number"
                    min={1}
                    max={16}
                    className="input-field mono"
                    value={draft.swarm.max_parallel_agents}
                    onChange={(e) => {
                      const val = Number.parseInt(e.target.value, 10);
                      if (Number.isFinite(val)) updateSwarmDraft({ max_parallel_agents: val });
                    }}
                  />
                </div>

                <div className="form-field">
                  <label htmlFor="cfg-swarm-depth" className="form-label">
                    Max Depth
                  </label>
                  <input
                    id="cfg-swarm-depth"
                    type="number"
                    min={1}
                    max={4}
                    className="input-field mono"
                    value={draft.swarm.max_depth}
                    onChange={(e) => {
                      const val = Number.parseInt(e.target.value, 10);
                      if (Number.isFinite(val)) updateSwarmDraft({ max_depth: val });
                    }}
                  />
                </div>

                <div className="form-field">
                  <label htmlFor="cfg-swarm-budget" className="form-label">
                    Max Swarm Tokens
                  </label>
                  <input
                    id="cfg-swarm-budget"
                    type="number"
                    min={10_000}
                    step={10_000}
                    className="input-field mono"
                    value={draft.swarm.max_swarm_tokens}
                    onChange={(e) => {
                      const val = Number.parseInt(e.target.value, 10);
                      if (Number.isFinite(val)) updateSwarmDraft({ max_swarm_tokens: val });
                    }}
                  />
                </div>

                <div className="form-field">
                  <label htmlFor="cfg-swarm-turns" className="form-label">
                    Default Subagent Max Turns
                  </label>
                  <input
                    id="cfg-swarm-turns"
                    type="number"
                    min={1}
                    max={100}
                    className="input-field mono"
                    value={draft.swarm.default_subagent_max_turns}
                    onChange={(e) => {
                      const val = Number.parseInt(e.target.value, 10);
                      if (Number.isFinite(val))
                        updateSwarmDraft({ default_subagent_max_turns: val });
                    }}
                  />
                </div>

                <div className="form-field">
                  <label htmlFor="cfg-swarm-sub-tokens" className="form-label">
                    Default Subagent Max Tokens
                  </label>
                  <input
                    id="cfg-swarm-sub-tokens"
                    type="number"
                    min={4000}
                    step={4000}
                    className="input-field mono"
                    value={draft.swarm.default_subagent_max_tokens}
                    onChange={(e) => {
                      const val = Number.parseInt(e.target.value, 10);
                      if (Number.isFinite(val))
                        updateSwarmDraft({ default_subagent_max_tokens: val });
                    }}
                  />
                </div>

                <div className="form-field">
                  <label htmlFor="cfg-swarm-turn-timeout" className="form-label">
                    Subagent Turn Timeout (sec)
                  </label>
                  <input
                    id="cfg-swarm-turn-timeout"
                    type="number"
                    min={15}
                    max={1800}
                    className="input-field mono"
                    value={draft.swarm.subagent_turn_timeout_sec}
                    onChange={(e) => {
                      const val = Number.parseInt(e.target.value, 10);
                      if (Number.isFinite(val))
                        updateSwarmDraft({ subagent_turn_timeout_sec: val });
                    }}
                  />
                </div>

                <div className="form-field">
                  <label htmlFor="cfg-swarm-total-timeout" className="form-label">
                    Subagent Total Timeout (sec)
                  </label>
                  <input
                    id="cfg-swarm-total-timeout"
                    type="number"
                    min={60}
                    max={7200}
                    className="input-field mono"
                    value={draft.swarm.subagent_total_timeout_sec}
                    onChange={(e) => {
                      const val = Number.parseInt(e.target.value, 10);
                      if (Number.isFinite(val))
                        updateSwarmDraft({ subagent_total_timeout_sec: val });
                    }}
                  />
                </div>

                <div className="form-field">
                  <label htmlFor="cfg-swarm-loop-repeats" className="form-label">
                    Max Tool Loop Repeats
                  </label>
                  <input
                    id="cfg-swarm-loop-repeats"
                    type="number"
                    min={1}
                    max={10}
                    className="input-field mono"
                    value={draft.swarm.max_tool_loop_repeats}
                    onChange={(e) => {
                      const val = Number.parseInt(e.target.value, 10);
                      if (Number.isFinite(val))
                        updateSwarmDraft({ max_tool_loop_repeats: val });
                    }}
                  />
                </div>
              </div>

              <div className="settings-row">
                <div>
                  <label htmlFor="cfg-swarm-automerge" className="settings-row-label">
                    Auto-Merge Verified Worktrees
                  </label>
                  <div className="settings-row-help">
                    Automatically merge isolated subagent branches when verification checks pass.
                  </div>
                </div>
                <label className="switch-control" htmlFor="cfg-swarm-automerge">
                  <input
                    id="cfg-swarm-automerge"
                    type="checkbox"
                    role="switch"
                    checked={draft.swarm.auto_merge_verified}
                    onChange={(e) =>
                      updateSwarmDraft({ auto_merge_verified: e.target.checked })
                    }
                  />
                  <span className="switch-track" aria-hidden="true" />
                </label>
              </div>
            </section>
          )}

          {/* 4. Permissions & Safety */}
          {activeSection === "permissions" && (
            <>
              <section className="card-surface settings-card">
                <h3 className="settings-card-title">Permissions &amp; Shell Limits</h3>
                <div className="settings-row">
                  <div>
                    <div className="settings-row-label">Active Permission Profile</div>
                    <div className="settings-row-help">
                      SAFE requires approval for edits and commands. DEV auto-approves reads/edits. TURBO allows shell commands.
                    </div>
                  </div>
                  <div className="segmented-track" role="radiogroup" aria-label="Active permission profile">
                    {PROFILES.map((p) => (
                      <button
                        key={p}
                        type="button"
                        role="radio"
                        aria-checked={draft.permissions.active_profile === p}
                        className={`profile-btn ${
                          draft.permissions.active_profile === p ? `active-${p}` : ""
                        }`}
                        onClick={() =>
                          setDraft((prev) => ({
                            ...prev,
                            permissions: { ...prev.permissions, active_profile: p },
                          }))
                        }
                      >
                        {p.toUpperCase()}
                      </button>
                    ))}
                  </div>
                </div>

                <div className="form-grid-2">
                  <div className="form-field">
                    <label htmlFor="cfg-shell-default-ms" className="form-label">
                      run_shell Default Timeout (ms)
                    </label>
                    <input
                      id="cfg-shell-default-ms"
                      type="number"
                      min={1000}
                      step={1000}
                      className="input-field mono"
                      value={draft.permissions.shell_default_timeout_ms}
                      onChange={(e) => {
                        const val = Number.parseInt(e.target.value, 10);
                        if (Number.isFinite(val)) {
                          setDraft((prev) => ({
                            ...prev,
                            permissions: {
                              ...prev.permissions,
                              shell_default_timeout_ms: val,
                            },
                          }));
                        }
                      }}
                    />
                  </div>
                  <div className="form-field">
                    <label htmlFor="cfg-shell-max-ms" className="form-label">
                      run_shell Max Timeout (ms)
                    </label>
                    <input
                      id="cfg-shell-max-ms"
                      type="number"
                      min={5000}
                      step={5000}
                      className="input-field mono"
                      value={draft.permissions.shell_max_timeout_ms}
                      onChange={(e) => {
                        const val = Number.parseInt(e.target.value, 10);
                        if (Number.isFinite(val)) {
                          setDraft((prev) => ({
                            ...prev,
                            permissions: {
                              ...prev.permissions,
                              shell_max_timeout_ms: val,
                            },
                          }));
                        }
                      }}
                    />
                  </div>
                </div>
              </section>

              <section className="card-surface settings-card">
                <h3 className="settings-card-title">
                  Persisted AllowAlways Rules ({permissionRules.length})
                </h3>
                <p className="settings-card-desc">
                  Pre-approved action and target patterns stored in workspace permissions.
                </p>

                <div style={{ display: "flex", gap: 8, flexWrap: "wrap" }}>
                  <select
                    aria-label="Rule action"
                    className="input-field mono"
                    style={{ width: 170 }}
                    value={newRuleAction}
                    onChange={(e) => setNewRuleAction(e.target.value)}
                  >
                    {RULE_ACTIONS.map((act) => (
                      <option key={act} value={act}>
                        {act}
                      </option>
                    ))}
                  </select>
                  <input
                    type="text"
                    aria-label="Rule target pattern"
                    className="input-field mono"
                    style={{ flex: 1, minWidth: 200 }}
                    value={newRuleTarget}
                    onChange={(e) => setNewRuleTarget(e.target.value)}
                    onKeyDown={(e) => {
                      if (e.key === "Enter") {
                        e.preventDefault();
                        void handleAddRule();
                      }
                    }}
                    placeholder="Target pattern, e.g. cargo test or src/**"
                  />
                  <button
                    type="button"
                    className="btn btn-primary"
                    disabled={!connected || !newRuleTarget.trim() || busyAction === "add-rule"}
                    onClick={() => void handleAddRule()}
                  >
                    <Plus size={12} />
                    Add Rule
                  </button>
                </div>

                {permissionRules.length === 0 ? (
                  <div className="empty-state" style={{ margin: 0 }}>
                    <span>No persisted AllowAlways rules yet.</span>
                  </div>
                ) : (
                  <table className="data-table">
                    <thead>
                      <tr>
                        <th>Action</th>
                        <th>Target Pattern</th>
                        <th style={{ width: 90 }}>Remove</th>
                      </tr>
                    </thead>
                    <tbody>
                      {permissionRules.map((rule) => (
                        <tr key={`${rule.action}:${rule.target}`}>
                          <td className="mono">{rule.action}</td>
                          <td className="mono" style={{ color: "var(--text-secondary)" }}>
                            {rule.target}
                          </td>
                          <td>
                            <button
                              type="button"
                              className="btn btn-danger"
                              disabled={
                                busyAction === `del-${rule.action}-${rule.target}`
                              }
                              onClick={() => void handleDeleteRule(rule)}
                            >
                              <Trash2 size={12} />
                              Delete
                            </button>
                          </td>
                        </tr>
                      ))}
                    </tbody>
                  </table>
                )}
              </section>

              <section className="card-surface settings-card">
                <h3 className="settings-card-title">Security Guardrails</h3>
                <div className="form-grid-3">
                  <div className="swarm-subcard">
                    <div className="diag-label">Path Traversal Lock</div>
                    <div className="mono" style={{ color: "var(--emerald)", fontWeight: 600, marginTop: 4 }}>
                      Active
                    </div>
                  </div>
                  <div className="swarm-subcard">
                    <div className="diag-label">SecretVault Redaction</div>
                    <div className="mono" style={{ color: "var(--emerald)", fontWeight: 600, marginTop: 4 }}>
                      Active
                    </div>
                  </div>
                  <div className="swarm-subcard">
                    <div className="diag-label">uv Python Sandbox</div>
                    <div
                      className="mono"
                      style={{
                        color: uvAvailable ? "var(--emerald)" : "var(--amber)",
                        fontWeight: 600,
                        marginTop: 4,
                      }}
                    >
                      {uvAvailable
                        ? doctorReport?.uv_version
                          ? `Available (${doctorReport.uv_version})`
                          : "Available"
                        : "Not detected"}
                    </div>
                  </div>
                </div>
              </section>
            </>
          )}

          {/* 5. Capabilities, Skills & MCP */}
          {activeSection === "capabilities" && (
            <section className="card-surface settings-card">
              <div
                style={{
                  display: "flex",
                  alignItems: "center",
                  justifyContent: "space-between",
                  gap: 10,
                  flexWrap: "wrap",
                }}
              >
                <div>
                  <h3 className="settings-card-title">Capabilities, Skills &amp; MCP</h3>
                  <p className="settings-card-desc">
                    Indexed definitions discovered across .fero/ and .agent/ directories.
                  </p>
                </div>
                <button
                  type="button"
                  className="btn"
                  onClick={onOpenCapabilities}
                >
                  Open Capabilities Browser
                </button>
              </div>

              <div className="form-grid-3">
                <div className="swarm-subcard">
                  <div className="diag-label">Total Capabilities</div>
                  <div className="mono" style={{ fontSize: 18, fontWeight: 600, marginTop: 2 }}>
                    {capCounts.total}
                  </div>
                </div>
                <div className="swarm-subcard">
                  <div className="diag-label">Skills</div>
                  <div className="mono" style={{ fontSize: 18, fontWeight: 600, marginTop: 2 }}>
                    {capCounts.skills}
                  </div>
                </div>
                <div className="swarm-subcard">
                  <div className="diag-label">Python Tools</div>
                  <div className="mono" style={{ fontSize: 18, fontWeight: 600, marginTop: 2 }}>
                    {capCounts.python_tools}
                  </div>
                </div>
                <div className="swarm-subcard">
                  <div className="diag-label">MCP Tools</div>
                  <div className="mono" style={{ fontSize: 18, fontWeight: 600, marginTop: 2 }}>
                    {capCounts.mcp_tools}
                  </div>
                </div>
                <div className="swarm-subcard">
                  <div className="diag-label">Slash Commands</div>
                  <div className="mono" style={{ fontSize: 18, fontWeight: 600, marginTop: 2 }}>
                    {capCounts.slash_commands}
                  </div>
                </div>
                <div className="swarm-subcard">
                  <div className="diag-label">MCP Servers Connected</div>
                  <div className="mono" style={{ fontSize: 18, fontWeight: 600, marginTop: 2 }}>
                    {mcpServers.filter((s) => s.connected).length} / {mcpServers.length}
                  </div>
                </div>
                <div className="swarm-subcard">
                  <div className="diag-label">Brain Memory</div>
                  <div
                    className="mono"
                    style={{
                      fontSize: 16,
                      fontWeight: 600,
                      marginTop: 4,
                      color: effectiveBrain?.connected ? "var(--emerald)" : "var(--text-muted)",
                    }}
                  >
                    {effectiveBrain?.connected
                      ? `Active (${effectiveBrain.server_id || "mcp"})`
                      : "Offline"}
                  </div>
                </div>
              </div>

              <div style={{ display: "flex", gap: 8, flexWrap: "wrap" }}>
                <button
                  type="button"
                  className="btn btn-primary"
                  disabled={!connected || busyAction === "reindex"}
                  onClick={async () => {
                    setBusyAction("reindex");
                    try {
                      await onReindexCapabilities();
                      setStatusMsg({ kind: "ok", text: "Reindexed all workspace capabilities." });
                    } finally {
                      setBusyAction(null);
                    }
                  }}
                >
                  <RefreshCw
                    size={13}
                    className={busyAction === "reindex" ? "spin" : undefined}
                  />
                  Reindex All Capabilities
                </button>
                <button
                  type="button"
                  className="btn"
                  disabled={!connected || busyAction === "mcp"}
                  onClick={async () => {
                    setBusyAction("mcp");
                    try {
                      await onRefreshMcp();
                      setStatusMsg({ kind: "ok", text: "Refreshed MCP server connections." });
                    } finally {
                      setBusyAction(null);
                    }
                  }}
                >
                  <RefreshCw
                    size={13}
                    className={busyAction === "mcp" ? "spin" : undefined}
                  />
                  Refresh MCP Servers
                </button>
              </div>
            </section>
          )}

          {/* 6. Automations & Budgets */}
          {activeSection === "automations" && (
            <section className="card-surface settings-card">
              <div
                style={{
                  display: "flex",
                  alignItems: "center",
                  justifyContent: "space-between",
                  gap: 10,
                  flexWrap: "wrap",
                }}
              >
                <div>
                  <h3 className="settings-card-title">Automations &amp; Budgets</h3>
                  <p className="settings-card-desc">
                    Global trigger controls and default daily token limits for scheduled automations.
                  </p>
                </div>
                <button type="button" className="btn" onClick={onOpenAutomations}>
                  Open Automations View
                </button>
              </div>

              <div className="settings-row">
                <div>
                  <label htmlFor="cfg-auto-enabled" className="settings-row-label">
                    Automations Master Toggle
                  </label>
                  <div className="settings-row-help">
                    Pause or resume all scheduled and event-driven workspace automations.
                  </div>
                </div>
                <label className="switch-control" htmlFor="cfg-auto-enabled">
                  <input
                    id="cfg-auto-enabled"
                    type="checkbox"
                    role="switch"
                    checked={draft.automations.enabled}
                    onChange={(e) =>
                      setDraft((prev) => ({
                        ...prev,
                        automations: { ...prev.automations, enabled: e.target.checked },
                      }))
                    }
                  />
                  <span className="switch-track" aria-hidden="true" />
                </label>
              </div>

              <div className="form-grid-2">
                <div className="form-field">
                  <label htmlFor="cfg-auto-cooldown" className="form-label">
                    Default Cooldown (sec)
                  </label>
                  <input
                    id="cfg-auto-cooldown"
                    type="number"
                    min={0}
                    className="input-field mono"
                    value={draft.automations.default_cooldown_sec}
                    onChange={(e) => {
                      const val = Number.parseInt(e.target.value, 10);
                      if (Number.isFinite(val)) {
                        setDraft((prev) => ({
                          ...prev,
                          automations: {
                            ...prev.automations,
                            default_cooldown_sec: val,
                          },
                        }));
                      }
                    }}
                  />
                </div>

                <div className="form-field">
                  <label htmlFor="cfg-auto-budget" className="form-label">
                    Default Daily Token Budget
                  </label>
                  <input
                    id="cfg-auto-budget"
                    type="number"
                    min={1000}
                    step={10_000}
                    className="input-field mono"
                    value={draft.automations.default_daily_token_budget}
                    onChange={(e) => {
                      const val = Number.parseInt(e.target.value, 10);
                      if (Number.isFinite(val)) {
                        setDraft((prev) => ({
                          ...prev,
                          automations: {
                            ...prev.automations,
                            default_daily_token_budget: val,
                          },
                        }));
                      }
                    }}
                  />
                </div>
              </div>
            </section>
          )}

          {/* 7. Logs & Diagnostics (Doctor) */}
          {activeSection === "diagnostics" && (
            <>
              <section className="card-surface settings-card">
                <h3 className="settings-card-title">Telemetry &amp; Log Retention</h3>

                <div className="form-grid-3">
                  <div className="form-field">
                    <label htmlFor="cfg-log-level" className="form-label">
                      Log Level
                    </label>
                    <select
                      id="cfg-log-level"
                      className="input-field mono"
                      value={draft.telemetry.log_level}
                      onChange={(e) =>
                        setDraft((prev) => ({
                          ...prev,
                          telemetry: {
                            ...prev.telemetry,
                            log_level: e.target.value as LogLevel,
                          },
                        }))
                      }
                    >
                      {LOG_LEVELS.map((lvl) => (
                        <option key={lvl} value={lvl}>
                          {lvl}
                        </option>
                      ))}
                    </select>
                  </div>

                  <div className="form-field">
                    <label htmlFor="cfg-log-mb" className="form-label">
                      Max Log File Size (MB)
                    </label>
                    <input
                      id="cfg-log-mb"
                      type="number"
                      min={1}
                      max={500}
                      className="input-field mono"
                      value={draft.telemetry.max_log_file_mb}
                      onChange={(e) => {
                        const val = Number.parseInt(e.target.value, 10);
                        if (Number.isFinite(val)) {
                          setDraft((prev) => ({
                            ...prev,
                            telemetry: { ...prev.telemetry, max_log_file_mb: val },
                          }));
                        }
                      }}
                    />
                  </div>

                  <div className="form-field">
                    <label htmlFor="cfg-log-days" className="form-label">
                      Retain Days
                    </label>
                    <input
                      id="cfg-log-days"
                      type="number"
                      min={1}
                      max={365}
                      className="input-field mono"
                      value={draft.telemetry.retain_days}
                      onChange={(e) => {
                        const val = Number.parseInt(e.target.value, 10);
                        if (Number.isFinite(val)) {
                          setDraft((prev) => ({
                            ...prev,
                            telemetry: { ...prev.telemetry, retain_days: val },
                          }));
                        }
                      }}
                    />
                  </div>
                </div>

                <div className="form-field">
                  <span className="form-label">Log Directory</span>
                  <div className="settings-path-val mono">
                    {draft.telemetry.log_dir || doctorReport?.logs.log_dir || "—"}
                  </div>
                </div>

                <div style={{ display: "flex", gap: 8, flexWrap: "wrap" }}>
                  <button
                    type="button"
                    className="btn btn-primary"
                    disabled={!connected || busyAction === "doctor"}
                    onClick={() => void handleRunDoctor()}
                  >
                    {busyAction === "doctor" ? (
                      <Loader2 size={13} className="spin" />
                    ) : (
                      <Activity size={13} />
                    )}
                    {busyAction === "doctor" ? "Running Doctor..." : "Run Doctor Check"}
                  </button>

                  <button
                    type="button"
                    className="btn"
                    disabled={!(draft.telemetry.log_dir || doctorReport?.logs.log_dir)}
                    onClick={() =>
                      onOpenLogsFolder(
                        draft.telemetry.log_dir || doctorReport?.logs.log_dir || "",
                      )
                    }
                  >
                    <FolderOpen size={13} />
                    Open Logs Folder
                  </button>

                  <button
                    type="button"
                    className="btn"
                    onClick={() => void handleCopyBundle()}
                  >
                    {copiedBundle ? <Check size={13} /> : <Copy size={13} />}
                    {copiedBundle ? "Copied Bundle" : "Copy Diagnostic Bundle"}
                  </button>
                </div>
              </section>

              {doctorReport && (
                <section className="card-surface settings-card" aria-label="Doctor diagnostics report">
                  <h3 className="settings-card-title">System Doctor Matrix</h3>

                  <div className="form-grid-3">
                    <div className="swarm-subcard">
                      <div className="diag-label">Platform</div>
                      <div className="mono" style={{ fontSize: 12, marginTop: 3 }}>
                        {doctorReport.os}/{doctorReport.arch} · v{doctorReport.version}
                      </div>
                    </div>
                    <div className="swarm-subcard">
                      <div className="diag-label">uv Runtime</div>
                      <div
                        className="mono"
                        style={{
                          fontSize: 12,
                          marginTop: 3,
                          color: doctorReport.uv_available ? "var(--emerald)" : "var(--amber)",
                        }}
                      >
                        {doctorReport.uv_available
                          ? doctorReport.uv_version || "Available"
                          : "Missing"}
                      </div>
                    </div>
                    <div className="swarm-subcard">
                      <div className="diag-label">Git</div>
                      <div
                        className="mono"
                        style={{
                          fontSize: 12,
                          marginTop: 3,
                          color: doctorReport.git_available ? "var(--emerald)" : "var(--crimson-text)",
                        }}
                      >
                        {doctorReport.git_available
                          ? doctorReport.git_version || "Available"
                          : "Missing"}
                      </div>
                    </div>
                    <div className="swarm-subcard">
                      <div className="diag-label">Daemon</div>
                      <div className="mono" style={{ fontSize: 12, marginTop: 3 }}>
                        {doctorReport.daemon.status} · PID {doctorReport.daemon.pid} ·{" "}
                        {doctorReport.daemon.uptime_secs}s
                      </div>
                    </div>
                    <div className="swarm-subcard">
                      <div className="diag-label">Swarm Pool</div>
                      <div className="mono" style={{ fontSize: 12, marginTop: 3 }}>
                        {doctorReport.swarm.healthy_models}/{doctorReport.swarm.pool_size} healthy ·
                        max {doctorReport.swarm.max_parallel_agents}
                      </div>
                    </div>
                    <div className="swarm-subcard">
                      <div className="diag-label">Logs</div>
                      <div className="mono" style={{ fontSize: 12, marginTop: 3 }}>
                        {doctorReport.logs.file_count} files
                      </div>
                    </div>
                  </div>

                  {doctorReport.providers.length > 0 && (
                    <table className="data-table">
                      <thead>
                        <tr>
                          <th>Provider</th>
                          <th>Model</th>
                          <th>Status</th>
                          <th>Latency</th>
                          <th>Models</th>
                        </tr>
                      </thead>
                      <tbody>
                        {doctorReport.providers.map((p) => (
                          <tr key={p.provider}>
                            <td className="mono">
                              {p.provider}
                              {p.active && (
                                <span
                                  className="pill mono"
                                  style={{
                                    marginLeft: 6,
                                    fontSize: 10,
                                    color: "var(--accent-cyan)",
                                  }}
                                >
                                  active
                                </span>
                              )}
                            </td>
                            <td className="mono" style={{ color: "var(--text-secondary)" }}>
                              {p.model}
                            </td>
                            <td>
                              <span
                                className={`breaker-badge ${p.ok ? "healthy" : "open"}`}
                                title={p.error ?? undefined}
                              >
                                {p.ok ? "Reachable" : p.error || "Error"}
                              </span>
                            </td>
                            <td className="mono">{p.latency_ms}ms</td>
                            <td className="mono">{p.discovered_models}</td>
                          </tr>
                        ))}
                      </tbody>
                    </table>
                  )}
                </section>
              )}
            </>
          )}
        </div>
      </div>
    </div>
  );
}
