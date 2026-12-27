//! Thin Fero workbench shell composing hooks, workspace sidebar, chat stage, right drawers, and modals.

import { useMemo, useRef, useState } from "react";
import { ChatPanel } from "./components/ChatPanel";
import { SideDrawers } from "./components/layout/SideDrawers";
import { WorkbenchModals } from "./components/layout/WorkbenchModals";
import { WorkspaceShell } from "./components/layout/WorkspaceShell";
import type { OrbMicBands } from "./components/FeroOrb";
import type { SettingsSection } from "./components/SettingsView";
import type { SwarmSubTab } from "./components/SwarmWorktreeView";
import { useKeyboardShortcuts } from "./hooks/useKeyboardShortcuts";
import { useProviderActions } from "./hooks/useProviderActions";
import { useSwarmAndBrowserActions } from "./hooks/useSwarmAndBrowserActions";
import { useTauriEvents } from "./hooks/useTauriEvents";
import { useVoiceController } from "./hooks/useVoiceController";
import { useWorkbenchActions } from "./hooks/useWorkbenchActions";
import type { FeroRpcClient, InteractionConfig } from "./lib/rpcClient";
import type { BrowserSpeechRecognizer, BrowserSpeechSynthesizer, VoiceAudioQueuePlayer, VoiceMicController } from "./lib/voiceAudio";
import {
  createInitialState,
  openRightDrawer,
  toggleRightDrawer,
  type ActiveModalView,
  type FeroWorkbenchState,
} from "./store/useFeroStore";

export function App() {
  const [state, setState] = useState<FeroWorkbenchState>(createInitialState);
  const [previewRevision, setPreviewRevision] = useState(0);
  const [modelsModalOpen, setModelsModalOpen] = useState(false);
  const [projectMenuOpen, setProjectMenuOpen] = useState(false);
  const [seedSkills, setSeedSkills] = useState(true);
  const [sessionSearch, setSessionSearch] = useState("");
  const [codeExplorerOpen, setCodeExplorerOpen] = useState(true);
  const [requestedSwarmTab, setRequestedSwarmTab] = useState<{
    tab: SwarmSubTab;
    seq: number;
  } | null>(null);
  const [settingsInitialSection, setSettingsInitialSection] =
    useState<SettingsSection>("general");
  const [activeWsUrl, setActiveWsUrl] = useState<string | null>(null);
  const [handsFreeActive, setHandsFreeActive] = useState(false);
  const [voiceDockOpen, setVoiceDockOpen] = useState(false);
  const [voiceOrbFocused, setVoiceOrbFocused] = useState(false);
  const [voiceKeyboardExpanded, setVoiceKeyboardExpanded] = useState(false);
  const [voiceMicMuted, setVoiceMicMuted] = useState(false);
  const [voiceMicBands, setVoiceMicBands] = useState<OrbMicBands>({
    rms: 0,
    bass: 0,
    mid: 0,
    high: 0,
  });
  const [voiceTtsLevel, setVoiceTtsLevel] = useState(0);
  const [voiceInterimTranscript, setVoiceInterimTranscript] = useState("");
  const [voiceDraftAppend, setVoiceDraftAppend] = useState<{
    seq: number;
    text: string;
  } | null>(null);

  const rpcRef = useRef<FeroRpcClient | null>(null);
  const epochRef = useRef(0);
  const activeProjectRootRef = useRef<string | null>(null);
  const activeSessionIdRef = useRef<string | null>(null);
  const projectPopRef = useRef<HTMLDivElement | null>(null);
  const resizingRef = useRef(false);
  const voiceStateRef = useRef(state.voice);
  const voiceSynthRef = useRef<BrowserSpeechSynthesizer | null>(null);
  const voiceMicRef = useRef<VoiceMicController | null>(null);
  const voiceSpeechRecRef = useRef<BrowserSpeechRecognizer | null>(null);
  const voicePlayerRef = useRef<VoiceAudioQueuePlayer | null>(null);
  const pttHoldActiveRef = useRef(false);

  const interactionConfigEnabled = Boolean(
    (state.fullConfig as { interaction?: InteractionConfig } | null)
      ?.interaction?.enabled,
  );
  const interactionEnabled =
    state.interaction.enabled || interactionConfigEnabled;

  const { refreshFileTree, hydrateFromDaemon, selectProject } = useTauriEvents({
    rpcRef,
    epochRef,
    activeProjectRootRef,
    activeSessionIdRef,
    voiceStateRef,
    voiceSynthRef,
    voiceMicRef,
    voiceSpeechRecRef,
    voicePlayerRef,
    pttHoldActiveRef,
    setHandsFreeActive,
    setVoiceMicBands,
    activeSessionId: state.activeSessionId,
    activeProjectRoot: state.activeProject?.root_path ?? null,
    connectionState: state.connectionState,
    activeWsUrl,
    setActiveWsUrl,
    setState,
    setPreviewRevision,
    interactionEnabled,
  });

  const actions = useWorkbenchActions({
    rpcRef,
    epochRef,
    activeProjectRootRef,
    activeSessionIdRef,
    state,
    setState,
    setPreviewRevision,
    selectProject,
    hydrateFromDaemon,
    refreshFileTree,
  });

  const swarmBrowser = useSwarmAndBrowserActions({
    rpcRef,
    epochRef,
    refreshFileTree,
    state,
    setState,
  });

  const providerActions = useProviderActions({
    rpcRef,
    epochRef,
    state,
    setState,
    handleRefreshSwarm: swarmBrowser.handleRefreshSwarm,
  });

  const voiceCtrl = useVoiceController({
    rpcRef,
    activeSessionIdRef,
    voiceMicRef,
    voiceSpeechRecRef,
    voicePlayerRef,
    pttHoldActiveRef,
    voiceStateRef,
    voiceSynthRef,
    state,
    setState,
    handsFreeActive,
    setHandsFreeActive,
    setVoiceDockOpen,
    voiceMicMuted,
    setVoiceMicMuted,
    setVoiceOrbFocused,
    setVoiceKeyboardExpanded,
    setVoiceMicBands,
    setVoiceTtsLevel,
    setVoiceInterimTranscript,
    setVoiceDraftAppend,
    handleSendPrompt: actions.handleSendPrompt,
  });

  const firstPending = state.pendingInputs[0] ?? null;

  const { handleStartResize } = useKeyboardShortcuts({
    projectPopRef,
    resizingRef,
    firstPending,
    projectMenuOpen,
    activeModalView: state.activeModalView,
    setProjectMenuOpen,
    setState,
    handleToggleBrowserDrawer: actions.handleToggleBrowserDrawer,
    handleToggleHistoryDrawer: actions.handleToggleHistoryDrawer,
    handleRespondApproval: actions.handleRespondApproval,
  });

  const runningSubagentsCount = useMemo(() => {
    const activeIds = new Set<string>();
    const isRunning = (s: string) => {
      const low = s.toLowerCase();
      return low === "running" || low === "planning" || low === "spawning";
    };
    for (const r of state.subagentRuns) {
      if (isRunning(r.status)) activeIds.add(r.agent_id);
    }
    for (const live of Object.values(state.subagentLive)) {
      if (isRunning(live.status)) activeIds.add(live.agent_id);
      else activeIds.delete(live.agent_id);
    }
    return activeIds.size;
  }, [state.subagentRuns, state.subagentLive]);

  const modelLabel = state.health
    ? `${state.health.active_provider || state.health.provider}/${state.health.active_model || state.health.model}`
    : "offline";

  const firstUserPrompt = useMemo(() => {
    const entry = state.stream.find((e) => e.kind === "user");
    if (entry && entry.kind === "user") {
      const singleLine = entry.text.replace(/\s+/g, " ").trim();
      return singleLine.length > 48 ? `${singleLine.slice(0, 48)}...` : singleLine;
    }
    return null;
  }, [state.stream]);

  const sessionTitle =
    firstUserPrompt ??
    (state.activeSessionId ? `Session ${state.activeSessionId.slice(0, 8)}` : "New conversation");

  const filteredSessions = useMemo(() => {
    const q = sessionSearch.trim().toLowerCase();
    if (!q) return state.sessions;
    return state.sessions.filter(
      (s) =>
        s.id.toLowerCase().includes(q) ||
        s.status.toLowerCase().includes(q) ||
        s.profile.toLowerCase().includes(q),
    );
  }, [state.sessions, sessionSearch]);

  const activeSessions = filteredSessions.filter(
    (s) =>
      s.id === state.activeSessionId ||
      s.status.toLowerCase() === "active" ||
      s.status.toLowerCase() === "running",
  );
  const idleSessions = filteredSessions.filter(
    (s) => !activeSessions.some((a) => a.id === s.id),
  );

  const openModal = (view: ActiveModalView, settingsSection: SettingsSection = "general") => {
    if (view === "settings") {
      setSettingsInitialSection(settingsSection);
    }
    setState((prev) => ({ ...prev, activeModalView: view }));
  };

  const modalTitle =
    state.activeModalView === "settings"
      ? "Settings"
      : state.activeModalView === "automations"
        ? "Automations"
        : state.activeModalView === "capabilities"
          ? "Capabilities & MCP"
          : state.activeModalView === "logs"
            ? "Logs & Diagnostics"
            : "";

  const drawerStyle = state.rightDrawerMaximized
    ? { width: "calc(100vw - 244px)", flex: "1 1 auto" }
    : { width: `${state.rightDrawerWidth}px` };

  return (
    <div className="app-shell">
      {state.errorBanner && (
        <div role="alert" className="global-error-banner">
          <span>{state.errorBanner}</span>
          <button
            type="button"
            onClick={() => setState((prev) => ({ ...prev, errorBanner: null }))}
            style={{ color: "var(--crimson-text)", fontWeight: 600 }}
          >
            Dismiss
          </button>
        </div>
      )}

      <div className="app-workspace">
        <WorkspaceShell
          state={state}
          setState={setState}
          projectPopRef={projectPopRef}
          projectMenuOpen={projectMenuOpen}
          setProjectMenuOpen={setProjectMenuOpen}
          seedSkills={seedSkills}
          setSeedSkills={setSeedSkills}
          sessionSearch={sessionSearch}
          setSessionSearch={setSessionSearch}
          runningSubagentsCount={runningSubagentsCount}
          activeSessions={activeSessions}
          idleSessions={idleSessions}
          filteredSessions={filteredSessions}
          onAddProject={actions.handleAddProject}
          onRemoveProject={actions.handleRemoveProject}
          onNewSession={actions.handleNewSession}
          onSelectSession={actions.handleSelectSession}
          onOpenModal={openModal}
          onSelectProject={selectProject}
          onToggleBrowserDrawer={actions.handleToggleBrowserDrawer}
          onToggleHistoryDrawer={actions.handleToggleHistoryDrawer}
        />

        {!state.rightDrawerMaximized && (
          <ChatPanel
            connected={state.connectionState === "connected"}
            projectName={state.activeProject?.name ?? null}
            sessionTitle={sessionTitle}
            agentState={state.agentState}
            profile={state.profile}
            thinkLevel={state.thinkLevel}
            contextTelemetry={state.contextTelemetry}
            contextProfile={state.contextProfile}
            onChangeContextProfile={(nextProfile) => {
              setState((prev) => ({ ...prev, contextProfile: nextProfile }));
              void rpcRef.current
                ?.call("config.update", {
                  scope: "project",
                  context: { profile: nextProfile },
                })
                .catch(() => {});
            }}
            onHardResetContext={() => {
              void actions.handleCompact();
            }}
            modelLabel={modelLabel}
            modelOptions={state.modelOptions}
            activeProvider={state.health?.active_provider || state.health?.provider || ""}
            activeModel={state.health?.active_model || state.health?.model || ""}
            swarmConfig={state.swarmConfig}
            runningSubagentsCount={runningSubagentsCount}
            terminalTasks={state.terminalTasks}
            taskChecklist={state.taskChecklist}
            activePlan={state.activePlan}
            verificationGate={state.verificationGate}
            loopBreakerNotice={state.loopBreakerNotice}
            completionNudge={state.completionNudge}
            loopExitReason={state.loopExitReason}
            taskTimer={state.taskTimer}
            swarmWaves={state.swarmWaves}
            stream={state.stream}
            pendingInputs={state.pendingInputs}
            snapshots={state.snapshots}
            subagentLive={state.subagentLive}
            openFilePath={state.openFile?.path ?? null}
            leftSidebarCollapsed={state.leftPanelCollapsed}
            rightDrawerOpen={state.rightDrawerOpen}
            onExpandLeftSidebar={() =>
              setState((prev) => ({ ...prev, leftPanelCollapsed: false }))
            }
            onToggleRightDrawer={() =>
              setState((prev) => toggleRightDrawer(prev))
            }
            onSendPrompt={(prompt) => void actions.handleSendPrompt(prompt)}
            onCancel={() => void actions.handleCancel()}
            onCycleProfile={providerActions.handleCycleProfile}
            onChangeThinkLevel={(lvl) => void providerActions.handleChangeThinkLevel(lvl)}
            onSelectModel={providerActions.handleSelectModel}
            onOpenModelsModal={() => setModelsModalOpen(true)}
            onRespondApproval={(id, opts) => void actions.handleRespondApproval(id, opts)}
            onRespondAnswer={(id, ans) => void actions.handleRespondAnswer(id, ans)}
            onOpenFileInCode={(path) => void actions.handleOpenFileInDrawer(path)}
            onOpenTerminalTask={actions.handleOpenTerminalTask}
            onOpenReviewDrawer={() =>
              setState((prev) => openRightDrawer(prev, "review"))
            }
            onOpenCapabilities={() => openModal("capabilities")}
            onInspectSubagent={(agentId) => void swarmBrowser.handleInspectSubagent(agentId)}
            onOpenSwarm={() =>
              setState((prev) => openRightDrawer(prev, "swarm"))
            }
            voice={state.voice}
            handsFreeActive={handsFreeActive}
            voiceDraftAppend={voiceDraftAppend}
            voiceDockOpen={voiceDockOpen}
            voiceOrbFocused={voiceOrbFocused}
            voiceKeyboardExpanded={voiceKeyboardExpanded}
            voiceMicMuted={voiceMicMuted}
            voiceMicBands={voiceMicBands}
            voiceTtsLevel={voiceTtsLevel}
            voiceInterimTranscript={voiceInterimTranscript}
            onOpenVoiceSettings={() => openModal("settings", "voice")}
            onVoicePttStart={() => void voiceCtrl.handleVoicePttStart()}
            onVoicePttStop={() => void voiceCtrl.handleVoicePttStop()}
            onVoiceHandsFreeToggle={() => void voiceCtrl.handleVoiceHandsFreeToggle()}
            onVoiceStopSpeaking={() => voiceCtrl.handleVoiceStopSpeaking("user_stop")}
            onVoiceOrbClick={voiceCtrl.handleVoiceOrbClick}
            onVoiceToggleMute={voiceCtrl.handleVoiceToggleMute}
            onVoiceInterrupt={() => voiceCtrl.handleVoiceInterrupt("user_stop", true)}
            onVoiceToggleKeyboard={() => setVoiceKeyboardExpanded((v) => !v)}
            onVoiceToggleFocus={() => setVoiceOrbFocused((v) => !v)}
            onVoiceExitMode={voiceCtrl.handleVoiceExitMode}
          />
        )}

        <SideDrawers
          state={state}
          setState={setState}
          rpcRef={rpcRef}
          epochRef={epochRef}
          refreshFileTree={refreshFileTree}
          onSetUiPrefs={providerActions.handleSetUiPrefs}
          onResetModelBreaker={providerActions.handleResetModelBreaker}
          drawerStyle={drawerStyle}
          previewRevision={previewRevision}
          setPreviewRevision={setPreviewRevision}
          codeExplorerOpen={codeExplorerOpen}
          setCodeExplorerOpen={setCodeExplorerOpen}
          requestedSwarmTab={requestedSwarmTab}
          onStartResize={handleStartResize}
          onOpenFileInDrawer={actions.handleOpenFileInDrawer}
          onSaveOpenFile={actions.handleSaveOpenFile}
          onRefreshTerminalTasks={actions.handleRefreshTerminalTasks}
          onSelectTerminalTask={actions.handleSelectTerminalTask}
          onStopTerminalTask={actions.handleStopTerminalTask}
          onBrowserOpen={swarmBrowser.handleBrowserOpen}
          onBrowserNavigate={swarmBrowser.handleBrowserNavigate}
          onBrowserPause={swarmBrowser.handleBrowserPause}
          onBrowserMouseInput={swarmBrowser.handleBrowserMouseInput}
          onBrowserKeyInput={swarmBrowser.handleBrowserKeyInput}
          onBrowserClose={swarmBrowser.handleBrowserClose}
          onClearBrowserConsole={swarmBrowser.handleClearBrowserConsole}
          onClearBrowserNetwork={swarmBrowser.handleClearBrowserNetwork}
          onBrowserViewport={swarmBrowser.handleBrowserViewport}
          onBrowserPickElement={swarmBrowser.handleBrowserPickElement}
          onInsertIntoChat={swarmBrowser.handleInsertIntoChat}
          onListCheckpoints={actions.handleListCheckpoints}
          onLoadCheckpointDiff={actions.handleLoadCheckpointDiff}
          onRestoreCheckpoint={actions.handleRestoreCheckpoint}
          onRefreshSwarm={swarmBrowser.handleRefreshSwarm}
          onUpdateSwarmConfig={swarmBrowser.handleUpdateSwarmConfig}
          onUpsertAgentProfile={swarmBrowser.handleUpsertAgentProfile}
          onDeleteAgentProfile={swarmBrowser.handleDeleteAgentProfile}
          onInspectSubagent={swarmBrowser.handleInspectSubagent}
          onSteerSubagent={swarmBrowser.handleSteerSubagent}
          onReassignSubagent={swarmBrowser.handleReassignSubagent}
          onResumeSubagent={swarmBrowser.handleResumeSubagent}
          onCancelSubagent={swarmBrowser.handleCancelSubagent}
          onMergeSubagent={swarmBrowser.handleMergeSubagent}
        />
      </div>

      <WorkbenchModals
        state={state}
        setState={setState}
        rpcRef={rpcRef}
        epochRef={epochRef}
        hydrateFromDaemon={hydrateFromDaemon}
        setRequestedSwarmTab={setRequestedSwarmTab}
        modalTitle={modalTitle}
        settingsInitialSection={settingsInitialSection}
        modelsModalOpen={modelsModalOpen}
        setModelsModalOpen={setModelsModalOpen}
        onOpenModal={openModal}
        onRefreshFullConfig={providerActions.handleRefreshFullConfig}
        onUpdateFullConfig={providerActions.handleUpdateFullConfig}
        onSelectModel={providerActions.handleSelectModel}
        onAddPermissionRule={providerActions.handleAddPermissionRule}
        onDeletePermissionRule={providerActions.handleDeletePermissionRule}
        onRunDoctor={providerActions.handleRunDoctor}
        onSetUiPrefs={providerActions.handleSetUiPrefs}
        onRefreshMcp={actions.handleRefreshMcp}
        onReindexCapabilities={actions.handleReindexCapabilities}
        onCallMcpTool={actions.handleCallMcpTool}
        onFetchLogs={actions.handleFetchLogs}
        onExportLogs={actions.handleExportLogs}
        onUpdateSwarmConfig={swarmBrowser.handleUpdateSwarmConfig}
        onUpsertProvider={providerActions.handleUpsertProvider}
        onDeleteProvider={providerActions.handleDeleteProvider}
        onTestProvider={providerActions.handleTestProvider}
        onDiscoverModels={providerActions.handleDiscoverModels}
        onToggleProviderModel={providerActions.handleToggleProviderModel}
      />
    </div>
  );
}
