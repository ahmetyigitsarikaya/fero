import { useEffect, useRef, useState } from "react";
import {
  Check,
  ChevronDown,
  Code2,
  Cpu,
  Eye,
  FolderOpen,
  FolderPlus,
  GitBranch,
  GitCompare,
  Globe,
  Minimize2,
  PanelRight,
  Plus,
  RefreshCw,
  Settings,
  Settings2,
  Trash2,
} from "lucide-react";
import type {
  DaemonHealth,
  DiscoveredModel,
  ModelOption,
  PermissionProfile,
  ProjectEntry,
  ProviderPreset,
  SwarmConfig,
} from "../lib/protocol";
import type { ConnectionState } from "../lib/rpcClient";
import type { CenterMode } from "../store/useFeroStore";

interface TopBarProps {
  projects: ProjectEntry[];
  activeProject: ProjectEntry | null;
  centerMode: CenterMode;
  health: DaemonHealth | null;
  modelOptions: ModelOption[];
  providerPresets: ProviderPreset[];
  profile: PermissionProfile;
  swarmConfig: SwarmConfig;
  runningSubagentsCount: number;
  settingsActive: boolean;
  connectionState: ConnectionState;
  tokensUsed: number;
  maxTokens: number;
  rightChatCollapsed: boolean;
  browserActive?: boolean;
  browserPausedByUser?: boolean;
  browserOpen?: boolean;
  onSelectProject: (project: ProjectEntry) => void;
  onAddProject: (seedSkills: boolean) => void;
  onRemoveProject: (id: string) => void;
  onOpenFolder: (path: string) => void;
  onChangeCenterMode: (mode: CenterMode) => void;
  onSelectModel: (provider: string, model?: string) => Promise<void>;
  onDiscoverModels: (provider?: string) => Promise<DiscoveredModel[]>;
  onOpenModelsModal: () => void;
  onOpenSwarm: () => void;
  onToggleBrowser?: () => void;
  onOpenSettings: () => void;
  onChangeProfile: (profile: PermissionProfile) => void;
  onCompact: () => void;
  onNewChat: () => void;
  onReconnect: () => void;
  onToggleRightChat: () => void;
}

const PROFILES: PermissionProfile[] = ["safe", "dev", "turbo"];

export function TopBar({
  projects,
  activeProject,
  centerMode,
  health,
  modelOptions,
  providerPresets,
  profile,
  swarmConfig,
  runningSubagentsCount,
  settingsActive,
  connectionState,
  tokensUsed,
  maxTokens,
  rightChatCollapsed,
  browserActive = false,
  browserPausedByUser = false,
  browserOpen = false,
  onSelectProject,
  onAddProject,
  onRemoveProject,
  onOpenFolder,
  onChangeCenterMode,
  onSelectModel,
  onDiscoverModels,
  onOpenModelsModal,
  onOpenSwarm,
  onToggleBrowser,
  onOpenSettings,
  onChangeProfile,
  onCompact,
  onNewChat,
  onReconnect,
  onToggleRightChat,
}: TopBarProps) {
  const [dropdownOpen, setDropdownOpen] = useState(false);
  const [seedSkills, setSeedSkills] = useState(true);
  const [modelOpen, setModelOpen] = useState(false);
  const [modelSearch, setModelSearch] = useState("");
  const [discoveredModels, setDiscoveredModels] = useState<DiscoveredModel[]>([]);
  const [refreshingModels, setRefreshingModels] = useState(false);
  const [switchingModel, setSwitchingModel] = useState(false);
  const [filter, setFilter] = useState("");
  const popRef = useRef<HTMLDivElement | null>(null);
  const modelPopRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    if (!dropdownOpen && !modelOpen) return;
    const onDocClick = (e: MouseEvent) => {
      if (popRef.current && !popRef.current.contains(e.target as Node)) {
        setDropdownOpen(false);
      }
      if (modelPopRef.current && !modelPopRef.current.contains(e.target as Node)) {
        setModelOpen(false);
      }
    };
    document.addEventListener("mousedown", onDocClick);
    return () => document.removeEventListener("mousedown", onDocClick);
  }, [dropdownOpen, modelOpen]);

  const applyModelChoice = async (providerId: string, modelOverride?: string) => {
    setSwitchingModel(true);
    try {
      await onSelectModel(providerId, modelOverride);
      setModelOpen(false);
      setModelSearch("");
    } finally {
      setSwitchingModel(false);
    }
  };

  const handleRefreshDiscovered = async () => {
    const activeProv = health?.active_provider || health?.provider;
    setRefreshingModels(true);
    try {
      const models = await onDiscoverModels(activeProv);
      setDiscoveredModels(models);
    } catch {
      setDiscoveredModels([]);
    } finally {
      setRefreshingModels(false);
    }
  };

  const isLocalOpt = (opt: ModelOption): boolean => {
    if (opt.kind === "mock" || opt.kind === "ollama") return true;
    if (opt.preset) {
      const pr = providerPresets.find((p) => p.id === opt.preset);
      if (pr) return pr.is_local;
    }
    const url = (opt.base_url ?? "").toLowerCase();
    return url.includes("127.0.0.1") || url.includes("localhost") || url.includes("0.0.0.0");
  };

  const normalizedModelSearch = modelSearch.trim().toLowerCase();
  const effectiveOptions: ModelOption[] =
    modelOptions.length > 0
      ? modelOptions
      : [
          {
            id: "mock",
            kind: "mock",
            model: "mock-echo-1",
            base_url: null,
            is_active: true,
          },
        ];

  const matchingOptions = effectiveOptions.filter(
    (opt) =>
      !normalizedModelSearch ||
      opt.id.toLowerCase().includes(normalizedModelSearch) ||
      opt.model.toLowerCase().includes(normalizedModelSearch) ||
      (opt.base_url ?? "").toLowerCase().includes(normalizedModelSearch),
  );
  const localModelOpts = matchingOptions.filter(isLocalOpt);
  const cloudModelOpts = matchingOptions.filter((o) => !isLocalOpt(o));
  const activeProvId = health?.active_provider || health?.provider || "local";
  const matchingDiscovered = discoveredModels.filter(
    (dm) =>
      !normalizedModelSearch ||
      dm.id.toLowerCase().includes(normalizedModelSearch) ||
      (dm.display_name ?? "").toLowerCase().includes(normalizedModelSearch),
  );

  const filteredProjects = projects.filter(
    (p) =>
      !filter.trim() ||
      p.name.toLowerCase().includes(filter.toLowerCase()) ||
      p.root_path.toLowerCase().includes(filter.toLowerCase()),
  );

  const ratio = Math.min(1, maxTokens > 0 ? tokensUsed / maxTokens : 0);
  const rawProv = health?.active_provider || health?.provider || "";
  const rawMod = health?.active_model || health?.model || "";
  const modelLabel = health
    ? rawMod.toLowerCase().startsWith(`${rawProv.toLowerCase()}/`)
      ? rawMod
      : `${rawProv}/${rawMod}`
    : "offline";

  return (
    <header className="ide-topbar">
      {/* Left: Brand + Project Switcher Dropdown */}
      <div className="topbar-left">
        <div className="brand-chip">
          <span className="brand-mark-dot" aria-hidden="true" />
          <span>FERO</span>
        </div>

        <div className="project-dropdown-wrap" ref={popRef}>
          <button
            type="button"
            className="project-pill-btn"
            aria-haspopup="menu"
            aria-expanded={dropdownOpen}
            onClick={() => setDropdownOpen((v) => !v)}
          >
            <span
              className={`status-dot ${connectionState === "connected" ? "online" : "offline"}`}
            />
            <span
              style={{
                overflow: "hidden",
                textOverflow: "ellipsis",
                whiteSpace: "nowrap",
              }}
            >
              {activeProject ? activeProject.name : "Select project"}
            </span>
            <ChevronDown size={13} strokeWidth={1.7} />
          </button>

          {dropdownOpen && (
            <div className="project-popover" role="menu">
              <input
                type="text"
                className="input-field"
                value={filter}
                onChange={(e) => setFilter(e.target.value)}
                placeholder="Filter projects..."
                aria-label="Filter projects"
              />

              <div style={{ maxHeight: 240, overflowY: "auto", display: "flex", flexDirection: "column", gap: 2 }}>
                {filteredProjects.length === 0 ? (
                  <div style={{ padding: "10px 8px", fontSize: 12, color: "var(--text-muted)" }}>
                    No matching projects.
                  </div>
                ) : (
                  filteredProjects.map((proj) => {
                    const isActive = activeProject?.id === proj.id;
                    return (
                      <div
                        key={proj.id}
                        style={{
                          display: "flex",
                          alignItems: "center",
                          gap: 4,
                          borderRadius: 6,
                          backgroundColor: isActive ? "var(--bg-active)" : "transparent",
                        }}
                      >
                        <button
                          type="button"
                          className="tree-row"
                          style={{ flex: 1, color: isActive ? "var(--accent-cyan)" : undefined }}
                          onClick={() => {
                            setDropdownOpen(false);
                            onSelectProject(proj);
                          }}
                        >
                          <span
                            className={`status-dot ${proj.daemon_running ? "online" : "offline"}`}
                          />
                          <div style={{ minWidth: 0, overflow: "hidden" }}>
                            <div style={{ fontWeight: 500, fontSize: 12.5 }}>{proj.name}</div>
                            <div
                              className="mono"
                              style={{
                                fontSize: 10.5,
                                color: "var(--text-muted)",
                                overflow: "hidden",
                                textOverflow: "ellipsis",
                              }}
                            >
                              {proj.root_path}
                            </div>
                          </div>
                        </button>
                        <button
                          type="button"
                          className="icon-btn"
                          title="Open in Explorer"
                          aria-label={`Open ${proj.name} in Explorer`}
                          onClick={() => onOpenFolder(proj.root_path)}
                        >
                          <FolderOpen size={12} strokeWidth={1.6} />
                        </button>
                        <button
                          type="button"
                          className="icon-btn"
                          title="Remove from registry"
                          aria-label={`Remove ${proj.name}`}
                          onClick={() => onRemoveProject(proj.id)}
                        >
                          <Trash2 size={12} strokeWidth={1.6} />
                        </button>
                      </div>
                    );
                  })
                )}
              </div>

              <div
                style={{
                  borderTop: "1px solid var(--border-hairline)",
                  paddingTop: 6,
                  display: "flex",
                  flexDirection: "column",
                  gap: 6,
                }}
              >
                <label
                  style={{
                    display: "inline-flex",
                    alignItems: "center",
                    gap: 6,
                    fontSize: 11.5,
                    color: "var(--text-secondary)",
                    cursor: "pointer",
                  }}
                >
                  <input
                    type="checkbox"
                    checked={seedSkills}
                    onChange={(e) => setSeedSkills(e.target.checked)}
                  />
                  Seed skills into project (.fero/skills)
                </label>
                <button
                  type="button"
                  className="btn btn-primary"
                  style={{ flex: 1 }}
                  onClick={() => {
                    setDropdownOpen(false);
                    onAddProject(seedSkills);
                  }}
                >
                  <FolderPlus size={13} strokeWidth={1.7} />
                  Add Folder...
                </button>
              </div>
            </div>
          )}
        </div>
      </div>

      {/* Center: Preview | Code | Diff Segmented Pill */}
      <div className="topbar-center">
        <div className="segmented-track" role="tablist" aria-label="Center workspace mode">
          <button
            type="button"
            role="tab"
            aria-selected={centerMode === "preview"}
            className={`segmented-btn ${centerMode === "preview" ? "active" : ""}`}
            onClick={() => onChangeCenterMode("preview")}
          >
            <Eye size={13} strokeWidth={1.7} />
            Preview
          </button>
          <button
            type="button"
            role="tab"
            aria-selected={centerMode === "code"}
            className={`segmented-btn ${centerMode === "code" ? "active" : ""}`}
            onClick={() => onChangeCenterMode("code")}
          >
            <Code2 size={13} strokeWidth={1.7} />
            Code
          </button>
          <button
            type="button"
            role="tab"
            aria-selected={centerMode === "diff"}
            className={`segmented-btn ${centerMode === "diff" ? "active" : ""}`}
            onClick={() => onChangeCenterMode("diff")}
          >
            <GitCompare size={13} strokeWidth={1.7} />
            Diff
          </button>
        </div>
      </div>

      {/* Right: Model Selector, Token Meter, Profile Pill, New Chat / Reconnect */}
      <div className="topbar-right">
        <div className="project-dropdown-wrap" ref={modelPopRef}>
          <button
            type="button"
            className="pill mono"
            aria-haspopup="menu"
            aria-expanded={modelOpen}
            disabled={connectionState !== "connected"}
            title="Switch active LLM provider or model (including Mock)"
            onClick={() => {
              setModelOpen((v) => !v);
            }}
            style={{
              gap: 6,
              maxWidth: 230,
              whiteSpace: "nowrap",
              overflow: "hidden",
              borderColor:
                (health?.active_provider || health?.provider) === "mock"
                  ? "rgba(245, 158, 11, 0.45)"
                  : undefined,
            }}
          >
            <Cpu size={12} strokeWidth={1.7} style={{ color: "var(--accent-cyan)", flexShrink: 0 }} />
            <span style={{ overflow: "hidden", textOverflow: "ellipsis" }}>
              {modelLabel}
            </span>
            <ChevronDown size={11} strokeWidth={1.7} style={{ flexShrink: 0 }} />
          </button>

          {modelOpen && (
            <div
              className="project-popover"
              role="menu"
              style={{ left: "auto", right: 0, width: 330 }}
            >
              <div style={{ display: "flex", alignItems: "center", gap: 6 }}>
                <input
                  type="text"
                  className="input-field"
                  value={modelSearch}
                  onChange={(e) => setModelSearch(e.target.value)}
                  placeholder="Search providers or models..."
                  aria-label="Search providers or models"
                />
                <button
                  type="button"
                  className="icon-btn"
                  title={`Refresh models for ${activeProvId}`}
                  aria-label="Refresh discovered models"
                  disabled={refreshingModels}
                  onClick={() => void handleRefreshDiscovered()}
                >
                  <RefreshCw
                    size={13}
                    strokeWidth={1.7}
                    className={refreshingModels ? "spin" : undefined}
                  />
                </button>
              </div>

              <div style={{ maxHeight: 260, overflowY: "auto", display: "flex", flexDirection: "column", gap: 2 }}>
                {localModelOpts.length > 0 && (
                  <>
                    <div className="rail-section-header" style={{ padding: "4px 4px 2px" }}>
                      <span>Local Providers</span>
                    </div>
                    {localModelOpts.map((opt) => (
                      <button
                        key={opt.id}
                        type="button"
                        className="tree-row"
                        disabled={switchingModel}
                        style={{
                          justifyContent: "space-between",
                          backgroundColor: opt.is_active ? "var(--bg-active)" : undefined,
                          color: opt.is_active ? "var(--accent-cyan)" : undefined,
                        }}
                        onClick={() => void applyModelChoice(opt.id)}
                      >
                        <div style={{ minWidth: 0, overflow: "hidden" }}>
                          <div className="mono" style={{ fontSize: 12, fontWeight: 600 }}>
                            {opt.id}/{opt.model}
                          </div>
                          <div
                            className="mono"
                            style={{
                              fontSize: 10.5,
                              color: "var(--text-muted)",
                              overflow: "hidden",
                              textOverflow: "ellipsis",
                            }}
                          >
                            {opt.kind === "mock"
                              ? "Deterministic local mock (0 tokens)"
                              : opt.base_url ?? "Local OpenAI-compatible"}
                          </div>
                        </div>
                        {opt.is_active && <Check size={13} strokeWidth={2} />}
                      </button>
                    ))}
                  </>
                )}

                {cloudModelOpts.length > 0 && (
                  <>
                    <div className="rail-section-header" style={{ padding: "6px 4px 2px" }}>
                      <span>Cloud Providers</span>
                    </div>
                    {cloudModelOpts.map((opt) => (
                      <button
                        key={opt.id}
                        type="button"
                        className="tree-row"
                        disabled={switchingModel}
                        style={{
                          justifyContent: "space-between",
                          backgroundColor: opt.is_active ? "var(--bg-active)" : undefined,
                          color: opt.is_active ? "var(--accent-cyan)" : undefined,
                        }}
                        onClick={() => void applyModelChoice(opt.id)}
                      >
                        <div style={{ minWidth: 0, overflow: "hidden" }}>
                          <div className="mono" style={{ fontSize: 12, fontWeight: 600 }}>
                            {opt.id}/{opt.model}
                          </div>
                          <div
                            className="mono"
                            style={{
                              fontSize: 10.5,
                              color: "var(--text-muted)",
                              overflow: "hidden",
                              textOverflow: "ellipsis",
                            }}
                          >
                            {opt.base_url ?? opt.kind}
                          </div>
                        </div>
                        {opt.is_active && <Check size={13} strokeWidth={2} />}
                      </button>
                    ))}
                  </>
                )}

                {matchingDiscovered.length > 0 && (
                  <>
                    <div className="rail-section-header" style={{ padding: "6px 4px 2px" }}>
                      <span>Discovered on {activeProvId}</span>
                    </div>
                    {matchingDiscovered.map((dm) => (
                      <button
                        key={dm.id}
                        type="button"
                        className="tree-row mono"
                        disabled={switchingModel}
                        style={{ justifyContent: "space-between", fontSize: 11.5 }}
                        onClick={() => void applyModelChoice(activeProvId, dm.id)}
                      >
                        <span style={{ overflow: "hidden", textOverflow: "ellipsis" }}>
                          {dm.display_name || dm.id}
                        </span>
                        {dm.id === (health?.active_model || health?.model) && (
                          <Check size={12} strokeWidth={2} style={{ color: "var(--accent-cyan)" }} />
                        )}
                      </button>
                    ))}
                  </>
                )}

                {localModelOpts.length === 0 &&
                  cloudModelOpts.length === 0 &&
                  matchingDiscovered.length === 0 && (
                    <div style={{ padding: "10px 8px", fontSize: 12, color: "var(--text-muted)" }}>
                      No matching providers or models.
                    </div>
                  )}
              </div>

              <div
                style={{
                  borderTop: "1px solid var(--border-hairline)",
                  paddingTop: 6,
                  display: "flex",
                }}
              >
                <button
                  type="button"
                  className="btn"
                  style={{ flex: 1 }}
                  onClick={() => {
                    setModelOpen(false);
                    onOpenModelsModal();
                  }}
                >
                  <Settings2 size={13} strokeWidth={1.7} />
                  + Manage Providers
                </button>
              </div>
            </div>
          )}
        </div>

        <button
          type="button"
          className="pill mono"
          title="Click to compact session context"
          onClick={onCompact}
          style={{ gap: 6 }}
        >
          <span className="token-bar" aria-hidden="true">
            <span
              className="token-bar-fill"
              style={{ transform: `scaleX(${ratio})`, display: "block" }}
            />
          </span>
          <span>
            {tokensUsed}/
            {maxTokens >= 1_000_000
              ? `${(maxTokens / 1_000_000).toFixed(maxTokens % 1_000_000 === 0 ? 0 : 1)}M`
              : `${Math.round(maxTokens / 1000)}K`}
          </span>
          <Minimize2 size={11} strokeWidth={1.6} />
        </button>

        <button
          type="button"
          className={`pill swarm-topbar-pill ${
            swarmConfig.enabled && swarmConfig.multi_provider_routing ? "multi" : ""
          }`}
          title="Open Swarm Mission Control"
          aria-label={
            !swarmConfig.enabled
              ? "Swarm disabled — open Swarm Mission Control"
              : swarmConfig.multi_provider_routing
                ? `Swarm Multi-Model (${runningSubagentsCount} running)`
                : `Swarm Single-Model (${runningSubagentsCount} running)`
          }
          onClick={onOpenSwarm}
        >
          <GitBranch size={12} strokeWidth={1.7} />
          <span>
            {!swarmConfig.enabled
              ? "Swarm: Off"
              : swarmConfig.multi_provider_routing
                ? "Swarm: Multi-Model"
                : "Swarm: Single"}
          </span>
          {runningSubagentsCount > 0 && (
            <span className="topbar-count-badge mono">{runningSubagentsCount}</span>
          )}
        </button>

        {onToggleBrowser && (
          <button
            type="button"
            className={`pill ${browserOpen ? "active" : ""}`}
            title={
              browserActive
                ? browserPausedByUser
                  ? "Tarayıcı Sandbox — Senin Kontrolünde"
                  : "Tarayıcı Sandbox — AI Kontrolünde"
                : "Tarayıcı Sandbox'ını aç"
            }
            aria-label={
              browserActive
                ? browserPausedByUser
                  ? "Tarayıcı Sandbox (Senin Kontrolünde)"
                  : "Tarayıcı Sandbox (AI Kontrolünde)"
                : "Tarayıcı Sandbox"
            }
            aria-pressed={browserOpen}
            onClick={onToggleBrowser}
            style={{
              gap: 6,
              borderColor: browserOpen
                ? "var(--border-accent)"
                : browserActive && browserPausedByUser
                  ? "rgba(245, 158, 11, 0.45)"
                  : browserActive
                    ? "rgba(59, 130, 246, 0.45)"
                    : undefined,
              backgroundColor: browserOpen ? "var(--bg-active)" : undefined,
            }}
          >
            <Globe size={12} strokeWidth={1.7} />
            <span>Browser</span>
            {browserActive && (
              <span
                aria-hidden="true"
                style={{
                  width: 7,
                  height: 7,
                  borderRadius: "50%",
                  backgroundColor: browserPausedByUser ? "var(--amber)" : "#3b82f6",
                  boxShadow: browserPausedByUser
                    ? "0 0 6px rgba(245, 158, 11, 0.65)"
                    : "0 0 6px rgba(59, 130, 246, 0.7)",
                  flexShrink: 0,
                }}
              />
            )}
          </button>
        )}

        <div className="segmented-track" role="radiogroup" aria-label="Permission profile">
          {PROFILES.map((p) => (
            <button
              key={p}
              type="button"
              role="radio"
              aria-checked={profile === p}
              className={`profile-btn ${profile === p ? `active-${p}` : ""}`}
              onClick={() => onChangeProfile(p)}
            >
              {p.toUpperCase()}
            </button>
          ))}
        </div>

        {connectionState === "connected" ? (
          <button type="button" className="btn btn-primary" onClick={onNewChat}>
            <Plus size={13} strokeWidth={2} />
            New Chat
          </button>
        ) : (
          <button
            type="button"
            className="btn"
            onClick={onReconnect}
            disabled={!activeProject}
          >
            <RefreshCw size={13} strokeWidth={1.7} />
            Reconnect
          </button>
        )}

        <button
          type="button"
          className={`icon-btn ${settingsActive ? "active" : ""}`}
          title="Settings"
          aria-label="Open Settings"
          aria-pressed={settingsActive}
          onClick={onOpenSettings}
        >
          <Settings size={15} strokeWidth={1.6} />
        </button>

        <button
          type="button"
          className="icon-btn"
          title={rightChatCollapsed ? "Show chat panel" : "Hide chat panel"}
          aria-label={rightChatCollapsed ? "Show chat panel" : "Hide chat panel"}
          onClick={onToggleRightChat}
        >
          <PanelRight size={15} strokeWidth={1.6} />
        </button>
      </div>
    </header>
  );
}
