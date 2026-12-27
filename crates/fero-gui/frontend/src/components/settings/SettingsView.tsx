//! Modular SettingsView shell with left category nav, sticky save/scope bar, and section components.

import { useEffect, useMemo, useState } from "react";
import { Loader2, RefreshCw, RotateCcw, Save } from "lucide-react";
import type { ConfigUpdatePatch, PermissionRule, SwarmConfig } from "../../lib/protocol";
import type { InteractionConfig, VoiceConfig } from "../../lib/rpcClient";
import { resolveActiveModelCapabilities } from "../../store/useFeroStore";
import { cloneConfig, cloneInteractionConfig, cloneVoiceConfig, fallbackFullConfig, SECTIONS, THINK_LEVELS, type FullConfigWithVoice, type SettingsSection, type SettingsViewProps } from "./types";
import { AutomationsSection, DiagnosticsSection } from "./AutomationsLogsSection";
import { GeneralSection } from "./GeneralSection";
import { InteractionSettingsSection } from "./InteractionSettingsSection";
import { McpToolsSection } from "./McpToolsSection";
import { PermissionsSection } from "./PermissionsSection";
import { ProvidersSection } from "./ProvidersSection";
import { SwarmSettingsSection } from "./SwarmSettingsSection";
import { VoiceSettingsSection } from "../voice/VoiceSettingsSection";

export type { SettingsSection };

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


          {activeSection === "general" && (
            <GeneralSection
              draft={draft}
              setDraft={setDraft}
              uiPrefs={uiPrefs}
              onSetUiPrefs={onSetUiPrefs}
            />
          )}

          {activeSection === "providers" && (
            <ProvidersSection
              draft={draft}
              setDraft={setDraft}
              visibleThinkLevels={visibleThinkLevels}
              compactionPercent={compactionPercent}
              onOpenModelsModal={onOpenModelsModal}
            />
          )}

          {activeSection === "voice" && (
            <VoiceSettingsSection
              voiceConfig={cloneVoiceConfig(draft.voice)}
              voiceStatus={voiceStatus}
              connected={connected}
              onChange={(nextVoice) => {
                setDraft((prev) => ({ ...prev, voice: nextVoice }));
              }}
              onTestVoice={onTestVoice}
            />
          )}

          {activeSection === "interaction" && (
            <InteractionSettingsSection
              draft={draft}
              setDraft={setDraft}
            />
          )}

          {activeSection === "swarm" && (
            <SwarmSettingsSection
              draft={draft}
              availableProviders={availableProviders}
              updateSwarmDraft={updateSwarmDraft}
              toggleAllowedProvider={toggleAllowedProvider}
              onOpenSwarmTab={onOpenSwarmTab}
            />
          )}

          {activeSection === "permissions" && (
            <PermissionsSection
              draft={draft}
              setDraft={setDraft}
              connected={connected}
              busyAction={busyAction}
              uvAvailable={uvAvailable}
              doctorReport={doctorReport}
              permissionRules={permissionRules}
              newRuleAction={newRuleAction}
              setNewRuleAction={setNewRuleAction}
              newRuleTarget={newRuleTarget}
              setNewRuleTarget={setNewRuleTarget}
              onAddRule={handleAddRule}
              onDeleteRule={handleDeleteRule}
            />
          )}

          {activeSection === "capabilities" && (
            <McpToolsSection
              capCounts={capCounts}
              effectiveBrain={effectiveBrain}
              mcpServers={mcpServers}
              connected={connected}
              busyAction={busyAction}
              setBusyAction={setBusyAction}
              setStatusMsg={setStatusMsg}
              onReindexCapabilities={onReindexCapabilities}
              onRefreshMcp={onRefreshMcp}
              onOpenCapabilities={onOpenCapabilities}
            />
          )}

          {activeSection === "automations" && (
            <AutomationsSection
              draft={draft}
              setDraft={setDraft}
              onOpenAutomations={onOpenAutomations}
            />
          )}

          {activeSection === "diagnostics" && (
            <DiagnosticsSection
              draft={draft}
              setDraft={setDraft}
              connected={connected}
              busyAction={busyAction}
              doctorReport={doctorReport}
              copiedBundle={copiedBundle}
              onRunDoctor={handleRunDoctor}
              onCopyBundle={handleCopyBundle}
              onOpenLogsFolder={onOpenLogsFolder}
            />
          )}
        </div>
      </div>
    </div>
  );
}
