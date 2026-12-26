import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import {
  Brain,
  ChevronDown,
  Code2,
  Eye,
  FileCode2,
  FolderOpen,
  FolderPlus,
  GitBranch,
  GitCompare,
  Globe,
  History,
  Maximize2,
  Minimize2,
  PanelLeftClose,
  Plus,
  Puzzle,
  RefreshCw,
  Search,
  Settings,
  Stethoscope,
  Terminal,
  Trash2,
  X,
  Zap,
} from "lucide-react";
import { AutomationsView } from "./components/AutomationsView";
import { BrowserSandboxPanel } from "./components/BrowserSandboxPanel";
import { CapabilitiesView } from "./components/CapabilitiesView";
import { CenterCanvas } from "./components/CenterCanvas";
import { ChatPanel, type ApprovalResponseOptions } from "./components/ChatPanel";
import { FileExplorer } from "./components/FileExplorer";
import { LogsDiagnosticsView } from "./components/LogsDiagnosticsView";
import { ModelsSettingsModal } from "./components/ModelsSettingsModal";
import { SettingsView, type SettingsSection } from "./components/SettingsView";
import { SwarmWorktreeView, type SwarmSubTab } from "./components/SwarmWorktreeView";
import { TerminalTasksPanel } from "./components/TerminalTasksPanel";
import { TimeMachinePanel } from "./components/TimeMachinePanel";
import type {
  AgentProfile,
  AstSymbolEntry,
  AutomationStatusEntry,
  CapabilityDescriptor,
  ConfigUpdatePatch,
  DaemonEvent,
  DaemonHealth,
  DiscoveredModel,
  DoctorReport,
  EventEnvelope,
  InputRequest,
  LoadedSkill,
  LogsExportResponse,
  LogsTailResponse,
  McpStatusResponse,
  ModelListResponse,
  ModelSelectResponse,
  PermissionProfile,
  ProjectEntry,
  ProviderDeleteResponse,
  ProviderListResponse,
  ProviderModelTogglePayload,
  ProviderModelToggleResponse,
  ProviderModelsResponse,
  ProviderTestResult,
  ProviderUpsertPayload,
  ProviderUpsertResponse,
  SessionSummary,
  SnapshotDiffResponse,
  SnapshotItem,
  SwarmConfig,
  SwarmTaskStatus,
  ThinkLevel,
  ThinkingSetResponse,
  UiPreferences,
  WorktreeInfo,
} from "./lib/protocol";
import {
  FeroRpcClient,
  type BrowserKeyInputParams,
  type BrowserMouseInputParams,
  type BrowserPickElementResult,
  type BrowserViewportParams,
  type CheckpointDiffEntry,
  type CheckpointRestoreResult,
  type InteractionConfig,
  type InteractionEvent,
  type TurnCheckpointSummary,
  type VoiceConfig,
  type VoiceEvent,
} from "./lib/rpcClient";
import {
  BrowserSpeechRecognizer,
  BrowserSpeechSynthesizer,
  isStopOnlyCommand,
  VoiceAudioQueuePlayer,
  VoiceMicController,
} from "./lib/voiceAudio";
import type { OrbMicBands } from "./components/FeroOrb";
import * as tauriBridge from "./lib/tauriBridge";
import {
  addPermissionRule,
  applyBrowserStatus,
  applyDaemonEventForEpoch,
  applyFullConfig,
  applyHistoryEnvelope,
  applyInteractionStatus,
  applyModelListResponse,
  applyModelPool,
  applyModelSelectResponse,
  applyPermissionRules,
  applyProviderModelsToggle,
  applyTerminalOutput,
  applyTerminalTasks,
  applyVoiceStatus,
  beginProjectSwitch,
  cancelSubagent,
  clearBrowserConsoleEvents,
  clearBrowserNetworkEvents,
  closeRightDrawer,
  createDefaultBrainMemoryStatus,
  createInitialState,
  deleteAgentProfile,
  deletePermissionRule,
  inspectSubagent,
  mergeProjectList,
  mergeSubagent,
  openRightDrawer,
  reassignSubagent,
  refreshFullConfig,
  refreshSwarmState,
  refreshTerminalTasks,
  resetModelBreaker,
  resumeSubagent,
  runDoctorCheck,
  selectTerminalTask,
  setUiPrefs,
  setVoiceError,
  setVoicePhase,
  setVoiceVadLevel,
  steerSubagent,
  stopTerminalTask,
  toggleProviderModel,
  toggleRightDrawer,
  updateFullConfig,
  updateSwarmConfig,
  upsertAgentProfile,
  type ActiveModalView,
  type FeroWorkbenchState,
  type RightDrawerTab,
} from "./store/useFeroStore";

const FILE_MUTATING_TOOLS = new Set(["write_file", "append_file", "edit_file"]);
const SESSION_SCOPED_EVENTS = new Set([
  "token_delta",
  "reasoning_delta",
  "user_message",
  "message_completed",
  "tool_call_started",
  "tool_call_args_delta",
  "tool_call_finished",
  "agent_state_changed",
  "turn_telemetry",
  "input_requested",
  "input_resolved",
  "terminal_task_started",
  "terminal_output_delta",
  "terminal_task_finished",
  "task_checklist_updated",
  "wave_state_changed",
  "subagent_phase_changed",
  "shell_retry_observed",
  "task_timer_updated",
]);

const DRAWER_TABS: { id: RightDrawerTab; label: string; icon: typeof Terminal }[] = [
  { id: "terminal", label: "Terminal", icon: Terminal },
  { id: "browser", label: "Browser", icon: Globe },
  { id: "history", label: "Zaman Makinesi", icon: History },
  { id: "review", label: "Review", icon: GitCompare },
  { id: "code", label: "Code", icon: Code2 },
  { id: "preview", label: "Preview", icon: Eye },
  { id: "swarm", label: "Swarm", icon: GitBranch },
];

function formatRelativeTime(iso: string): string {
  const ts = Date.parse(iso);
  if (Number.isNaN(ts)) return "";
  const diffSec = Math.max(0, Math.floor((Date.now() - ts) / 1000));
  if (diffSec < 60) return "now";
  const mins = Math.floor(diffSec / 60);
  if (mins < 60) return `${mins}m`;
  const hours = Math.floor(mins / 60);
  if (hours < 24) return `${hours}h`;
  const days = Math.floor(hours / 24);
  return `${days}d`;
}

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
  const voiceMicRef = useRef<VoiceMicController | null>(null);
  const voiceSpeechRecRef = useRef<BrowserSpeechRecognizer | null>(null);
  const voiceSynthRef = useRef<BrowserSpeechSynthesizer | null>(null);
  const voicePlayerRef = useRef<VoiceAudioQueuePlayer | null>(null);
  const voiceStateRef = useRef(state.voice);
  const voiceDraftSeqRef = useRef(1);
  const pttHoldActiveRef = useRef(false);
  const browserPttTranscriptRef = useRef("");
  const bargeInOccurredRef = useRef(false);
  const interruptedTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const handsFreeActiveRef = useRef(handsFreeActive);
  handsFreeActiveRef.current = handsFreeActive;

  useEffect(() => {
    voiceStateRef.current = state.voice;
  }, [state.voice]);

  useEffect(() => {
    if (state.voice.phase !== "speaking") {
      setVoiceTtsLevel(0);
      return;
    }
    let raf = 0;
    const tick = () => {
      const level = voicePlayerRef.current?.isPlaying
        ? voicePlayerRef.current.getOutputLevel()
        : 0.25 + Math.abs(Math.sin(performance.now() * 0.008)) * 0.25;
      setVoiceTtsLevel(level);
      raf = requestAnimationFrame(tick);
    };
    raf = requestAnimationFrame(tick);
    return () => cancelAnimationFrame(raf);
  }, [state.voice.phase]);

  useEffect(() => {
    const mic = new VoiceMicController();
    const rec = new BrowserSpeechRecognizer();
    const synth = new BrowserSpeechSynthesizer();
    const player = new VoiceAudioQueuePlayer({
      onIdle: () => {
        setState((prev) =>
          prev.voice.phase === "speaking" ? setVoicePhase(prev, "idle") : prev,
        );
      },
      onError: (msg) => {
        setState((prev) => setVoiceError(setVoicePhase(prev, "idle"), msg));
      },
    });
    voiceMicRef.current = mic;
    voiceSpeechRecRef.current = rec;
    voiceSynthRef.current = synth;
    voicePlayerRef.current = player;
    return () => {
      mic.stopAll();
      rec.abort();
      synth.stop();
      player.stopAll();
    };
  }, []);

  useEffect(() => {
    activeSessionIdRef.current = state.activeSessionId;
  }, [state.activeSessionId]);

  useEffect(() => {
    if (!projectMenuOpen) return;
    const onDocClick = (e: MouseEvent) => {
      if (projectPopRef.current && !projectPopRef.current.contains(e.target as Node)) {
        setProjectMenuOpen(false);
      }
    };
    document.addEventListener("mousedown", onDocClick);
    return () => document.removeEventListener("mousedown", onDocClick);
  }, [projectMenuOpen]);

  // Close modal overlay on Escape
  useEffect(() => {
    if (!state.activeModalView) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        setState((prev) => ({ ...prev, activeModalView: null }));
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [state.activeModalView]);

  // Resizable right drawer left-edge drag handle
  const handleStartResize = (e: React.MouseEvent) => {
    e.preventDefault();
    resizingRef.current = true;
    const onMove = (ev: MouseEvent) => {
      if (!resizingRef.current) return;
      const nextWidth = Math.max(
        360,
        Math.min(Math.floor(window.innerWidth * 0.78), window.innerWidth - ev.clientX),
      );
      setState((prev) => ({
        ...prev,
        rightDrawerMaximized: false,
        rightDrawerWidth: nextWidth,
      }));
    };
    const onUp = () => {
      resizingRef.current = false;
      window.removeEventListener("mousemove", onMove);
      window.removeEventListener("mouseup", onUp);
    };
    window.addEventListener("mousemove", onMove);
    window.addEventListener("mouseup", onUp);
  };

  const refreshFileTree = useCallback(async (projectRoot: string, epoch: number) => {
    try {
      const tree = await tauriBridge.readProjectTree(projectRoot);
      if (epochRef.current !== epoch) return;
      setState((prev) =>
        prev.connectionEpoch === epoch ? { ...prev, fileTree: tree } : prev,
      );
    } catch {
      // Non-fatal in browser preview / non-Tauri environments
    }
  }, []);

  const hydrateFromDaemon = useCallback(
    async (
      client: FeroRpcClient,
      epoch: number,
      projectRoot: string,
      preferredSession?: string | null,
    ) => {
      const [
        health,
        providerRes,
        sessRes,
        pending,
        caps,
        mcpRes,
        autoRes,
        wtRes,
        swarmRes,
        swarmV2,
        fullCfgRes,
        browserStatusRes,
        voiceStatusRes,
        interactionStatusRes,
      ] = await Promise.all([
        client.call<DaemonHealth>("daemon.health"),
        client
          .call<ProviderListResponse>("provider.list")
          .catch(() => client.call<ModelListResponse>("model.list")),
        client.call<{ sessions: SessionSummary[] }>("session.list", { limit: 40 }),
        client.call<InputRequest[]>("input.list_pending"),
        client.call<CapabilityDescriptor[]>("registry.list", {}),
        client.call<McpStatusResponse>("mcp.status"),
        client.call<{ automations: AutomationStatusEntry[] }>("automation.list"),
        client.call<{ worktrees: WorktreeInfo[] }>("worktree.list"),
        client.call<{ tasks: SwarmTaskStatus[] }>("swarm.status"),
        refreshSwarmState(client),
        refreshFullConfig(client).catch(() => null),
        client.browserStatus().catch(() => null),
        client.voiceStatus().catch(() => null),
        client.interactionStatus().catch(() => null),
      ]);

      if (epochRef.current !== epoch) return;

      const sessions = sessRes.sessions ?? [];
      let sessionId =
        preferredSession && sessions.some((s) => s.id === preferredSession)
          ? preferredSession
          : sessions[0]?.id ?? null;

      if (!sessionId) {
        const created = await client.call<{ session_id: string }>("session.create", {
          profile: health.profile,
        });
        if (epochRef.current !== epoch) return;
        sessionId = created.session_id;
      }

      const [history, snapsRes, termTasks] = await Promise.all([
        client.call<EventEnvelope[]>("session.history", {
          session_id: sessionId,
          limit: 200,
        }),
        client.call<{ snapshots: SnapshotItem[] }>("session.snapshots", {
          session_id: sessionId,
        }),
        refreshTerminalTasks(client, sessionId).catch(() => []),
      ]);

      if (epochRef.current !== epoch) return;

      const brainStatus =
        health.brain_memory ??
        mcpRes.brain_memory ??
        createDefaultBrainMemoryStatus();

      setState((prev) => {
        if (prev.connectionEpoch !== epoch) return prev;
        activeSessionIdRef.current = sessionId;
        let next: FeroWorkbenchState = {
          ...prev,
          health,
          profile: health.profile,
          sessions,
          activeSessionId: sessionId,
          pendingInputs: pending ?? [],
          capabilities: caps ?? [],
          mcpServers: mcpRes.servers ?? [],
          brainMemory: brainStatus,
          automations: autoRes.automations ?? [],
          worktrees: wtRes.worktrees ?? [],
          swarmTasks: swarmRes.tasks ?? [],
          swarmConfig: swarmV2.swarmConfig,
          modelPool: swarmV2.modelPool,
          agentProfiles: swarmV2.agentProfiles,
          subagentRuns: swarmV2.subagentRuns,
          snapshots: snapsRes.snapshots ?? [],
          stream: [],
          taskChecklist: [],
          taskTimer: null,
          swarmWaves: [],
          terminalOutputs: {},
          tokensUsed: 0,
          errorBanner: null,
        };
        next = applyModelListResponse(next, providerRes);
        next = applyTerminalTasks(next, termTasks);
        if (fullCfgRes) {
          next = applyFullConfig(next, fullCfgRes.config);
          next = applyPermissionRules(next, fullCfgRes.rules);
        }
        if (browserStatusRes) {
          next = applyBrowserStatus(next, browserStatusRes);
        }
        if (voiceStatusRes) {
          next = applyVoiceStatus(next, voiceStatusRes);
        }
        if (interactionStatusRes) {
          next = applyInteractionStatus(next, interactionStatusRes);
        }
        for (const env of history ?? []) {
          next = applyHistoryEnvelope(next, env);
        }
        return next;
      });

      await refreshFileTree(projectRoot, epoch);
    },
    [refreshFileTree],
  );

    const selectProject = useCallback(
    async (project: ProjectEntry) => {
      voiceMicRef.current?.stopAll();
      voiceSpeechRecRef.current?.abort();
      voiceSynthRef.current?.stop();
      voicePlayerRef.current?.stopAll();
      setHandsFreeActive(false);

      const nextEpoch = epochRef.current + 1;
      epochRef.current = nextEpoch;
      activeProjectRootRef.current = project.root_path;

      rpcRef.current?.disconnect();
      rpcRef.current = null;
      setActiveWsUrl(null);

      setState((prev) => beginProjectSwitch(prev, project));

      try {
        const conn = await tauriBridge.ensureProjectDaemon(project.root_path, false);
        if (epochRef.current !== nextEpoch) return;
        setActiveWsUrl(conn.ws_url);

        const client = new FeroRpcClient(
          (env: EventEnvelope) => {
            if (epochRef.current !== nextEpoch) return;
            if (
              env.session_id &&
              activeSessionIdRef.current &&
              env.session_id !== activeSessionIdRef.current &&
              SESSION_SCOPED_EVENTS.has(env.event.type)
            ) {
              return;
            }
            const ev = env.event as DaemonEvent | VoiceEvent | InteractionEvent;
            setState((prev) => applyDaemonEventForEpoch(prev, nextEpoch, ev));

            if (ev.type === "voice_audio_chunk") {
              voicePlayerRef.current?.enqueue({
                turnId: ev.turn_id,
                sentenceIndex: ev.sentence_index,
                mimeType: ev.mime_type,
                audioBase64: ev.audio_base64,
              });
            }

            if (ev.type === "voice_playback_stopped") {
              voicePlayerRef.current?.stopAll();
              voiceSynthRef.current?.stop();
            }

            if (ev.type === "voice_mic_focus_changed" && ev.owner_window !== "main") {
              pttHoldActiveRef.current = false;
              setHandsFreeActive(false);
              voiceMicRef.current?.stopAll();
              voiceSpeechRecRef.current?.stop();
              setVoiceMicBands({ rms: 0, bass: 0, mid: 0, high: 0 });
              setState((prev) =>
                setVoiceVadLevel(
                  setVoicePhase(prev, prev.voice.phase === "muted" ? "muted" : "idle"),
                  0,
                ),
              );
            }

            if (
              ev.type === "message_completed" &&
              voiceStateRef.current.status?.active &&
              voiceStateRef.current.status.config.speak_responses &&
              voiceStateRef.current.status.config.tts.provider === "browser" &&
              ev.message?.trim()
            ) {
              const cfg = voiceStateRef.current.status.config;
              const started = voiceSynthRef.current?.speak(ev.message, {
                language: cfg.language,
                speed: cfg.tts.speed,
                voiceName: cfg.tts.voice || undefined,
                readCodeBlocks: cfg.read_code_blocks,
                onStart: () => {
                  setState((prev) => setVoicePhase(prev, "speaking"));
                },
                onEnd: () => {
                  setState((prev) =>
                    prev.voice.phase === "speaking" ? setVoicePhase(prev, "idle") : prev,
                  );
                },
                onError: (msg) => {
                  setState((prev) => setVoiceError(setVoicePhase(prev, "idle"), msg));
                },
              });
              if (started) {
                setState((prev) => setVoicePhase(prev, "speaking"));
              }
            }

            if (env.event.type === "config_changed") {
              void refreshFullConfig(client)
                .then((res) => {
                  if (epochRef.current !== nextEpoch) return;
                  setState((prev) =>
                    prev.connectionEpoch === nextEpoch
                      ? applyPermissionRules(applyFullConfig(prev, res.config), res.rules)
                      : prev,
                  );
                })
                .catch(() => {});
              void client
                .voiceStatus()
                .then((vs) => {
                  if (epochRef.current !== nextEpoch) return;
                  setState((prev) =>
                    prev.connectionEpoch === nextEpoch ? applyVoiceStatus(prev, vs) : prev,
                  );
                })
                .catch(() => {});
            }

            if (
              env.event.type === "tool_call_finished" &&
              env.event.ok &&
              FILE_MUTATING_TOOLS.has(env.event.tool)
            ) {
              const root = activeProjectRootRef.current;
              if (root) {
                void refreshFileTree(root, nextEpoch);
                setPreviewRevision((v) => v + 1);
                const out =
                  env.event.output && typeof env.event.output === "object"
                    ? (env.event.output as Record<string, unknown>)
                    : null;
                const mutatedPath =
                  out && typeof out.file_path === "string"
                    ? out.file_path
                    : out && typeof out.path === "string"
                      ? out.path
                      : null;
                if (mutatedPath) {
                  void tauriBridge
                    .readProjectFile(root, mutatedPath)
                    .then((file) => {
                      if (epochRef.current !== nextEpoch) return;
                      setState((prev) => ({
                        ...prev,
                        openFile: {
                          path: file.path,
                          language: file.language,
                          content: file.content,
                          savedContent: file.content,
                        },
                      }));
                    })
                    .catch(() => {});
                }
              }
            }
          },
          (connectionState) => {
            if (epochRef.current !== nextEpoch) return;
            setState((prev) =>
              prev.connectionEpoch === nextEpoch ? { ...prev, connectionState } : prev,
            );
          },
        );
        rpcRef.current = client;

        await client.connect(conn.ws_url);
        if (epochRef.current !== nextEpoch) {
          client.disconnect();
          return;
        }

        await hydrateFromDaemon(client, nextEpoch, project.root_path, project.last_session_id);
        if (epochRef.current !== nextEpoch) return;

        const refreshed = await tauriBridge.listProjects();
        if (epochRef.current !== nextEpoch) return;
        setState((prev) => mergeProjectList(prev, refreshed));
      } catch (err) {
        if (epochRef.current !== nextEpoch) return;
        const msg = err instanceof Error ? err.message : String(err);
        setState((prev) =>
          prev.connectionEpoch === nextEpoch
            ? { ...prev, connectionState: "disconnected", errorBanner: msg }
            : prev,
        );
      }
    },
    [hydrateFromDaemon, refreshFileTree],
  );

  // Initial load: pick first existing project ONLY when activeProjectId is null
  useEffect(() => {
    let cancelled = false;
    void (async () => {
      const projects = await tauriBridge.listProjects();
      if (cancelled) return;
      setState((prev) => mergeProjectList(prev, projects));
      const firstExisting = projects.find((p) => p.exists);
      if (firstExisting && epochRef.current === 0) {
        await selectProject(firstExisting);
      }
    })();
    return () => {
      cancelled = true;
      rpcRef.current?.disconnect();
    };
  }, [selectProject]);

  // Auto-sync Tauri secondary interaction windows (overlay + HUD) when interaction.enabled changes
  const interactionConfigEnabled = Boolean(
    (state.fullConfig as { interaction?: InteractionConfig } | null)
      ?.interaction?.enabled,
  );
  const interactionEnabled =
    state.interaction.enabled || interactionConfigEnabled;

  useEffect(() => {
    if (!tauriBridge.isTauriRuntime()) return;
    if (
      interactionEnabled &&
      state.connectionState === "connected" &&
      activeWsUrl
    ) {
      void invoke("open_interaction_windows", { wsUrl: activeWsUrl }).catch(
        () => {},
      );
    } else {
      void invoke("close_interaction_windows").catch(() => {});
    }
  }, [interactionEnabled, state.connectionState, activeWsUrl]);

  // Global keyboard shortcuts for pending PermissionApproval (Y / A / N) when not in an input
  const firstPending = state.pendingInputs[0] ?? null;
  const handleRespondApproval = useCallback(
    async (requestId: string, opts: ApprovalResponseOptions) => {
      if (!rpcRef.current) return;
      try {
        await rpcRef.current.call("input.respond", {
          request_id: requestId,
          approved: opts.approved,
          remember_for_session: !!opts.rememberForSession,
          remember_always: !!opts.rememberAlways,
          ...(opts.reason ? { reason: opts.reason } : {}),
        });
      } catch (err) {
        setState((prev) => ({
          ...prev,
          errorBanner: err instanceof Error ? err.message : String(err),
        }));
      }
    },
    [],
  );

  useEffect(() => {
    if (!firstPending || firstPending.kind.kind !== "permission_approval") return;
    const onKeyDown = (e: KeyboardEvent) => {
      const tag = (e.target as HTMLElement | null)?.tagName;
      if (tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT") return;
      const key = e.key.toLowerCase();
      if (key === "y") {
        e.preventDefault();
        void handleRespondApproval(firstPending.request_id, { approved: true });
      } else if (key === "a") {
        e.preventDefault();
        void handleRespondApproval(firstPending.request_id, {
          approved: true,
          rememberForSession: true,
        });
      } else if (key === "n") {
        e.preventDefault();
        void handleRespondApproval(firstPending.request_id, { approved: false });
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [firstPending, handleRespondApproval]);

  // Safety-net pending-input sync while an agent turn is active
  useEffect(() => {
    const activeTurn =
      state.agentState === "running" ||
      state.agentState === "planning" ||
      state.agentState === "waiting_for_user";
    if (!activeTurn || state.connectionState !== "connected") return;
    const epoch = epochRef.current;
    const timer = setInterval(() => {
      const client = rpcRef.current;
      if (!client || epochRef.current !== epoch) return;
      void client
        .call<InputRequest[]>("input.list_pending")
        .then((pending) => {
          if (epochRef.current !== epoch) return;
          setState((prev) => {
            if (prev.connectionEpoch !== epoch) return prev;
            const prevIds = prev.pendingInputs.map((p) => p.request_id).join(",");
            const nextIds = (pending ?? []).map((p) => p.request_id).join(",");
            if (prevIds === nextIds) return prev;
            return {
              ...prev,
              pendingInputs: pending ?? [],
              agentState:
                (pending ?? []).length > 0 ? "waiting_for_user" : prev.agentState,
            };
          });
        })
        .catch(() => {});
    }, 1200);
    return () => clearInterval(timer);
  }, [state.agentState, state.connectionState]);

  const handleAddProject = async (seed = true) => {
    const picked = await tauriBridge.pickProjectFolder();
    if (!picked) return;
    try {
      const added = await tauriBridge.addProject(picked, undefined, undefined, seed);
      const list = await tauriBridge.listProjects();
      const target = list.find((p) => p.id === added.id) ?? added;
      setState((prev) => mergeProjectList(prev, list));
      await selectProject(target);
    } catch (err) {
      setState((prev) => ({
        ...prev,
        errorBanner: err instanceof Error ? err.message : String(err),
      }));
    }
  };

  const handleRemoveProject = async (id: string) => {
    try {
      await tauriBridge.removeProject(id);
      const list = await tauriBridge.listProjects();
      if (state.activeProjectId === id) {
        epochRef.current += 1;
        activeProjectRootRef.current = null;
        activeSessionIdRef.current = null;
        rpcRef.current?.disconnect();
        rpcRef.current = null;
      }
      setState((prev) => mergeProjectList(prev, list));
    } catch (err) {
      setState((prev) => ({
        ...prev,
        errorBanner: err instanceof Error ? err.message : String(err),
      }));
    }
  };

  const handleOpenFileInDrawer = async (relativePath: string) => {
    if (!state.activeProject) return;
    const epoch = epochRef.current;
    try {
      const file = await tauriBridge.readProjectFile(
        state.activeProject.root_path,
        relativePath,
      );
      if (epochRef.current !== epoch) return;
      setState((prev) => ({
        ...openRightDrawer(prev, "code"),
        openFile: {
          path: file.path,
          language: file.language,
          content: file.content,
          savedContent: file.content,
        },
      }));
    } catch (err) {
      setState((prev) => ({
        ...prev,
        errorBanner: err instanceof Error ? err.message : String(err),
      }));
    }
  };

  const handleSaveOpenFile = async () => {
    if (!state.activeProject || !state.openFile) return;
    try {
      await tauriBridge.writeProjectFile(
        state.activeProject.root_path,
        state.openFile.path,
        state.openFile.content,
      );
      setState((prev) =>
        prev.openFile
          ? {
              ...prev,
              openFile: { ...prev.openFile, savedContent: prev.openFile.content },
            }
          : prev,
      );
      setPreviewRevision((v) => v + 1);
    } catch (err) {
      setState((prev) => ({
        ...prev,
        errorBanner: err instanceof Error ? err.message : String(err),
      }));
    }
  };

  const handleRefreshTerminalTasks = useCallback(async () => {
    const client = rpcRef.current;
    if (!client) return;
    const epoch = epochRef.current;
    try {
      const tasks = await refreshTerminalTasks(client, activeSessionIdRef.current);
      if (epochRef.current !== epoch) return;
      setState((prev) => applyTerminalTasks(prev, tasks));
    } catch {
      // Non-fatal
    }
  }, []);

  const handleSelectTerminalTask = useCallback(async (taskId: string) => {
    setState((prev) => ({
      ...openRightDrawer(prev, "terminal"),
      selectedTerminalTaskId: taskId,
    }));
    const client = rpcRef.current;
    if (!client) return;
    const epoch = epochRef.current;
    try {
      const res = await selectTerminalTask(client, taskId);
      if (epochRef.current !== epoch) return;
      setState((prev) => applyTerminalOutput(prev, taskId, res.lines ?? [], res.task));
    } catch {
      // Non-fatal if task was just created and has no buffered output yet
    }
  }, []);

  const handleOpenTerminalTask = useCallback(
    (taskId?: string) => {
      if (taskId) {
        void handleSelectTerminalTask(taskId);
      } else {
        setState((prev) => openRightDrawer(prev, "terminal"));
        void handleRefreshTerminalTasks().then(() => {
          setState((prev) => {
            if (prev.selectedTerminalTaskId) {
              void handleSelectTerminalTask(prev.selectedTerminalTaskId);
            }
            return prev;
          });
        });
      }
    },
    [handleRefreshTerminalTasks, handleSelectTerminalTask],
  );

  const handleStopTerminalTask = useCallback(async (taskId: string) => {
    const client = rpcRef.current;
    if (!client) return;
    try {
      const res = await stopTerminalTask(client, taskId);
      setState((prev) => ({
        ...prev,
        terminalTasks: prev.terminalTasks.map((t) =>
          t.task_id === taskId ? res.task : t,
        ),
      }));
    } catch (err) {
      setState((prev) => ({
        ...prev,
        errorBanner: err instanceof Error ? err.message : String(err),
      }));
    }
  }, []);

  const handleCompact = async () => {
    if (!rpcRef.current || !state.activeSessionId) return;
    try {
      await rpcRef.current.call("session.compact", { session_id: state.activeSessionId });
    } catch (err) {
      setState((prev) => ({
        ...prev,
        errorBanner: err instanceof Error ? err.message : String(err),
      }));
    }
  };

  const handleNewSession = async () => {
    if (!rpcRef.current || !state.activeProject) return;
    try {
      const res = await rpcRef.current.call<{ session_id: string }>("session.create", {
        profile: state.profile,
      });
      await hydrateFromDaemon(
        rpcRef.current,
        epochRef.current,
        state.activeProject.root_path,
        res.session_id,
      );
    } catch (err) {
      setState((prev) => ({
        ...prev,
        errorBanner: err instanceof Error ? err.message : String(err),
      }));
    }
  };

  const handleSelectSession = async (sessionId: string) => {
    if (!rpcRef.current || !state.activeProject) return;
    try {
      await hydrateFromDaemon(
        rpcRef.current,
        epochRef.current,
        state.activeProject.root_path,
        sessionId,
      );
    } catch (err) {
      setState((prev) => ({
        ...prev,
        errorBanner: err instanceof Error ? err.message : String(err),
      }));
    }
  };

  const handleSendPrompt = useCallback(
    async (prompt: string, modality: "text" | "voice" = "text") => {
      const client = rpcRef.current;
      const sessionId = activeSessionIdRef.current;
      if (!client || !sessionId) return;

      if (prompt === "/compact") {
        await handleCompact();
        return;
      }
      if (prompt === "/new") {
        await handleNewSession();
        return;
      }
      if (prompt === "/worktrees") {
        setState((prev) => openRightDrawer(prev, "swarm"));
        return;
      }
      if (prompt === "/automations") {
        setState((prev) => ({ ...prev, activeModalView: "automations" }));
        return;
      }
      if (prompt === "/skills" || prompt === "/mcp" || prompt.startsWith("/map")) {
        setState((prev) => ({ ...prev, activeModalView: "capabilities" }));
        return;
      }

      setState((prev) => ({
        ...prev,
        stream: [...prev.stream, { id: `user-${Date.now()}`, kind: "user", text: prompt }],
      }));

      try {
        await client.agentPrompt({
          session_id: sessionId,
          agent_id: "main",
          prompt,
          modality,
        });
      } catch (err) {
        setState((prev) => ({
          ...prev,
          errorBanner: err instanceof Error ? err.message : String(err),
        }));
      }
    },
    [],
  );

  const showInterruptedBriefly = useCallback(() => {
    if (interruptedTimerRef.current) {
      clearTimeout(interruptedTimerRef.current);
    }
    setState((prev) => setVoicePhase(prev, "interrupted"));
    interruptedTimerRef.current = setTimeout(() => {
      interruptedTimerRef.current = null;
      setState((prev) =>
        prev.voice.phase === "interrupted"
          ? setVoicePhase(prev, handsFreeActiveRef.current ? "listening" : "idle")
          : prev,
      );
    }, 1400);
  }, []);

  const handleVoiceInterrupt = useCallback(
    (reason = "user_stop", stopOnly = true) => {
      voicePlayerRef.current?.stopAll();
      voiceSynthRef.current?.stop();
      if (stopOnly) {
        showInterruptedBriefly();
      } else {
        setState((prev) =>
          prev.voice.phase === "speaking" ? setVoicePhase(prev, "idle") : prev,
        );
      }
      const client = rpcRef.current;
      const sessionId = activeSessionIdRef.current;
      if (client && sessionId) {
        void client
          .voiceInterrupt({
            session_id: sessionId,
            reason,
            stop_only: stopOnly,
          })
          .catch(() => {});
      } else if (client) {
        void client.voiceCancel({ reason }).catch(() => {});
      }
    },
    [showInterruptedBriefly],
  );

  const handleVoiceStopSpeaking = useCallback(
    (reason = "user_stop") => {
      handleVoiceInterrupt(reason, reason === "user_stop");
    },
    [handleVoiceInterrupt],
  );

  const deliverVoiceTranscript = useCallback(
    async (text: string) => {
      const trimmed = text.trim();
      setVoiceInterimTranscript("");
      if (!trimmed) return;
      const cfg = voiceStateRef.current.status?.config;
      const stopWords = cfg?.barge_in_stop_words ?? [
        "dur",
        "dur bi",
        "sus",
        "kes",
        "tamam dur",
        "bekle",
        "iptal",
        "stop",
      ];
      const wasBargeIn = bargeInOccurredRef.current;
      bargeInOccurredRef.current = false;

      if (isStopOnlyCommand(trimmed, stopWords)) {
        handleVoiceInterrupt(wasBargeIn ? "barge_in_stop_only" : "stop_command", true);
        return;
      }

      if (cfg && cfg.auto_send && cfg.mode !== "dictation_only") {
        await handleSendPrompt(trimmed, "voice");
      } else {
        setVoiceDraftAppend({ seq: voiceDraftSeqRef.current++, text: trimmed });
      }
    },
    [handleSendPrompt, handleVoiceInterrupt],
  );

  const handleVoicePttStart = useCallback(async () => {
    const status = voiceStateRef.current.status;
    if (!status?.active || status.config.mode === "off") return;
    if (pttHoldActiveRef.current) return;
    pttHoldActiveRef.current = true;
    void rpcRef.current?.voiceSetMicOwner("main").catch(() => {});
    setVoiceDockOpen(true);
    setVoiceMicMuted(false);

    if (status.config.barge_in && voiceStateRef.current.phase === "speaking") {
      bargeInOccurredRef.current = true;
      handleVoiceInterrupt("barge_in", false);
    }

    setVoiceInterimTranscript("");
    setState((prev) => setVoiceError(setVoicePhase(prev, "listening"), null));

    if (status.config.stt.provider === "browser") {
      browserPttTranscriptRef.current = "";
      voiceSpeechRecRef.current?.start({
        language: status.config.language,
        continuous: true,
        onInterim: (t) => {
          browserPttTranscriptRef.current = t;
          setVoiceInterimTranscript(t);
        },
        onFinal: (t) => {
          browserPttTranscriptRef.current = t;
          setVoiceInterimTranscript(t);
        },
        onError: (msg) => {
          pttHoldActiveRef.current = false;
          setState((prev) => setVoiceError(setVoicePhase(prev, "idle"), msg));
        },
        onEnd: () => {
          if (!pttHoldActiveRef.current) return;
          pttHoldActiveRef.current = false;
          const captured = browserPttTranscriptRef.current;
          browserPttTranscriptRef.current = "";
          setState((prev) => setVoicePhase(prev, "idle"));
          void deliverVoiceTranscript(captured);
        },
      });
      return;
    }

    try {
      await voiceMicRef.current?.startPushToTalk({
        deviceId: status.config.input_device_id ?? null,
        preRollMs: status.config.stt.pre_roll_ms ?? 450,
        onLevel: (rms) => {
          setState((prev) => setVoiceVadLevel(prev, rms));
        },
        onAudioFrame: (bands) => {
          setVoiceMicBands({
            rms: bands.rms,
            bass: bands.bass,
            mid: bands.mid,
            high: bands.high,
          });
        },
      });
    } catch (err) {
      pttHoldActiveRef.current = false;
      setState((prev) =>
        setVoiceError(
          setVoicePhase(prev, "idle"),
          err instanceof Error ? err.message : "Mikrofon başlatılamadı.",
        ),
      );
    }
  }, [deliverVoiceTranscript, handleVoiceInterrupt]);

  const handleVoicePttStop = useCallback(async () => {
    if (!pttHoldActiveRef.current) return;
    pttHoldActiveRef.current = false;
    const status = voiceStateRef.current.status;
    if (!status) {
      voiceMicRef.current?.stopAll();
      voiceSpeechRecRef.current?.stop();
      setState((prev) => setVoiceVadLevel(setVoicePhase(prev, "idle"), 0));
      return;
    }

    if (status.config.stt.provider === "browser") {
      voiceSpeechRecRef.current?.stop();
      const captured = browserPttTranscriptRef.current;
      browserPttTranscriptRef.current = "";
      setState((prev) => setVoicePhase(prev, "idle"));
      await deliverVoiceTranscript(captured);
      return;
    }

    const clip = await voiceMicRef.current?.stopPushToTalk();
    setState((prev) => setVoiceVadLevel(prev, 0));
    setVoiceMicBands({ rms: 0, bass: 0, mid: 0, high: 0 });
    if (!clip || !rpcRef.current) {
      setState((prev) => setVoicePhase(prev, "idle"));
      return;
    }
    setState((prev) => setVoicePhase(prev, "transcribing"));
    try {
      const contextHint =
        status.config.stt.domain_vocabulary?.join(", ") || undefined;
      const res = await rpcRef.current.voiceTranscribe({
        audio_base64: clip.audioBase64,
        mime_type: clip.mimeType,
        filename: clip.filename,
        session_id: activeSessionIdRef.current ?? undefined,
        context_hint: contextHint,
      });
      setState((prev) => setVoicePhase(prev, "idle"));
      if (res.ignored) return;
      await deliverVoiceTranscript(res.text);
    } catch (err) {
      setState((prev) =>
        setVoiceError(
          setVoicePhase(prev, "idle"),
          err instanceof Error ? err.message : "Ses yazıya çevrilemedi.",
        ),
      );
    }
  }, [deliverVoiceTranscript]);

  const startHandsFreeCapture = useCallback(async () => {
    const status = voiceStateRef.current.status;
    if (!status?.active || status.config.mode !== "hands_free") return;

    void rpcRef.current?.voiceSetMicOwner("main").catch(() => {});
    setVoiceDockOpen(true);
    setVoiceKeyboardExpanded(false);
    setVoiceMicMuted(false);
    setVoiceInterimTranscript("");
    setState((prev) => setVoiceError(setVoicePhase(prev, "listening"), null));

    if (status.config.stt.provider === "browser") {
      setHandsFreeActive(true);
      voiceSpeechRecRef.current?.start({
        language: status.config.language,
        continuous: true,
        onInterim: (interim) => {
          setVoiceInterimTranscript(interim);
          if (
            voiceStateRef.current.status?.config.barge_in &&
            voiceStateRef.current.phase === "speaking"
          ) {
            bargeInOccurredRef.current = true;
            handleVoiceInterrupt("barge_in", false);
          }
        },
        onFinal: (text) => {
          setVoiceInterimTranscript("");
          if (
            voiceStateRef.current.status?.config.barge_in &&
            voiceStateRef.current.phase === "speaking"
          ) {
            bargeInOccurredRef.current = true;
            handleVoiceInterrupt("barge_in", false);
          }
          void deliverVoiceTranscript(text);
        },
        onError: (msg) => {
          setHandsFreeActive(false);
          setState((prev) => setVoiceError(setVoicePhase(prev, "idle"), msg));
        },
        onEnd: () => {
          setHandsFreeActive(false);
          setState((prev) =>
            prev.voice.phase === "listening" ? setVoicePhase(prev, "idle") : prev,
          );
        },
      });
      return;
    }

    try {
      setHandsFreeActive(true);
      await voiceMicRef.current?.startHandsFreeVad({
        threshold: status.config.vad_threshold,
        silenceMs: Math.max(status.config.vad_silence_ms, 1000),
        minSpeechMs: 350,
        preRollMs: status.config.stt.pre_roll_ms ?? 450,
        deviceId: status.config.input_device_id ?? null,
        bargeIn: status.config.barge_in,
        bargeInMinSpeechMs: status.config.barge_in_min_speech_ms ?? 260,
        isTtsPlaying: () =>
          voiceStateRef.current.phase === "speaking" ||
          (voicePlayerRef.current?.isPlaying ?? false),
        getTtsLevel: () => voicePlayerRef.current?.getOutputLevel() ?? 0,
        onLevel: (rms) => {
          setState((prev) => setVoiceVadLevel(prev, rms));
        },
        onAudioFrame: (bands) => {
          setVoiceMicBands({
            rms: bands.rms,
            bass: bands.bass,
            mid: bands.mid,
            high: bands.high,
          });
        },
        onBargeIn: () => {
          bargeInOccurredRef.current = true;
          handleVoiceInterrupt("barge_in", false);
        },
        onSpeechStart: () => {
          setState((prev) => setVoicePhase(prev, "listening"));
        },
        onUtteranceReady: async (clip) => {
          if (!rpcRef.current) return;
          setState((prev) => setVoicePhase(prev, "transcribing"));
          try {
            const contextHint =
              voiceStateRef.current.status?.config.stt.domain_vocabulary?.join(", ") ||
              undefined;
            const res = await rpcRef.current.voiceTranscribe({
              audio_base64: clip.audioBase64,
              mime_type: clip.mimeType,
              filename: clip.filename,
              session_id: activeSessionIdRef.current ?? undefined,
              context_hint: contextHint,
            });
            setState((prev) => setVoicePhase(prev, "listening"));
            if (res.ignored) return;
            await deliverVoiceTranscript(res.text);
          } catch (err) {
            setState((prev) =>
              setVoiceError(
                setVoicePhase(prev, "listening"),
                err instanceof Error ? err.message : "Ses yazıya çevrilemedi.",
              ),
            );
          }
        },
        onError: (msg) => {
          setHandsFreeActive(false);
          setState((prev) => setVoiceError(setVoicePhase(prev, "idle"), msg));
        },
      });
    } catch (err) {
      setHandsFreeActive(false);
      setState((prev) =>
        setVoiceError(
          setVoicePhase(prev, "idle"),
          err instanceof Error ? err.message : "Eller serbest dinleme başlatılamadı.",
        ),
      );
    }
  }, [deliverVoiceTranscript, handleVoiceInterrupt]);

  const handleVoiceHandsFreeToggle = useCallback(async () => {
    if (handsFreeActive) {
      voiceMicRef.current?.stopAll();
      voiceSpeechRecRef.current?.stop();
      setHandsFreeActive(false);
      setVoiceMicBands({ rms: 0, bass: 0, mid: 0, high: 0 });
      setState((prev) => setVoiceVadLevel(setVoicePhase(prev, "idle"), 0));
      return;
    }
    await startHandsFreeCapture();
  }, [handsFreeActive, startHandsFreeCapture]);

  const handleVoiceToggleMute = useCallback(() => {
    if (!voiceMicMuted) {
      setVoiceMicMuted(true);
      voiceMicRef.current?.stopAll();
      voiceSpeechRecRef.current?.stop();
      setVoiceMicBands({ rms: 0, bass: 0, mid: 0, high: 0 });
      setState((prev) => setVoiceVadLevel(setVoicePhase(prev, "muted"), 0));
    } else {
      setVoiceMicMuted(false);
      if (handsFreeActive) {
        void startHandsFreeCapture();
      } else {
        setState((prev) => setVoicePhase(prev, "idle"));
      }
    }
  }, [handsFreeActive, startHandsFreeCapture, voiceMicMuted]);

  const handleVoiceExitMode = useCallback(() => {
    voiceMicRef.current?.stopAll();
    voiceSpeechRecRef.current?.abort();
    voicePlayerRef.current?.stopAll();
    voiceSynthRef.current?.stop();
    setHandsFreeActive(false);
    setVoiceDockOpen(false);
    setVoiceOrbFocused(false);
    setVoiceKeyboardExpanded(false);
    setVoiceMicMuted(false);
    setVoiceInterimTranscript("");
    setVoiceMicBands({ rms: 0, bass: 0, mid: 0, high: 0 });
    setState((prev) => setVoiceVadLevel(setVoicePhase(prev, "idle"), 0));
  }, []);

  const handleVoiceOrbClick = useCallback(() => {
    const phase = voiceStateRef.current.phase;
    if (phase === "speaking" || phase === "thinking") {
      handleVoiceInterrupt("orb_interrupt", true);
      return;
    }
    const mode = voiceStateRef.current.status?.config.mode;
    if (mode === "hands_free") {
      if (!handsFreeActive) {
        void startHandsFreeCapture();
      } else {
        handleVoiceToggleMute();
      }
      return;
    }
    if (phase === "listening") {
      void handleVoicePttStop();
    } else {
      void handleVoicePttStart();
    }
  }, [
    handleVoiceInterrupt,
    handleVoicePttStart,
    handleVoicePttStop,
    handleVoiceToggleMute,
    handsFreeActive,
    startHandsFreeCapture,
  ]);

  // Global Alt+V Push-to-Talk & Esc barge-in shortcuts
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape" && !state.activeModalView && voiceStateRef.current.phase === "speaking") {
        e.preventDefault();
        handleVoiceStopSpeaking("user_stop");
        return;
      }
      if (e.altKey && !e.ctrlKey && !e.metaKey && e.key.toLowerCase() === "v") {
        if (e.repeat) return;
        const st = voiceStateRef.current.status;
        if (!st?.active || st.config.mode === "off" || st.config.mode === "hands_free") return;
        e.preventDefault();
        void handleVoicePttStart();
      }
    };
    const onKeyUp = (e: KeyboardEvent) => {
      if (e.key.toLowerCase() === "v" || !e.altKey) {
        if (pttHoldActiveRef.current) {
          void handleVoicePttStop();
        }
      }
    };
    window.addEventListener("keydown", onKeyDown);
    window.addEventListener("keyup", onKeyUp);
    return () => {
      window.removeEventListener("keydown", onKeyDown);
      window.removeEventListener("keyup", onKeyUp);
    };
  }, [state.activeModalView, handleVoicePttStart, handleVoicePttStop, handleVoiceStopSpeaking]);

  // Ensure mic tracks are stopped if voice is disabled while hands-free is active
  useEffect(() => {
    if (!state.voice.status?.active && handsFreeActive) {
      voiceMicRef.current?.stopAll();
      voiceSpeechRecRef.current?.stop();
      setHandsFreeActive(false);
      setState((prev) => setVoiceVadLevel(setVoicePhase(prev, "idle"), 0));
    }
  }, [state.voice.status?.active, handsFreeActive]);

  const handleCancel = async () => {
    if (!rpcRef.current || !state.activeSessionId) return;
    try {
      await rpcRef.current.call("agent.cancel", { session_id: state.activeSessionId });
      setState((prev) => ({
        ...prev,
        agentState: "cancelled",
        pendingInputs: [],
        liveCodeStream: null,
      }));
    } catch (err) {
      setState((prev) => ({
        ...prev,
        errorBanner: err instanceof Error ? err.message : String(err),
      }));
    }
  };

  const handleChangeProfile = async (profile: PermissionProfile) => {
    if (!rpcRef.current) return;
    try {
      await rpcRef.current.call("profile.set", { profile });
      setState((prev) => ({ ...prev, profile }));
    } catch (err) {
      setState((prev) => ({
        ...prev,
        errorBanner: err instanceof Error ? err.message : String(err),
      }));
    }
  };

  const handleCycleProfile = () => {
    const order: PermissionProfile[] = ["safe", "dev", "turbo"];
    const next = order[(order.indexOf(state.profile) + 1) % order.length];
    void handleChangeProfile(next);
  };

  const handleSelectModel = async (provider: string, model?: string) => {
    if (!rpcRef.current) return;
    try {
      const res = await rpcRef.current.call<ModelSelectResponse>("model.select", {
        provider,
        ...(model ? { model } : {}),
      });
      setState((prev) => applyModelSelectResponse(prev, res));
    } catch (err) {
      setState((prev) => ({
        ...prev,
        errorBanner: err instanceof Error ? err.message : String(err),
      }));
      throw err;
    }
  };

  const handleDiscoverModels = async (provider: string): Promise<DiscoveredModel[]> => {
    if (!rpcRef.current) return [];
    const res = await rpcRef.current.call<ProviderModelsResponse>(
      "provider.models",
      { provider },
      20_000,
    );
    return res.models ?? [];
  };

  const handleToggleProviderModel = async (
    payload: ProviderModelTogglePayload,
  ): Promise<ProviderModelToggleResponse> => {
    if (!rpcRef.current) {
      throw new Error("Not connected to daemon");
    }
    const res = await toggleProviderModel(rpcRef.current, payload);
    setState((prev) => applyProviderModelsToggle(prev, res));
    return res;
  };

  const handleUpsertProvider = async (payload: ProviderUpsertPayload) => {
    if (!rpcRef.current) return;
    const res = await rpcRef.current.call<ProviderUpsertResponse>(
      "provider.upsert",
      payload as unknown as Record<string, unknown>,
    );
    setState((prev) => {
      const nextOpts = res.providers ?? prev.modelOptions;
      const activeOpt = nextOpts.find((m) => m.is_active || m.active);
      const nextMax =
        (activeOpt?.context_window && activeOpt.context_window > 0
          ? activeOpt.context_window
          : null) ?? prev.maxTokens;
      return {
        ...prev,
        modelOptions: nextOpts,
        maxTokens: nextMax,
        health: prev.health ? { ...prev.health, max_context_tokens: nextMax } : null,
      };
    });
  };

  const handleDeleteProvider = async (name: string) => {
    if (!rpcRef.current) return;
    const res = await rpcRef.current.call<ProviderDeleteResponse>("provider.delete", {
      name,
    });
    setState((prev) => {
      const nextOpts = res.providers ?? prev.modelOptions;
      const activeOpt = nextOpts.find((m) => m.is_active || m.active);
      const nextMax =
        (activeOpt?.context_window && activeOpt.context_window > 0
          ? activeOpt.context_window
          : null) ?? prev.maxTokens;
      return {
        ...prev,
        modelOptions: nextOpts,
        maxTokens: nextMax,
        health: prev.health ? { ...prev.health, max_context_tokens: nextMax } : null,
      };
    });
  };

  const handleTestProvider = async (name: string): Promise<ProviderTestResult> => {
    if (!rpcRef.current) {
      return { ok: false, latency_ms: 0, discovered_models: [], error: "Not connected" };
    }
    return rpcRef.current.call<ProviderTestResult>("provider.test", { name }, 20_000);
  };

  const handleChangeThinkLevel = async (level: ThinkLevel) => {
    if (!rpcRef.current) return;
    try {
      const res = await rpcRef.current.call<ThinkingSetResponse>("thinking.set", {
        level,
      });
      setState((prev) => ({
        ...prev,
        thinkLevel: res.think_level,
        health: prev.health ? { ...prev.health, think_level: res.think_level } : null,
      }));
    } catch (err) {
      setState((prev) => ({
        ...prev,
        errorBanner: err instanceof Error ? err.message : String(err),
      }));
    }
  };

  const handleFetchLogs = useCallback(
    async (params: {
      limit?: number;
      level?: string;
      component?: string;
      search?: string;
    }): Promise<LogsTailResponse> => {
      if (!rpcRef.current) {
        return { log_dir: "", log_file: "", entries: [] };
      }
      return rpcRef.current.call<LogsTailResponse>("logs.tail", params);
    },
    [],
  );

  const handleExportLogs = useCallback(
    async (limit = 500): Promise<LogsExportResponse> => {
      if (!rpcRef.current) {
        return { log_dir: "", jsonl: "" };
      }
      return rpcRef.current.call<LogsExportResponse>("logs.export", { limit });
    },
    [],
  );

  const handleRespondAnswer = async (requestId: string, answer: string) => {
    if (!rpcRef.current) return;
    try {
      await rpcRef.current.call("input.respond", {
        request_id: requestId,
        answer,
      });
    } catch (err) {
      setState((prev) => ({
        ...prev,
        errorBanner: err instanceof Error ? err.message : String(err),
      }));
    }
  };

  const handleRefreshSwarm = useCallback(async () => {
    const client = rpcRef.current;
    if (!client) return;
    const epoch = epochRef.current;
    try {
      const [swarmV2, wtRes, swarmRes] = await Promise.all([
        refreshSwarmState(client),
        client
          .call<{ worktrees: WorktreeInfo[] }>("worktree.list")
          .catch(() => ({ worktrees: [] })),
        client
          .call<{ tasks: SwarmTaskStatus[] }>("swarm.status")
          .catch(() => ({ tasks: [] })),
      ]);
      if (epochRef.current !== epoch) return;
      setState((prev) => ({
        ...prev,
        swarmConfig: swarmV2.swarmConfig,
        modelPool: swarmV2.modelPool,
        agentProfiles: swarmV2.agentProfiles,
        subagentRuns: swarmV2.subagentRuns,
        worktrees: wtRes.worktrees ?? prev.worktrees,
        swarmTasks: swarmRes.tasks ?? prev.swarmTasks,
      }));
    } catch (err) {
      setState((prev) => ({
        ...prev,
        errorBanner: err instanceof Error ? err.message : String(err),
      }));
    }
  }, []);

  const handleUpdateSwarmConfig = useCallback(async (patch: Partial<SwarmConfig>) => {
    const client = rpcRef.current;
    if (!client) return;
    try {
      const updated = await updateSwarmConfig(client, patch);
      setState((prev) => ({ ...prev, swarmConfig: updated }));
      const poolRes = await refreshSwarmState(client);
      setState((prev) => ({ ...prev, modelPool: poolRes.modelPool }));
    } catch (err) {
      setState((prev) => ({
        ...prev,
        errorBanner: err instanceof Error ? err.message : String(err),
      }));
    }
  }, []);

  const handleUpsertAgentProfile = useCallback(async (profile: AgentProfile) => {
    const client = rpcRef.current;
    if (!client) return;
    const agents = await upsertAgentProfile(client, profile);
    setState((prev) => ({ ...prev, agentProfiles: agents }));
  }, []);

  const handleDeleteAgentProfile = useCallback(async (name: string) => {
    const client = rpcRef.current;
    if (!client) return;
    const res = await deleteAgentProfile(client, name);
    setState((prev) => ({ ...prev, agentProfiles: res.agents }));
  }, []);

  const handleInspectSubagent = useCallback(async (agentId: string) => {
    setState((prev) => ({
      ...openRightDrawer(prev, "swarm"),
      selectedSubagentId: agentId,
    }));
    const client = rpcRef.current;
    if (!client) return;
    try {
      const info = await inspectSubagent(client, agentId);
      setState((prev) =>
        prev.selectedSubagentId === agentId ? { ...prev, subagentInspect: info } : prev,
      );
    } catch {
      // Live-only subagent may not be persisted yet
    }
  }, []);

  const handleSteerSubagent = useCallback(async (agentId: string, message: string) => {
    const client = rpcRef.current;
    if (!client) return;
    await steerSubagent(client, agentId, message);
  }, []);

  const handleReassignSubagent = useCallback(
    async (agentId: string, provider: string, model: string) => {
      const client = rpcRef.current;
      if (!client) return;
      await reassignSubagent(client, { agent_id: agentId, provider, model });
      await handleRefreshSwarm();
      await handleInspectSubagent(agentId);
    },
    [handleInspectSubagent, handleRefreshSwarm],
  );

  const handleResumeSubagent = useCallback(
    async (agentId: string, prompt?: string) => {
      const client = rpcRef.current;
      if (!client) return;
      await resumeSubagent(client, agentId, prompt);
      await handleRefreshSwarm();
      await handleInspectSubagent(agentId);
    },
    [handleInspectSubagent, handleRefreshSwarm],
  );

  const handleCancelSubagent = useCallback(
    async (agentId: string) => {
      const client = rpcRef.current;
      if (!client) return;
      await cancelSubagent(client, agentId);
      await handleRefreshSwarm();
    },
    [handleRefreshSwarm],
  );

  const handleMergeSubagent = useCallback(
    async (agentId: string, strategy: "merge" | "squash" = "merge") => {
      const client = rpcRef.current;
      if (!client) {
        return { merged: false, message: "Not connected" };
      }
      const res = await mergeSubagent(client, agentId, strategy);
      await handleRefreshSwarm();
      if (state.activeProject) {
        void refreshFileTree(state.activeProject.root_path, epochRef.current);
      }
      return res;
    },
    [handleRefreshSwarm, refreshFileTree, state.activeProject],
  );

  const handleRefreshFullConfig = useCallback(async () => {
    const client = rpcRef.current;
    if (!client) return;
    const epoch = epochRef.current;
    try {
      const res = await refreshFullConfig(client);
      if (epochRef.current !== epoch) return;
      setState((prev) =>
        applyPermissionRules(applyFullConfig(prev, res.config), res.rules),
      );
    } catch (err) {
      setState((prev) => ({
        ...prev,
        errorBanner: err instanceof Error ? err.message : String(err),
      }));
    }
  }, []);

  const handleUpdateFullConfig = useCallback(
    async (patch: ConfigUpdatePatch) => {
      const client = rpcRef.current;
      if (!client) return;
      const res = await updateFullConfig(client, patch);
      await handleRefreshFullConfig();
      await handleRefreshSwarm();
      return res;
    },
    [handleRefreshFullConfig, handleRefreshSwarm],
  );

  const handleAddPermissionRule = useCallback(
    async (action: string, target: string) => {
      const client = rpcRef.current;
      if (!client) return;
      const rules = await addPermissionRule(client, action, target);
      setState((prev) => applyPermissionRules(prev, rules));
    },
    [],
  );

  const handleDeletePermissionRule = useCallback(
    async (action: string, target: string) => {
      const client = rpcRef.current;
      if (!client) return;
      const res = await deletePermissionRule(client, action, target);
      setState((prev) => applyPermissionRules(prev, res.rules ?? []));
    },
    [],
  );

  const handleResetModelBreaker = useCallback(
    async (provider: string, model?: string) => {
      const client = rpcRef.current;
      if (!client) return;
      try {
        const res = await resetModelBreaker(client, provider, model);
        setState((prev) => applyModelPool(prev, res.pool ?? prev.modelPool));
      } catch (err) {
        setState((prev) => ({
          ...prev,
          errorBanner: err instanceof Error ? err.message : String(err),
        }));
      }
    },
    [],
  );

  const handleRunDoctor = useCallback(async (): Promise<DoctorReport | null> => {
    const client = rpcRef.current;
    if (!client) return null;
    const report = await runDoctorCheck(client);
    setState((prev) => ({
      ...prev,
      doctorReport: report,
      brainMemory: report.brain_memory ?? prev.brainMemory,
    }));
    return report;
  }, []);

  const handleSetUiPrefs = useCallback((patch: Partial<UiPreferences>) => {
    setState((prev) => setUiPrefs(prev, patch));
  }, []);

  const handleReindexCapabilities = useCallback(async () => {
    const client = rpcRef.current;
    if (!client) return;
    await client.call("registry.reindex");
    const caps = await client.call<CapabilityDescriptor[]>("registry.list", {});
    setState((prev) => ({ ...prev, capabilities: caps ?? [] }));
  }, []);

  const handleRefreshMcp = useCallback(async () => {
    const client = rpcRef.current;
    if (!client) return;
    const res = await client.call<McpStatusResponse>("mcp.refresh", {}, 30_000);
    setState((prev) => ({
      ...prev,
      mcpServers: res.servers ?? [],
      brainMemory: res.brain_memory ?? prev.brainMemory,
    }));
  }, []);

  const handleCallMcpTool = useCallback(
    async (server: string, tool: string, args: Record<string, unknown>) => {
      const client = rpcRef.current;
      if (!client) throw new Error("Not connected to daemon");
      return client.call("mcp.call", { server, tool, arguments: args }, 30_000);
    },
    [],
  );

  const handleBrowserOpen = useCallback(async (url?: string, headless = true) => {
    const client = rpcRef.current;
    if (!client) return;
    try {
      const status = await client.browserOpen({
        ...(url ? { url } : {}),
        headless,
      });
      setState((prev) => applyBrowserStatus(prev, status));
    } catch (err) {
      setState((prev) => ({
        ...prev,
        errorBanner: err instanceof Error ? err.message : String(err),
      }));
    }
  }, []);

  const handleBrowserNavigate = useCallback(async (url: string) => {
    const client = rpcRef.current;
    if (!client) return;
    try {
      const res = await client.browserNavigate(url);
      setState((prev) => ({
        ...prev,
        browser: {
          ...prev.browser,
          url: res.url || url,
          title: res.title || prev.browser.title,
        },
      }));
    } catch (err) {
      setState((prev) => ({
        ...prev,
        errorBanner: err instanceof Error ? err.message : String(err),
      }));
    }
  }, []);

  const handleBrowserPause = useCallback(async (paused: boolean) => {
    const client = rpcRef.current;
    if (!client) return;
    try {
      const status = await client.browserPause(paused);
      setState((prev) => applyBrowserStatus(prev, status));
    } catch (err) {
      setState((prev) => ({
        ...prev,
        errorBanner: err instanceof Error ? err.message : String(err),
      }));
    }
  }, []);

  const handleBrowserMouseInput = useCallback(async (params: BrowserMouseInputParams) => {
    const client = rpcRef.current;
    if (!client) return;
    try {
      await client.browserMouseInput(params);
    } catch {
      // Non-fatal transient input forwarding error
    }
  }, []);

  const handleBrowserKeyInput = useCallback(async (params: BrowserKeyInputParams) => {
    const client = rpcRef.current;
    if (!client) return;
    try {
      await client.browserKeyInput(params);
    } catch {
      // Non-fatal transient input forwarding error
    }
  }, []);

  const handleBrowserClose = useCallback(async () => {
    const client = rpcRef.current;
    if (!client) return;
    try {
      const status = await client.browserClose();
      setState((prev) => applyBrowserStatus(prev, status));
    } catch (err) {
      setState((prev) => ({
        ...prev,
        errorBanner: err instanceof Error ? err.message : String(err),
      }));
    }
  }, []);

  const handleClearBrowserConsole = useCallback(() => {
    setState((prev) => clearBrowserConsoleEvents(prev));
  }, []);

  const handleClearBrowserNetwork = useCallback(() => {
    setState((prev) => clearBrowserNetworkEvents(prev));
  }, []);

  const handleBrowserViewport = useCallback(async (params: BrowserViewportParams) => {
    const client = rpcRef.current;
    if (!client) return;
    try {
      const status = await client.browserViewport(params);
      setState((prev) => applyBrowserStatus(prev, status));
    } catch (err) {
      setState((prev) => ({
        ...prev,
        errorBanner: err instanceof Error ? err.message : String(err),
      }));
    }
  }, []);

  const handleBrowserPickElement = useCallback(
    async (x: number, y: number): Promise<BrowserPickElementResult | null> => {
      const client = rpcRef.current;
      if (!client) return null;
      try {
        return await client.browserPickElement(x, y);
      } catch (err) {
        setState((prev) => ({
          ...prev,
          errorBanner: err instanceof Error ? err.message : String(err),
        }));
        return null;
      }
    },
    [],
  );

  const handleInsertIntoChat = useCallback((snippet: string) => {
    const applyToComposer = () => {
      const el = document.querySelector<HTMLTextAreaElement>("textarea.chat-textarea");
      if (!el) return;
      const existing = el.value;
      const separator =
        existing.length === 0 ? "" : existing.endsWith("\n") || existing.endsWith(" ") ? "" : "\n";
      const nextValue = `${existing}${separator}${snippet}`;
      const descriptor = Object.getOwnPropertyDescriptor(
        window.HTMLTextAreaElement.prototype,
        "value",
      );
      if (descriptor?.set) {
        descriptor.set.call(el, nextValue);
      } else {
        el.value = nextValue;
      }
      el.dispatchEvent(new Event("input", { bubbles: true }));
      el.focus();
      el.setSelectionRange(nextValue.length, nextValue.length);
    };

    setState((prev) =>
      prev.rightDrawerMaximized ? { ...prev, rightDrawerMaximized: false } : prev,
    );
    window.setTimeout(applyToComposer, 0);
  }, []);

  const handleListCheckpoints = useCallback(
    async (sessionId: string): Promise<TurnCheckpointSummary[]> => {
      const client = rpcRef.current;
      if (!client) return [];
      const res = await client.checkpointList(sessionId);
      return res.checkpoints ?? [];
    },
    [],
  );

  const handleLoadCheckpointDiff = useCallback(
    async (sessionId: string, checkpointId: string): Promise<CheckpointDiffEntry[]> => {
      const client = rpcRef.current;
      if (!client) return [];
      const res = await client.checkpointDiff(sessionId, checkpointId);
      return res.diffs ?? [];
    },
    [],
  );

  const handleRestoreCheckpoint = useCallback(
    async (sessionId: string, checkpointId: string): Promise<CheckpointRestoreResult> => {
      const client = rpcRef.current;
      if (!client) {
        throw new Error("Not connected to daemon");
      }
      const res = await client.checkpointRestore(sessionId, checkpointId);
      const root = activeProjectRootRef.current;
      if (root) {
        void refreshFileTree(root, epochRef.current);
      }
      setPreviewRevision((v) => v + 1);
      return res;
    },
    [refreshFileTree],
  );

  const handleToggleBrowserDrawer = useCallback(() => {
    setState((prev) => {
      if (prev.rightDrawerOpen && prev.rightDrawerTab === "browser") {
        return closeRightDrawer(prev);
      }
      return openRightDrawer(prev, "browser");
    });
  }, []);

  const handleToggleHistoryDrawer = useCallback(() => {
    setState((prev) => {
      if (prev.rightDrawerOpen && prev.rightDrawerTab === "history") {
        return closeRightDrawer(prev);
      }
      return openRightDrawer(prev, "history");
    });
  }, []);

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
    (s) => s.id === state.activeSessionId || s.status.toLowerCase() === "active" || s.status.toLowerCase() === "running",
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
        {/* Left Collapsible Sidebar (~244px) */}
        {!state.leftPanelCollapsed && (
          <aside className="left-sidebar" aria-label="Workspace navigation and sessions">
            {/* Top Mini-Toolbar */}
            <div className="sidebar-top">
              <div className="sidebar-brand-row">
                <div className="brand-chip">
                  <span className="brand-mark-dot" aria-hidden="true" />
                  <span>FERO</span>
                </div>
                <button
                  type="button"
                  className="icon-btn"
                  title="Collapse sidebar"
                  aria-label="Collapse sidebar"
                  onClick={() =>
                    setState((prev) => ({ ...prev, leftPanelCollapsed: true }))
                  }
                >
                  <PanelLeftClose size={14} strokeWidth={1.7} />
                </button>
              </div>

              {/* Project Switcher Dropdown */}
              <div className="project-dropdown-wrap" ref={projectPopRef} style={{ width: "100%" }}>
                <button
                  type="button"
                  className="sidebar-project-btn"
                  aria-haspopup="menu"
                  aria-expanded={projectMenuOpen}
                  onClick={() => setProjectMenuOpen((v) => !v)}
                >
                  <span
                    className={`status-dot ${
                      state.connectionState === "connected" ? "online" : "offline"
                    }`}
                  />
                  <span className="sidebar-project-name">
                    {state.activeProject ? state.activeProject.name : "Select project"}
                  </span>
                  <ChevronDown size={13} strokeWidth={1.7} style={{ flexShrink: 0 }} />
                </button>

                {projectMenuOpen && (
                  <div className="project-popover" role="menu" style={{ width: 280 }}>
                    <div
                      style={{
                        maxHeight: 220,
                        overflowY: "auto",
                        display: "flex",
                        flexDirection: "column",
                        gap: 2,
                      }}
                    >
                      {state.projects.length === 0 ? (
                        <div style={{ padding: "8px", fontSize: 12, color: "var(--text-muted)" }}>
                          No projects added yet.
                        </div>
                      ) : (
                        state.projects.map((proj) => {
                          const isActive = state.activeProject?.id === proj.id;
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
                                style={{
                                  flex: 1,
                                  color: isActive ? "var(--accent-cyan)" : undefined,
                                }}
                                onClick={() => {
                                  setProjectMenuOpen(false);
                                  void selectProject(proj);
                                }}
                              >
                                <span
                                  className={`status-dot ${
                                    proj.daemon_running ? "online" : "offline"
                                  }`}
                                />
                                <div style={{ minWidth: 0, overflow: "hidden" }}>
                                  <div style={{ fontWeight: 500, fontSize: 12 }}>{proj.name}</div>
                                  <div
                                    className="mono"
                                    style={{
                                      fontSize: 10,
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
                                onClick={() => void tauriBridge.openPathInOs(proj.root_path)}
                              >
                                <FolderOpen size={12} />
                              </button>
                              <button
                                type="button"
                                className="icon-btn"
                                title="Remove project"
                                aria-label={`Remove ${proj.name}`}
                                onClick={() => void handleRemoveProject(proj.id)}
                              >
                                <Trash2 size={12} />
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
                          fontSize: 11,
                          color: "var(--text-secondary)",
                          cursor: "pointer",
                        }}
                      >
                        <input
                          type="checkbox"
                          checked={seedSkills}
                          onChange={(e) => setSeedSkills(e.target.checked)}
                        />
                        Seed skills (.fero/skills)
                      </label>
                      <div style={{ display: "flex", gap: 6 }}>
                        <button
                          type="button"
                          className="btn btn-primary"
                          style={{ flex: 1 }}
                          onClick={() => {
                            setProjectMenuOpen(false);
                            void handleAddProject(seedSkills);
                          }}
                        >
                          <FolderPlus size={12} />
                          Add Folder...
                        </button>
                        {state.activeProject && (
                          <button
                            type="button"
                            className="btn"
                            title="Open active folder in Explorer"
                            onClick={() => {
                              setProjectMenuOpen(false);
                              if (state.activeProject) {
                                void tauriBridge.openPathInOs(state.activeProject.root_path);
                              }
                            }}
                          >
                            <FolderOpen size={12} />
                          </button>
                        )}
                      </div>
                    </div>
                  </div>
                )}
              </div>

              {/* Session Search Filter */}
              <div className="sidebar-search-wrap">
                <Search size={12} style={{ color: "var(--text-muted)", flexShrink: 0 }} />
                <input
                  type="text"
                  className="sidebar-search-input"
                  value={sessionSearch}
                  onChange={(e) => setSessionSearch(e.target.value)}
                  placeholder="Filter sessions..."
                  aria-label="Filter sessions"
                />
              </div>
            </div>

            {/* Primary Navigation Links */}
            <nav className="sidebar-nav" aria-label="Primary actions">
              <button
                type="button"
                className="sidebar-nav-item primary"
                disabled={state.connectionState !== "connected"}
                onClick={() => void handleNewSession()}
              >
                <Plus size={13} strokeWidth={2} />
                <span>New Conversation</span>
              </button>

              <button
                type="button"
                className={`sidebar-nav-item ${
                  state.activeModalView === "automations" ? "active" : ""
                }`}
                onClick={() => openModal("automations")}
              >
                <Zap size={13} strokeWidth={1.7} />
                <span>Automations</span>
                {state.automations.length > 0 && (
                  <span className="sidebar-count mono">{state.automations.length}</span>
                )}
              </button>

              <button
                type="button"
                className={`sidebar-nav-item ${
                  state.activeModalView === "capabilities" ? "active" : ""
                }`}
                onClick={() => openModal("capabilities")}
              >
                <Puzzle size={13} strokeWidth={1.7} />
                <span>Capabilities &amp; MCP</span>
                {state.capabilities.length > 0 && (
                  <span className="sidebar-count mono">{state.capabilities.length}</span>
                )}
              </button>

              <button
                type="button"
                className={`sidebar-nav-item ${
                  state.rightDrawerOpen && state.rightDrawerTab === "swarm" ? "active" : ""
                }`}
                onClick={() => setState((prev) => openRightDrawer(prev, "swarm"))}
              >
                <GitBranch size={13} strokeWidth={1.7} />
                <span>Swarm &amp; Agents</span>
                {runningSubagentsCount > 0 && (
                  <span className="topbar-count-badge mono">{runningSubagentsCount}</span>
                )}
              </button>

              <button
                type="button"
                className={`sidebar-nav-item ${
                  state.rightDrawerOpen && state.rightDrawerTab === "browser" ? "active" : ""
                }`}
                onClick={handleToggleBrowserDrawer}
              >
                <Globe size={13} strokeWidth={1.7} />
                <span>Browser Sandbox</span>
                {state.browser.active && (
                  <span
                    aria-label={
                      state.browser.pausedByUser
                        ? "Senin Kontrolünde"
                        : "AI Kontrolünde"
                    }
                    style={{
                      marginLeft: "auto",
                      width: 7,
                      height: 7,
                      borderRadius: "50%",
                      backgroundColor: state.browser.pausedByUser
                        ? "var(--amber)"
                        : "#3b82f6",
                      boxShadow: state.browser.pausedByUser
                        ? "0 0 6px rgba(245, 158, 11, 0.65)"
                        : "0 0 6px rgba(59, 130, 246, 0.7)",
                    }}
                  />
                )}
              </button>

              <button
                type="button"
                className={`sidebar-nav-item ${
                  state.rightDrawerOpen && state.rightDrawerTab === "history" ? "active" : ""
                }`}
                onClick={handleToggleHistoryDrawer}
              >
                <History size={13} strokeWidth={1.7} />
                <span>Zaman Makinesi</span>
              </button>

              <button
                type="button"
                className={`sidebar-nav-item ${
                  state.activeModalView === "logs" ? "active" : ""
                }`}
                onClick={() => openModal("logs")}
              >
                <Stethoscope size={13} strokeWidth={1.7} />
                <span>Logs &amp; Doctor</span>
              </button>
            </nav>

            {/* Real Active / Idle Session List */}
            <div className="sidebar-sessions" aria-label="Sessions list">
              {activeSessions.length > 0 && (
                <div className="sidebar-section">
                  <div className="sidebar-section-label">Active</div>
                  {activeSessions.map((sess) => {
                    const isCurrent = sess.id === state.activeSessionId;
                    return (
                      <button
                        key={sess.id}
                        type="button"
                        className={`sidebar-session-row ${isCurrent ? "active" : ""}`}
                        onClick={() => void handleSelectSession(sess.id)}
                      >
                        <span
                          className={`status-dot ${isCurrent ? "online" : "offline"}`}
                        />
                        <span className="sidebar-session-id mono">
                          {sess.id.slice(0, 12)}
                        </span>
                        <span className="sidebar-session-time mono">
                          {formatRelativeTime(sess.updated_at)}
                        </span>
                      </button>
                    );
                  })}
                </div>
              )}

              {idleSessions.length > 0 && (
                <div className="sidebar-section">
                  <div className="sidebar-section-label">Idle</div>
                  {idleSessions.map((sess) => (
                    <button
                      key={sess.id}
                      type="button"
                      className="sidebar-session-row"
                      onClick={() => void handleSelectSession(sess.id)}
                    >
                      <span className="status-dot offline" />
                      <span className="sidebar-session-id mono">
                        {sess.id.slice(0, 12)}
                      </span>
                      <span className="sidebar-session-time mono">
                        {formatRelativeTime(sess.updated_at)}
                      </span>
                    </button>
                  ))}
                </div>
              )}

              {filteredSessions.length === 0 && (
                <div style={{ padding: "12px 10px", fontSize: 11.5, color: "var(--text-muted)" }}>
                  {state.connectionState === "connected"
                    ? "No sessions yet."
                    : "Connect a project to view sessions."}
                </div>
              )}
            </div>

            {/* Pinned Bottom Footer: Settings + Daemon & Brain Status */}
            <div className="sidebar-footer">
              <button
                type="button"
                className={`sidebar-nav-item ${
                  state.activeModalView === "settings" ? "active" : ""
                }`}
                onClick={() => openModal("settings")}
              >
                <Settings size={13} strokeWidth={1.7} />
                <span>Settings</span>
              </button>

              <div className="sidebar-status-strip mono">
                <span className="sidebar-status-item">
                  <span
                    className={`status-dot ${
                      state.connectionState === "connected" ? "online" : "offline"
                    }`}
                  />
                  {state.connectionState === "connected" ? (
                    "Daemon"
                  ) : (
                    <button
                      type="button"
                      style={{ color: "var(--amber)", fontSize: 10.5 }}
                      disabled={!state.activeProject}
                      onClick={() => {
                        if (state.activeProject) void selectProject(state.activeProject);
                      }}
                    >
                      Reconnect
                    </button>
                  )}
                </span>

                <button
                  type="button"
                  className="sidebar-status-item"
                  title={
                    state.brainMemory.connected
                      ? `Brain Memory active (${state.brainMemory.server_id ?? "mcp"})`
                      : "Brain Memory offline"
                  }
                  onClick={() => openModal("capabilities")}
                >
                  <Brain
                    size={11}
                    style={{
                      color: state.brainMemory.connected
                        ? "var(--emerald)"
                        : "var(--text-muted)",
                    }}
                  />
                  <span>Brain: {state.brainMemory.connected ? "Active" : "Offline"}</span>
                </button>
              </div>
            </div>
          </aside>
        )}

        {/* Center Primary Conversation Stage */}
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
              void handleCompact();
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
            onSendPrompt={(prompt) => void handleSendPrompt(prompt)}
            onCancel={() => void handleCancel()}
            onCycleProfile={handleCycleProfile}
            onChangeThinkLevel={(lvl) => void handleChangeThinkLevel(lvl)}
            onSelectModel={handleSelectModel}
            onOpenModelsModal={() => setModelsModalOpen(true)}
            onRespondApproval={(id, opts) => void handleRespondApproval(id, opts)}
            onRespondAnswer={(id, ans) => void handleRespondAnswer(id, ans)}
            onOpenFileInCode={(path) => void handleOpenFileInDrawer(path)}
            onOpenTerminalTask={handleOpenTerminalTask}
            onOpenReviewDrawer={() =>
              setState((prev) => openRightDrawer(prev, "review"))
            }
            onOpenCapabilities={() => openModal("capabilities")}
            onInspectSubagent={(agentId) => void handleInspectSubagent(agentId)}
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
            onVoicePttStart={() => void handleVoicePttStart()}
            onVoicePttStop={() => void handleVoicePttStop()}
            onVoiceHandsFreeToggle={() => void handleVoiceHandsFreeToggle()}
            onVoiceStopSpeaking={() => handleVoiceStopSpeaking("user_stop")}
            onVoiceOrbClick={handleVoiceOrbClick}
            onVoiceToggleMute={handleVoiceToggleMute}
            onVoiceInterrupt={() => handleVoiceInterrupt("user_stop", true)}
            onVoiceToggleKeyboard={() => setVoiceKeyboardExpanded((v) => !v)}
            onVoiceToggleFocus={() => setVoiceOrbFocused((v) => !v)}
            onVoiceExitMode={handleVoiceExitMode}
          />
        )}

        {/* On-Demand Collapsible Right Workbench Drawer (CLOSED by default) */}
        {state.rightDrawerOpen && (
          <section
            className={`right-drawer ${state.rightDrawerMaximized ? "maximized" : ""}`}
            style={drawerStyle}
            aria-label="Workbench drawer"
          >
            {!state.rightDrawerMaximized && (
              <div
                className="drawer-resize-handle"
                role="separator"
                aria-orientation="vertical"
                aria-label="Resize workbench drawer"
                onMouseDown={handleStartResize}
              />
            )}

            <div className="drawer-header">
              <div className="drawer-tabs" role="tablist" aria-label="Workbench drawer tabs">
                {DRAWER_TABS.map((t) => {
                  const Icon = t.icon;
                  const active = state.rightDrawerTab === t.id;
                  return (
                    <button
                      key={t.id}
                      type="button"
                      role="tab"
                      aria-selected={active}
                      className={`drawer-tab-btn ${active ? "active" : ""}`}
                      onClick={() => {
                        setState((prev) => openRightDrawer(prev, t.id));
                        if (t.id === "terminal") {
                          void handleRefreshTerminalTasks();
                        }
                      }}
                    >
                      <Icon size={12} strokeWidth={1.7} />
                      <span>{t.label}</span>
                      {t.id === "terminal" &&
                        state.terminalTasks.some((task) => task.status === "running") && (
                          <span className="drawer-tab-dot" />
                        )}
                      {t.id === "browser" && state.browser.active && (
                        <span
                          aria-hidden="true"
                          style={{
                            width: 6,
                            height: 6,
                            borderRadius: "50%",
                            backgroundColor: state.browser.pausedByUser
                              ? "var(--amber)"
                              : "#3b82f6",
                            boxShadow: state.browser.pausedByUser
                              ? "0 0 5px rgba(245, 158, 11, 0.65)"
                              : "0 0 5px rgba(59, 130, 246, 0.7)",
                          }}
                        />
                      )}
                    </button>
                  );
                })}
              </div>

              <div className="drawer-actions">
                {state.rightDrawerTab === "code" && (
                  <button
                    type="button"
                    className={`icon-btn ${codeExplorerOpen ? "active" : ""}`}
                    title={codeExplorerOpen ? "Hide file tree" : "Show file tree"}
                    aria-label="Toggle file tree"
                    onClick={() => setCodeExplorerOpen((v) => !v)}
                  >
                    <FileCode2 size={13} />
                  </button>
                )}

                <button
                  type="button"
                  className="icon-btn"
                  title={state.rightDrawerMaximized ? "Restore drawer" : "Maximize drawer"}
                  aria-label={state.rightDrawerMaximized ? "Restore drawer" : "Maximize drawer"}
                  onClick={() =>
                    setState((prev) => ({
                      ...prev,
                      rightDrawerMaximized: !prev.rightDrawerMaximized,
                    }))
                  }
                >
                  {state.rightDrawerMaximized ? (
                    <Minimize2 size={13} />
                  ) : (
                    <Maximize2 size={13} />
                  )}
                </button>

                <button
                  type="button"
                  className="icon-btn"
                  title="Close drawer"
                  aria-label="Close workbench drawer"
                  onClick={() => setState((prev) => closeRightDrawer(prev))}
                >
                  <X size={14} />
                </button>
              </div>
            </div>

            <div className="drawer-body">
              {state.rightDrawerTab === "terminal" && (
                <TerminalTasksPanel
                  tasks={state.terminalTasks}
                  selectedTaskId={state.selectedTerminalTaskId}
                  outputs={state.terminalOutputs}
                  connected={state.connectionState === "connected"}
                  onSelectTask={(id) => void handleSelectTerminalTask(id)}
                  onStopTask={handleStopTerminalTask}
                  onRefreshTasks={handleRefreshTerminalTasks}
                />
              )}

              {state.rightDrawerTab === "browser" && (
                <BrowserSandboxPanel
                  browser={state.browser}
                  connected={state.connectionState === "connected"}
                  onOpen={handleBrowserOpen}
                  onNavigate={handleBrowserNavigate}
                  onPause={handleBrowserPause}
                  onMouseInput={handleBrowserMouseInput}
                  onKeyInput={handleBrowserKeyInput}
                  onClose={handleBrowserClose}
                  onClearConsole={handleClearBrowserConsole}
                  onClearNetwork={handleClearBrowserNetwork}
                  onViewport={handleBrowserViewport}
                  onPickElement={handleBrowserPickElement}
                  onInsertIntoChat={handleInsertIntoChat}
                />
              )}

              {state.rightDrawerTab === "history" && (
                <TimeMachinePanel
                  sessionId={state.activeSessionId}
                  connected={state.connectionState === "connected"}
                  onListCheckpoints={handleListCheckpoints}
                  onLoadDiff={handleLoadCheckpointDiff}
                  onRestoreCheckpoint={handleRestoreCheckpoint}
                />
              )}

              {state.rightDrawerTab === "review" && (
                <CenterCanvas
                  centerMode="diff"
                  projectName={state.activeProject?.name ?? null}
                  fileTree={state.fileTree}
                  openFile={state.openFile}
                  liveCodeStream={state.liveCodeStream}
                  followAiEdits={state.followAiEdits}
                  snapshots={state.snapshots}
                  previewRevision={previewRevision}
                  onToggleFollowAiEdits={() =>
                    handleSetUiPrefs({ followAiEdits: !state.uiPrefs.followAiEdits })
                  }
                  onChangeFileContent={(content) =>
                    setState((prev) =>
                      prev.openFile
                        ? { ...prev, openFile: { ...prev.openFile, content } }
                        : prev,
                    )
                  }
                  onSaveFile={handleSaveOpenFile}
                  onSelectFile={(path) => void handleOpenFileInDrawer(path)}
                  onLoadAstSymbols={async (path) => {
                    if (!rpcRef.current) return [];
                    const res = await rpcRef.current.call<{
                      value?: { symbols?: AstSymbolEntry[] };
                    }>("ast.map", { path, max_symbols: 120 });
                    return res.value?.symbols ?? [];
                  }}
                  onBuildHtmlPreview={async (relativeHtmlPath) => {
                    if (!state.activeProject) return "";
                    return tauriBridge.buildHtmlPreviewBundle(
                      state.activeProject.root_path,
                      relativeHtmlPath,
                    );
                  }}
                  onOpenExternal={(pathOrUrl) => void tauriBridge.openPathInOs(pathOrUrl)}
                  onCreateSnapshot={async (label) => {
                    if (!rpcRef.current || !state.activeSessionId) return;
                    try {
                      await rpcRef.current.call("session.snapshot", {
                        session_id: state.activeSessionId,
                        label,
                        reason: "manual_gui_snapshot",
                      });
                      const snaps = await rpcRef.current.call<{ snapshots: SnapshotItem[] }>(
                        "session.snapshots",
                        { session_id: state.activeSessionId },
                      );
                      setState((prev) => ({ ...prev, snapshots: snaps.snapshots ?? [] }));
                    } catch (err) {
                      setState((prev) => ({
                        ...prev,
                        errorBanner: err instanceof Error ? err.message : String(err),
                      }));
                    }
                  }}
                  onLoadSnapshotDiff={async (snapshotId) => {
                    if (!rpcRef.current || !state.activeSessionId) return null;
                    return rpcRef.current.call<SnapshotDiffResponse>("session.snapshot_diff", {
                      session_id: state.activeSessionId,
                      snapshot_id: snapshotId,
                    });
                  }}
                  onRollbackSnapshot={async (snapshotId) => {
                    if (!rpcRef.current || !state.activeSessionId || !state.activeProject) return;
                    await rpcRef.current.call("session.rollback", {
                      session_id: state.activeSessionId,
                      snapshot_id: snapshotId,
                    });
                    await refreshFileTree(state.activeProject.root_path, epochRef.current);
                    setPreviewRevision((v) => v + 1);
                  }}
                />
              )}

              {state.rightDrawerTab === "code" && (
                <div className="drawer-code-split">
                  {codeExplorerOpen && (
                    <div className="drawer-file-tree">
                      <FileExplorer
                        projectName={state.activeProject?.name ?? null}
                        nodes={state.fileTree}
                        activeFilePath={state.openFile?.path ?? null}
                        onSelectFile={(path) => void handleOpenFileInDrawer(path)}
                        onRefresh={() => {
                          if (state.activeProject) {
                            void refreshFileTree(
                              state.activeProject.root_path,
                              epochRef.current,
                            );
                          }
                        }}
                      />
                    </div>
                  )}
                  <div style={{ flex: 1, minWidth: 0, display: "flex", flexDirection: "column" }}>
                    <CenterCanvas
                      centerMode="code"
                      projectName={state.activeProject?.name ?? null}
                      fileTree={state.fileTree}
                      openFile={state.openFile}
                      liveCodeStream={state.liveCodeStream}
                      followAiEdits={state.followAiEdits}
                      snapshots={state.snapshots}
                      previewRevision={previewRevision}
                      onToggleFollowAiEdits={() =>
                        handleSetUiPrefs({ followAiEdits: !state.uiPrefs.followAiEdits })
                      }
                      onChangeFileContent={(content) =>
                        setState((prev) =>
                          prev.openFile
                            ? { ...prev, openFile: { ...prev.openFile, content } }
                            : prev,
                        )
                      }
                      onSaveFile={handleSaveOpenFile}
                      onSelectFile={(path) => void handleOpenFileInDrawer(path)}
                      onLoadAstSymbols={async (path) => {
                        if (!rpcRef.current) return [];
                        const res = await rpcRef.current.call<{
                          value?: { symbols?: AstSymbolEntry[] };
                        }>("ast.map", { path, max_symbols: 120 });
                        return res.value?.symbols ?? [];
                      }}
                      onBuildHtmlPreview={async (relativeHtmlPath) => {
                        if (!state.activeProject) return "";
                        return tauriBridge.buildHtmlPreviewBundle(
                          state.activeProject.root_path,
                          relativeHtmlPath,
                        );
                      }}
                      onOpenExternal={(pathOrUrl) => void tauriBridge.openPathInOs(pathOrUrl)}
                      onLoadSnapshotDiff={async () => null}
                      onRollbackSnapshot={async () => {}}
                    />
                  </div>
                </div>
              )}

              {state.rightDrawerTab === "preview" && (
                <CenterCanvas
                  centerMode="preview"
                  projectName={state.activeProject?.name ?? null}
                  fileTree={state.fileTree}
                  openFile={state.openFile}
                  liveCodeStream={state.liveCodeStream}
                  followAiEdits={state.followAiEdits}
                  snapshots={state.snapshots}
                  previewRevision={previewRevision}
                  onToggleFollowAiEdits={() =>
                    handleSetUiPrefs({ followAiEdits: !state.uiPrefs.followAiEdits })
                  }
                  onChangeFileContent={() => {}}
                  onSaveFile={async () => {}}
                  onSelectFile={(path) => void handleOpenFileInDrawer(path)}
                  onLoadAstSymbols={async () => []}
                  onBuildHtmlPreview={async (relativeHtmlPath) => {
                    if (!state.activeProject) return "";
                    return tauriBridge.buildHtmlPreviewBundle(
                      state.activeProject.root_path,
                      relativeHtmlPath,
                    );
                  }}
                  onOpenExternal={(pathOrUrl) => void tauriBridge.openPathInOs(pathOrUrl)}
                  onLoadSnapshotDiff={async () => null}
                  onRollbackSnapshot={async () => {}}
                />
              )}

              {state.rightDrawerTab === "swarm" && (
                <SwarmWorktreeView
                  swarmTasks={state.swarmTasks}
                  worktrees={state.worktrees}
                  blackboardFeed={state.blackboardFeed}
                  swarmConfig={state.swarmConfig}
                  modelPool={state.modelPool}
                  agentProfiles={state.agentProfiles}
                  capabilities={state.capabilities}
                  subagentRuns={state.subagentRuns}
                  subagentLive={state.subagentLive}
                  selectedSubagentId={state.selectedSubagentId}
                  subagentInspect={state.subagentInspect}
                  requestedSubTab={requestedSwarmTab}
                  onRefresh={() => void handleRefreshSwarm()}
                  onUpdateSwarmConfig={handleUpdateSwarmConfig}
                  onResetModelBreaker={handleResetModelBreaker}
                  onUpsertAgentProfile={handleUpsertAgentProfile}
                  onDeleteAgentProfile={handleDeleteAgentProfile}
                  onInspectSubagent={handleInspectSubagent}
                  onSteerSubagent={handleSteerSubagent}
                  onReassignSubagent={handleReassignSubagent}
                  onResumeSubagent={handleResumeSubagent}
                  onCancelSubagent={handleCancelSubagent}
                  onMergeSubagent={handleMergeSubagent}
                  onSpawnSubagent={async (name, prompt, isolateWorktree, role) => {
                    if (!rpcRef.current || !state.activeSessionId) return;
                    try {
                      await rpcRef.current.call("swarm.spawn", {
                        session_id: state.activeSessionId,
                        tasks: [
                          {
                            name,
                            prompt,
                            isolate_worktree: isolateWorktree,
                            ...(role ? { role } : {}),
                          },
                        ],
                        auto_merge: false,
                      });
                      await handleRefreshSwarm();
                    } catch (err) {
                      setState((prev) => ({
                        ...prev,
                        errorBanner: err instanceof Error ? err.message : String(err),
                      }));
                    }
                  }}
                  onDiffWorktree={async (taskId) => {
                    if (!rpcRef.current) return "";
                    const res = await rpcRef.current.call<{ diff: string }>("worktree.diff", {
                      task_id: taskId,
                    });
                    return res.diff;
                  }}
                  onMergeWorktree={async (taskId) => {
                    if (!rpcRef.current) return;
                    await rpcRef.current.call("worktree.merge", { task_id: taskId });
                    await handleRefreshSwarm();
                  }}
                  onCleanupWorktree={async (taskId) => {
                    if (!rpcRef.current) return;
                    await rpcRef.current.call("worktree.cleanup", { task_id: taskId });
                    await handleRefreshSwarm();
                  }}
                />
              )}
            </div>
          </section>
        )}
      </div>

      {/* Overlay / Modal Views (Settings, Automations, Capabilities & MCP, Logs & Doctor) */}
      {state.activeModalView && (
        <div
          className="modal-overlay"
          role="dialog"
          aria-modal="true"
          aria-label={modalTitle}
          onMouseDown={(e) => {
            if (e.target === e.currentTarget) {
              openModal(null);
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
                    onClick={() => void handleRefreshFullConfig()}
                  >
                    <RefreshCw size={13} />
                  </button>
                )}
                <button
                  type="button"
                  className="icon-btn"
                  aria-label="Close modal"
                  onClick={() => openModal(null)}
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
                  onRefreshConfig={handleRefreshFullConfig}
                  onUpdateConfig={handleUpdateFullConfig}
                  onTestVoice={async (kind, text) => {
                    if (!rpcRef.current) {
                      return { ok: false, detail: "Daemon bağlı değil." };
                    }
                    return rpcRef.current.voiceTest({ kind, text });
                  }}
                  onAddPermissionRule={handleAddPermissionRule}
                  onDeletePermissionRule={handleDeletePermissionRule}
                  onRunDoctor={handleRunDoctor}
                  onSetUiPrefs={handleSetUiPrefs}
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
                  onOpenCapabilities={() => openModal("capabilities")}
                  onOpenAutomations={() => openModal("automations")}
                  onReindexCapabilities={handleReindexCapabilities}
                  onRefreshMcp={handleRefreshMcp}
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
                  onCallMcpTool={handleCallMcpTool}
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
                  onRefreshMcp={handleRefreshMcp}
                  onReindex={handleReindexCapabilities}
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
                  onFetchLogs={handleFetchLogs}
                  onExportLogs={handleExportLogs}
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
          handleUpdateSwarmConfig({ multi_provider_routing: enabled })
        }
        onClose={() => setModelsModalOpen(false)}
        onUpsertProvider={handleUpsertProvider}
        onDeleteProvider={handleDeleteProvider}
        onTestProvider={handleTestProvider}
        onDiscoverModels={handleDiscoverModels}
        onToggleProviderModel={handleToggleProviderModel}
        onSelectModel={handleSelectModel}
      />
    </div>
  );
}
