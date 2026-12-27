//! Overlay modals for Settings, Automations, Capabilities & MCP, Logs & Doctor, and Models.

import type { Dispatch, MutableRefObject, SetStateAction } from "react";
import { RefreshCw, X } from "lucide-react";
import type {
  AutomationStatusEntry,
  CapabilityDescriptor,
  ConfigUpdatePatch,
  ConfigUpdateResponse,
  DiscoveredModel,
  DoctorReport,
  LoadedSkill,
  LogsExportResponse,
  LogsTailResponse,
  ProviderModelTogglePayload,
  ProviderModelToggleResponse,
  ProviderTestResult,
  ProviderUpsertPayload,
  SwarmConfig,
  UiPreferences,
} from "../../lib/protocol";
import type { FeroRpcClient, InteractionConfig, VoiceConfig } from "../../lib/rpcClient";
import * as tauriBridge from "../../lib/tauriBridge";
import { openRightDrawer, type ActiveModalView, type FeroWorkbenchState } from "../../store/useFeroStore";
import type { SwarmSubTab } from "../SwarmWorktreeView";
import { AutomationsView } from "../AutomationsView";
import { CapabilitiesView } from "../CapabilitiesView";
import { LogsDiagnosticsView } from "../LogsDiagnosticsView";
import { ModelsSettingsModal } from "../ModelsSettingsModal";
import { SettingsView, type SettingsSection } from "../SettingsView";

export interface WorkbenchModalsProps {
  state: FeroWorkbenchState;
  setState: Dispatch<SetStateAction<FeroWorkbenchState>>;
  rpcRef: MutableRefObject<FeroRpcClient | null>;
  epochRef: MutableRefObject<number>;
  hydrateFromDaemon: (client: FeroRpcClient, epoch: number, projectRoot: string, preferredSession?: string | null) => Promise<void>;
  setRequestedSwarmTab: Dispatch<SetStateAction<{ tab: SwarmSubTab; seq: number } | null>>;
  modalTitle: string;
  settingsInitialSection: SettingsSection;
  modelsModalOpen: boolean;
  setModelsModalOpen: Dispatch<SetStateAction<boolean>>;
  onOpenModal: (view: ActiveModalView, section?: SettingsSection) => void;
  onRefreshFullConfig: () => Promise<void>;
  onUpdateFullConfig: (patch: ConfigUpdatePatch) => Promise<ConfigUpdateResponse | undefined>;
  onSelectModel: (provider: string, model?: string) => Promise<void>;
  onAddPermissionRule: (action: string, target: string) => Promise<void>;
  onDeletePermissionRule: (action: string, target: string) => Promise<void>;
  onRunDoctor: () => Promise<DoctorReport | null>;
  onSetUiPrefs: (patch: Partial<UiPreferences>) => void;
  onRefreshMcp: () => Promise<void>;
  onReindexCapabilities: () => Promise<void>;
  onCallMcpTool: (server: string, tool: string, args: Record<string, unknown>) => Promise<unknown>;
  onFetchLogs: (params: { limit?: number; level?: string; component?: string; search?: string }) => Promise<LogsTailResponse>;
  onExportLogs: () => Promise<LogsExportResponse>;
  onUpdateSwarmConfig: (patch: Partial<SwarmConfig>) => Promise<void>;
  onUpsertProvider: (payload: ProviderUpsertPayload) => Promise<void>;
  onDeleteProvider: (name: string) => Promise<void>;
  onTestProvider: (name: string) => Promise<ProviderTestResult>;
  onDiscoverModels: (provider: string) => Promise<DiscoveredModel[]>;
  onToggleProviderModel: (payload: ProviderModelTogglePayload) => Promise<ProviderModelToggleResponse>;
}

export function WorkbenchModals({
  state,
  setState,
  rpcRef,
  epochRef,
  hydrateFromDaemon,
  setRequestedSwarmTab,
  modalTitle,
  settingsInitialSection,
  modelsModalOpen,
  setModelsModalOpen,
  onOpenModal,
  onRefreshFullConfig,
  onUpdateFullConfig,
  onSelectModel,
  onAddPermissionRule,
  onDeletePermissionRule,
  onRunDoctor,
  onSetUiPrefs,
  onRefreshMcp,
  onReindexCapabilities,
  onCallMcpTool,
  onFetchLogs,
  onExportLogs,
  onUpdateSwarmConfig,
  onUpsertProvider,
  onDeleteProvider,
  onTestProvider,
  onDiscoverModels,
  onToggleProviderModel,
}: WorkbenchModalsProps) {
  return (
    <>
      {state.activeModalView && (
        <div
          className="modal-overlay"
          role="dialog"
          aria-modal="true"
          aria-label={modalTitle}
          onMouseDown={(e) => {
            if (e.target === e.currentTarget) {
              onOpenModal(null);
            }
          }}
        >
          <div className="modal-dialog">
            <div className="modal-dialog-header">
              <div style={{ display: "flex", alignItems: "center", gap: 10 }}>
                <span style={{ fontWeight: 600, fontSize: 14 }}>{modalTitle}</span>
                {state.activeModalView === "capabilities" && (
                  <span
                    className="pill mono"
                    style={{
                      fontSize: 10.5,
                      borderColor: state.brainMemory.connected
                        ? "var(--emerald-border)"
                        : "var(--border-hairline)",
                      color: state.brainMemory.connected
                        ? "var(--emerald)"
                        : "var(--text-muted)",
                    }}
                  >
                    Brain: {state.brainMemory.connected ? "Active" : "Offline"}
                  </span>
                )}
              </div>
              <div style={{ display: "flex", alignItems: "center", gap: 6 }}>
                {state.activeModalView === "settings" && (
                  <button
                    type="button"
                    className="icon-btn"
                    title="Reload configuration"
                    onClick={() => void onRefreshFullConfig()}
                  >
                    <RefreshCw size={13} />
                  </button>
                )}
                <button
                  type="button"
                  className="icon-btn"
                  aria-label="Close modal"
                  onClick={() => onOpenModal(null)}
                >
                  <X size={15} />
                </button>
              </div>
            </div>

            <div className="modal-dialog-body">
              {state.activeModalView === "settings" && (
                <SettingsView
                  fullConfig={state.fullConfig as (typeof state.fullConfig & { voice?: VoiceConfig; interaction?: InteractionConfig }) | null}
                  health={state.health}
                  modelOptions={state.modelOptions}
                  modelPool={state.modelPool}
                  permissionRules={state.permissionRules}
                  capabilities={state.capabilities}
                  mcpServers={state.mcpServers}
                  brainMemory={state.brainMemory}
                  doctorReport={state.doctorReport}
                  uiPrefs={state.uiPrefs}
                  voiceStatus={state.voice.status}
                  initialSection={settingsInitialSection}
                  connected={state.connectionState === "connected"}
                  onRefreshConfig={onRefreshFullConfig}
                  onUpdateConfig={onUpdateFullConfig}
                  onTestVoice={async (kind, text) => {
                    if (!rpcRef.current) {
                      return { ok: false, detail: "Daemon bağlı değil." };
                    }
                    return rpcRef.current.voiceTest({ kind, text });
                  }}
                  onAddPermissionRule={onAddPermissionRule}
                  onDeletePermissionRule={onDeletePermissionRule}
                  onRunDoctor={onRunDoctor}
                  onSetUiPrefs={onSetUiPrefs}
                  onOpenModelsModal={() => setModelsModalOpen(true)}
                  onOpenSwarmTab={(tab) => {
                    setRequestedSwarmTab((prev) => ({
                      tab,
                      seq: (prev?.seq ?? 0) + 1,
                    }));
                    setState((prev) => ({
                      ...openRightDrawer(prev, "swarm"),
                      activeModalView: null,
                    }));
                  }}
                  onOpenCapabilities={() => onOpenModal("capabilities")}
                  onOpenAutomations={() => onOpenModal("automations")}
                  onReindexCapabilities={onReindexCapabilities}
                  onRefreshMcp={onRefreshMcp}
                  onOpenLogsFolder={(dir) => void tauriBridge.openPathInOs(dir)}
                />
              )}

              {state.activeModalView === "automations" && (
                <AutomationsView
                  automations={state.automations}
                  onRefresh={() => {
                    if (rpcRef.current && state.activeProject) {
                      void hydrateFromDaemon(
                        rpcRef.current,
                        epochRef.current,
                        state.activeProject.root_path,
                        state.activeSessionId,
                      );
                    }
                  }}
                  onToggle={async (name, enabled) => {
                    if (!rpcRef.current) return;
                    await rpcRef.current.call(
                      enabled ? "automation.enable" : "automation.disable",
                      { name },
                    );
                    const res = await rpcRef.current.call<{
                      automations: AutomationStatusEntry[];
                    }>("automation.list");
                    setState((prev) => ({ ...prev, automations: res.automations ?? [] }));
                  }}
                  onTrigger={async (name) => {
                    if (!rpcRef.current) return;
                    await rpcRef.current.call(
                      "automation.trigger",
                      { name, bypass_cooldown: true },
                      30_000,
                    );
                    const res = await rpcRef.current.call<{
                      automations: AutomationStatusEntry[];
                    }>("automation.list");
                    setState((prev) => ({ ...prev, automations: res.automations ?? [] }));
                  }}
                />
              )}

              {state.activeModalView === "capabilities" && (
                <CapabilitiesView
                  capabilities={state.capabilities}
                  mcpServers={state.mcpServers}
                  brainMemory={state.brainMemory}
                  onCallMcpTool={onCallMcpTool}
                  onSearch={async (query) => {
                    if (!rpcRef.current) return;
                    const caps = query.trim()
                      ? await rpcRef.current.call<CapabilityDescriptor[]>("registry.search", {
                          query,
                          limit: 40,
                        })
                      : await rpcRef.current.call<CapabilityDescriptor[]>("registry.list", {});
                    setState((prev) => ({ ...prev, capabilities: caps }));
                  }}
                  onLoadSkill={async (name) => {
                    if (!rpcRef.current) return null;
                    return rpcRef.current.call<LoadedSkill | null>("registry.load_skill", {
                      name,
                    });
                  }}
                  onRefreshMcp={onRefreshMcp}
                  onReindex={onReindexCapabilities}
                  onLoadAstMap={async () => {
                    if (!rpcRef.current) return "";
                    const res = await rpcRef.current.call<{ value?: { outline?: string } }>(
                      "ast.map",
                      { max_symbols: 200 },
                    );
                    return res.value?.outline ?? "";
                  }}
                />
              )}

              {state.activeModalView === "logs" && (
                <LogsDiagnosticsView
                  health={state.health}
                  lastTelemetry={state.lastTelemetry}
                  onFetchLogs={onFetchLogs}
                  onExportLogs={onExportLogs}
                  onOpenLogsFolder={(dir) => void tauriBridge.openPathInOs(dir)}
                />
              )}
            </div>
          </div>
        </div>
      )}

      <ModelsSettingsModal
        open={modelsModalOpen}
        providers={state.modelOptions}
        presets={state.providerPresets}
        activeProvider={state.health?.active_provider || state.health?.provider || ""}
        activeModel={state.health?.active_model || state.health?.model || ""}
        swarmConfig={state.swarmConfig}
        onToggleMultiProviderRouting={(enabled) =>
          onUpdateSwarmConfig({ multi_provider_routing: enabled })
        }
        onClose={() => setModelsModalOpen(false)}
        onUpsertProvider={onUpsertProvider}
        onDeleteProvider={onDeleteProvider}
        onTestProvider={onTestProvider}
        onDiscoverModels={onDiscoverModels}
        onToggleProviderModel={onToggleProviderModel}
        onSelectModel={onSelectModel}
      />
    </>
  );
}
