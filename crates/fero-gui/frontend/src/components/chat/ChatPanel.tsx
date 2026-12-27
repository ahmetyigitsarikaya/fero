//! Modular ChatPanel orchestrating header, plan/checklist strip, message list, HITL dock, and composer.

import { useEffect, useMemo, useRef, useState } from "react";
import { ArrowDown } from "lucide-react";
import type { InputRequest, ModelOption, ProviderModelEntry } from "../../lib/protocol";
import { resolveActiveModelCapabilities } from "../../store/useFeroStore";
import { ChatComposer } from "./ChatComposer";
import { ChatHeaderBar } from "./ChatHeaderBar";
import {
  extractFilePathFromArgs,
  SLASH_HINTS,
  THINK_LEVELS,
  useElapsedMs,
  type ApprovalResponseOptions,
  type ChatPanelProps,
} from "./chatUtils";
import { HitlDock } from "./HitlDock";
import { MessageList } from "./MessageList";
import { PlanAndChecklistStrip } from "./PlanAndChecklistStrip";

export type { ApprovalResponseOptions };

export function ChatPanel({
  connected,
  projectName,
  sessionTitle,
  agentState,
  profile,
  thinkLevel,
  modelLabel,
  modelOptions = [],
  activeProvider,
  activeModel,
  swarmConfig,
  runningSubagentsCount,
  terminalTasks,
  taskChecklist,
  activePlan = null,
  verificationGate = null,
  loopBreakerNotice = null,
  completionNudge = null,
  loopExitReason = null,
  taskTimer = null,
  swarmWaves = [],
  stream,
  pendingInputs,
  snapshots,
  subagentLive,
  openFilePath,
  leftSidebarCollapsed,
  rightDrawerOpen,
  onExpandLeftSidebar,
  onToggleRightDrawer,
  onSendPrompt,
  onCancel,
  onCycleProfile,
  onChangeThinkLevel,
  contextTelemetry = null,
  contextProfile = "balanced",
  onChangeContextProfile,
  onHardResetContext,
  onSelectModel,
  onOpenModelsModal,
  onRespondApproval,
  onRespondAnswer,
  onOpenFileInCode,
  onOpenTerminalTask,
  onOpenReviewDrawer,
  onOpenCapabilities,
  onInspectSubagent,
  onOpenSwarm,
  voice,
  handsFreeActive = false,
  voiceDraftAppend = null,
  voiceDockOpen = false,
  voiceOrbFocused = false,
  voiceKeyboardExpanded = true,
  voiceMicMuted = false,
  voiceMicBands = { rms: 0, bass: 0, mid: 0, high: 0 },
  voiceTtsLevel = 0,
  voiceInterimTranscript = "",
  onOpenVoiceSettings,
  onVoicePttStart,
  onVoicePttStop,
  onVoiceHandsFreeToggle,
  onVoiceStopSpeaking,
  onVoiceOrbClick,
  onVoiceToggleMute,
  onVoiceInterrupt,
  onVoiceToggleKeyboard,
  onVoiceToggleFocus,
  onVoiceExitMode,
}: ChatPanelProps) {
  const [draft, setDraft] = useState("");
  const [expandedTools, setExpandedTools] = useState<Record<string, boolean>>({});
  const [expandedThinking, setExpandedThinking] = useState<Record<string, boolean>>({});
  const [diffDisplayMode, setDiffDisplayMode] = useState<Record<string, "unified" | "split">>({});
  const [clarificationText, setClarificationText] = useState<Record<string, string>>({});
  const [approvalReasons, setApprovalReasons] = useState<Record<string, string>>({});
  const [checklistOpen, setChecklistOpen] = useState(false);
  const [planOpen, setPlanOpen] = useState(false);
  const [gateOpen, setGateOpen] = useState(false);
  const [isAtBottom, setIsAtBottom] = useState(true);
  const [copiedMsgId, setCopiedMsgId] = useState<string | null>(null);
  const [modelPickerOpen, setModelPickerOpen] = useState(false);
  const [contextPopoverOpen, setContextPopoverOpen] = useState(false);
  const [, setNowMs] = useState(() => Date.now());
  const streamRef = useRef<HTMLDivElement | null>(null);
  const endRef = useRef<HTMLDivElement | null>(null);
  const modelPickerRef = useRef<HTMLDivElement | null>(null);
  const prevPendingCountRef = useRef(0);
  const lastVoiceDraftSeqRef = useRef(0);
  const pttPointerDownRef = useRef(false);

  useEffect(() => {
    if (
      voiceDraftAppend &&
      voiceDraftAppend.seq > lastVoiceDraftSeqRef.current &&
      voiceDraftAppend.text.trim()
    ) {
      lastVoiceDraftSeqRef.current = voiceDraftAppend.seq;
      const snippet = voiceDraftAppend.text.trim();
      setDraft((prev) => `${prev}${prev && !prev.endsWith(" ") ? " " : ""}${snippet}`);
    }
  }, [voiceDraftAppend]);

  const isRunning =
    agentState === "running" ||
    agentState === "planning" ||
    agentState === "waiting_for_user";

  const taskElapsedMs = useElapsedMs(
    taskTimer?.started_at_ms ?? null,
    taskTimer?.ended_at_ms ?? null,
  );
  const displayedTaskMs =
    taskTimer?.ended_at_ms != null && taskTimer.duration_ms != null
      ? taskTimer.duration_ms
      : taskElapsedMs;

  const activeCaps = useMemo(
    () => resolveActiveModelCapabilities(modelOptions, activeProvider, activeModel),
    [modelOptions, activeProvider, activeModel],
  );

  const visibleThinkLevels = useMemo(
    () =>
      activeCaps.supportsThinking
        ? THINK_LEVELS.filter((lvl) => activeCaps.supportedThinkLevels.includes(lvl.value))
        : [],
    [activeCaps.supportsThinking, activeCaps.supportedThinkLevels],
  );

  const groupedEnabledModels = useMemo(() => {
    const groups: { provider: ModelOption; models: ProviderModelEntry[] }[] = [];
    for (const opt of modelOptions) {
      const enabled =
        opt.models && opt.models.length > 0
          ? opt.models.filter((m) => m.enabled)
          : opt.model
            ? [
                {
                  id: opt.model,
                  enabled: true,
                  context_window: opt.context_window,
                  max_output_tokens: opt.max_output_tokens,
                  supports_tools: opt.supports_tools,
                  supports_thinking: opt.supports_thinking,
                  supported_think_levels: opt.supported_think_levels,
                },
              ]
            : [];
      if (enabled.length > 0) {
        groups.push({ provider: opt, models: enabled });
      }
    }
    return groups;
  }, [modelOptions]);

  useEffect(() => {
    if (!modelPickerOpen) return;
    const onDocClick = (e: MouseEvent) => {
      if (modelPickerRef.current && !modelPickerRef.current.contains(e.target as Node)) {
        setModelPickerOpen(false);
      }
    };
    document.addEventListener("mousedown", onDocClick);
    return () => document.removeEventListener("mousedown", onDocClick);
  }, [modelPickerOpen]);

  useEffect(() => {
    if (!isRunning) return;
    setNowMs(Date.now());
    const id = setInterval(() => setNowMs(Date.now()), 500);
    return () => clearInterval(id);
  }, [isRunning]);

  const handleCopyAssistant = (id: string, text: string) => {
    void navigator.clipboard?.writeText(text);
    setCopiedMsgId(id);
    setTimeout(() => {
      setCopiedMsgId((curr) => (curr === id ? null : curr));
    }, 1500);
  };

  const runningTerminalTasks = useMemo(
    () => terminalTasks.filter((t) => t.status === "running"),
    [terminalTasks],
  );

  // Compute real turn/session diff summary from completed file-mutating tool calls
  const diffSummary = useMemo(() => {
    const files = new Set<string>();
    let added = 0;
    let removed = 0;
    for (const entry of stream) {
      if (
        entry.kind === "tool" &&
        entry.status === "ok" &&
        (entry.tool === "write_file" ||
          entry.tool === "edit_file" ||
          entry.tool === "append_file")
      ) {
        const out =
          entry.output && typeof entry.output === "object"
            ? (entry.output as Record<string, unknown>)
            : {};
        const p =
          (typeof out.file_path === "string" && out.file_path) ||
          (typeof out.path === "string" && out.path) ||
          extractFilePathFromArgs(entry.args);
        if (p) files.add(p);
        if (typeof out.added_lines === "number") added += out.added_lines;
        if (typeof out.removed_lines === "number") removed += out.removed_lines;
      }
    }
    return { fileCount: files.size, added, removed };
  }, [stream]);

  const checklistCompleted = useMemo(
    () => taskChecklist.filter((i) => i.status === "completed").length,
    [taskChecklist],
  );

  const lastEntry = stream[stream.length - 1];
  const lastTextLen =
    lastEntry && lastEntry.kind === "assistant"
      ? lastEntry.text.length + (lastEntry.reasoning?.length ?? 0)
      : lastEntry && lastEntry.kind === "user"
        ? lastEntry.text.length
        : 0;

  const handleScroll = () => {
    const el = streamRef.current;
    if (!el) return;
    const distance = el.scrollHeight - el.scrollTop - el.clientHeight;
    setIsAtBottom(distance <= 48);
  };

  const scrollToBottom = (behavior: ScrollBehavior = "smooth") => {
    endRef.current?.scrollIntoView({ behavior, block: "end" });
    setIsAtBottom(true);
  };

  useEffect(() => {
    const newHitlArrived = pendingInputs.length > prevPendingCountRef.current;
    prevPendingCountRef.current = pendingInputs.length;

    if (newHitlArrived) {
      endRef.current?.scrollIntoView({ behavior: "smooth", block: "end" });
      setIsAtBottom(true);
      return;
    }
    if (isAtBottom) {
      const el = streamRef.current;
      if (el) {
        el.scrollTop = el.scrollHeight;
      }
    }
  }, [stream.length, lastTextLen, pendingInputs.length, isAtBottom]);

  const submitDraft = () => {
    const trimmed = draft.trim();
    if (!trimmed || !connected) return;
    onSendPrompt(trimmed);
    setDraft("");
    setIsAtBottom(true);
    if (voiceDockOpen && voiceKeyboardExpanded) {
      onVoiceToggleKeyboard?.();
    }
  };

  const slashMatches = draft.startsWith("/")
    ? SLASH_HINTS.filter((cmd) => cmd.startsWith(draft.toLowerCase()))
    : [];

  const liveSubagents = Object.values(subagentLive).sort((a, b) =>
    b.updated_at.localeCompare(a.updated_at),
  );
  const activeSubagentCount = liveSubagents.filter(
    (s) => s.status === "running" || s.status === "planning" || s.status === "spawning",
  ).length;

  const formatOriginBadge = (req: InputRequest): string | null => {
    if (!req.origin_agent_id) return null;
    const role = req.origin_role || req.origin_agent_id;
    const modelPart =
      req.origin_provider && req.origin_model
        ? `${req.origin_provider}/${req.origin_model}`
        : req.origin_model || req.origin_provider || "";
    return modelPart ? `${role} · ${modelPart}` : role;
  };

  const resolveTaskIdForShellEntry = (
    cmdStr: string,
    outObj: Record<string, unknown>,
  ): string | undefined => {
    if (typeof outObj.task_id === "string" && outObj.task_id) {
      return outObj.task_id;
    }
    const matched = terminalTasks.find((t) => t.command === cmdStr);
    return matched?.task_id;
  };

  const shortModelLabel = modelLabel.includes("/")
    ? modelLabel
    : modelLabel || "offline";

  return (
    <main className="conversation-stage" aria-label="Primary conversation stage">
      <ChatHeaderBar
        leftSidebarCollapsed={leftSidebarCollapsed}
        onExpandLeftSidebar={onExpandLeftSidebar}
        sessionTitle={sessionTitle}
        projectName={projectName}
        agentState={agentState}
        isRunning={isRunning}
        taskTimer={taskTimer}
        swarmConfig={swarmConfig}
        runningSubagentsCount={runningSubagentsCount ?? activeSubagentCount}
        swarmWaves={Object.values(swarmWaves)}
        runningTerminalTasks={runningTerminalTasks}
        activePlan={activePlan}
        planOpen={planOpen}
        setPlanOpen={setPlanOpen}
        verificationGate={verificationGate}
        gateOpen={gateOpen}
        setGateOpen={setGateOpen}
        taskChecklist={taskChecklist}
        checklistCompleted={checklistCompleted}
        checklistOpen={checklistOpen}
        setChecklistOpen={setChecklistOpen}
        loopBreakerNotice={loopBreakerNotice}
        completionNudge={completionNudge}
        loopExitReason={loopExitReason}
        displayedTaskMs={displayedTaskMs}
        diffSummary={diffSummary}
        snapshots={snapshots}
        rightDrawerOpen={rightDrawerOpen}
        onToggleRightDrawer={onToggleRightDrawer}
        onOpenSwarm={onOpenSwarm}
        onOpenTerminalTask={onOpenTerminalTask}
        onOpenReviewDrawer={onOpenReviewDrawer}
      />

      <PlanAndChecklistStrip
        rightDrawerOpen={rightDrawerOpen}
        activePlan={activePlan}
        planOpen={planOpen}
        verificationGate={verificationGate}
        gateOpen={gateOpen}
        taskChecklist={taskChecklist}
        checklistOpen={checklistOpen}
      />

      <MessageList
        streamRef={streamRef}
        endRef={endRef}
        onScroll={handleScroll}
        rightDrawerOpen={rightDrawerOpen}
        stream={stream}
        pendingInputs={pendingInputs}
        connected={connected}
        projectName={projectName}
        onSelectSuggestion={setDraft}
        expandedThinking={expandedThinking}
        setExpandedThinking={setExpandedThinking}
        expandedTools={expandedTools}
        setExpandedTools={setExpandedTools}
        diffDisplayMode={diffDisplayMode}
        setDiffDisplayMode={setDiffDisplayMode}
        copiedMsgId={copiedMsgId}
        onCopyAssistant={handleCopyAssistant}
        snapshots={snapshots}
        resolveTaskIdForShellEntry={resolveTaskIdForShellEntry}
        onOpenTerminalTask={onOpenTerminalTask}
        onOpenFileInCode={onOpenFileInCode}
        onOpenReviewDrawer={onOpenReviewDrawer}
        liveSubagents={liveSubagents}
        activeSubagentCount={activeSubagentCount}
        onInspectSubagent={onInspectSubagent}
        onOpenSwarm={onOpenSwarm}
      />

      <HitlDock
        pendingInputs={pendingInputs}
        rightDrawerOpen={rightDrawerOpen}
        approvalReasons={approvalReasons}
        setApprovalReasons={setApprovalReasons}
        clarificationText={clarificationText}
        setClarificationText={setClarificationText}
        formatOriginBadge={formatOriginBadge}
        onRespondApproval={onRespondApproval}
        onRespondAnswer={onRespondAnswer}
      />

      {/* Floating Jump to Latest Pill */}
      {!isAtBottom && (
        <button
          type="button"
          className="jump-latest-btn"
          onClick={() => scrollToBottom("smooth")}
        >
          <ArrowDown size={12} strokeWidth={2.2} />
          Jump to latest
        </button>
      )}



      <ChatComposer
        rightDrawerOpen={rightDrawerOpen}
        diffSummary={diffSummary}
        onOpenReviewDrawer={onOpenReviewDrawer}
        onOpenCapabilities={onOpenCapabilities}
        voice={voice}
        handsFreeActive={handsFreeActive}
        runningSubagentsCount={runningSubagentsCount ?? activeSubagentCount}
        runningTerminalTasksCount={runningTerminalTasks.length}
        voiceDockOpen={voiceDockOpen}
        voiceOrbFocused={voiceOrbFocused}
        voiceKeyboardExpanded={voiceKeyboardExpanded}
        voiceMicMuted={voiceMicMuted}
        voiceMicBands={voiceMicBands}
        voiceTtsLevel={voiceTtsLevel}
        voiceInterimTranscript={voiceInterimTranscript}
        onVoiceOrbClick={onVoiceOrbClick}
        onVoiceToggleMute={onVoiceToggleMute}
        onVoiceInterrupt={onVoiceInterrupt}
        onVoiceToggleKeyboard={onVoiceToggleKeyboard}
        onVoiceToggleFocus={onVoiceToggleFocus}
        onVoiceExitMode={onVoiceExitMode}
        onVoicePttStart={onVoicePttStart}
        onVoicePttStop={onVoicePttStop}
        onVoiceHandsFreeToggle={onVoiceHandsFreeToggle}
        onVoiceStopSpeaking={onVoiceStopSpeaking}
        onOpenVoiceSettings={onOpenVoiceSettings}
        pttPointerDownRef={pttPointerDownRef}
        draft={draft}
        setDraft={setDraft}
        connected={connected}
        submitDraft={submitDraft}
        openFilePath={openFilePath ?? null}
        modelPickerRef={modelPickerRef}
        modelPickerOpen={modelPickerOpen}
        setModelPickerOpen={setModelPickerOpen}
        groupedEnabledModels={groupedEnabledModels}
        shortModelLabel={shortModelLabel}
        visibleThinkLevels={visibleThinkLevels}
        thinkLevel={thinkLevel}
        activeProvider={activeProvider ?? ""}
        activeModel={activeModel ?? ""}
        onSelectModel={onSelectModel}
        onOpenModelsModal={onOpenModelsModal}
        onChangeThinkLevel={onChangeThinkLevel}
        profile={profile}
        onCycleProfile={onCycleProfile}
        slashMatches={slashMatches}
        contextTelemetry={contextTelemetry}
        contextProfile={contextProfile}
        contextPopoverOpen={contextPopoverOpen}
        setContextPopoverOpen={setContextPopoverOpen}
        onChangeContextProfile={onChangeContextProfile}
        onHardResetContext={onHardResetContext}
        isRunning={isRunning}
        onCancel={onCancel}
      />
    </main>
  );
}
