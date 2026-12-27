//! Daemon WebSocket lifecycle, state hydration, and Tauri interaction/window event listeners.

import { useCallback, useEffect, type Dispatch, type MutableRefObject, type SetStateAction } from "react";
import { invoke } from "@tauri-apps/api/core";
import type {
  AutomationStatusEntry,
  CapabilityDescriptor,
  DaemonEvent,
  DaemonHealth,
  EventEnvelope,
  InputRequest,
  McpStatusResponse,
  ModelListResponse,
  ProjectEntry,
  ProviderListResponse,
  SessionSummary,
  SnapshotItem,
  SwarmTaskStatus,
  WorktreeInfo,
} from "../lib/protocol";
import { FeroRpcClient, type InteractionEvent, type VoiceEvent } from "../lib/rpcClient";
import type { BrowserSpeechRecognizer, BrowserSpeechSynthesizer, VoiceAudioQueuePlayer, VoiceMicController } from "../lib/voiceAudio";
import type { OrbMicBands } from "../components/FeroOrb";
import * as tauriBridge from "../lib/tauriBridge";
import {
  applyBrowserStatus,
  applyDaemonEventForEpoch,
  applyFullConfig,
  applyHistoryEnvelope,
  applyInteractionStatus,
  applyModelListResponse,
  applyPermissionRules,
  applyTerminalTasks,
  applyVoiceStatus,
  beginProjectSwitch,
  createDefaultBrainMemoryStatus,
  mergeProjectList,
  refreshFullConfig,
  refreshSwarmState,
  refreshTerminalTasks,
  setVoiceError,
  setVoicePhase,
  setVoiceVadLevel,
  type FeroWorkbenchState,
} from "../store/useFeroStore";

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

export interface UseTauriEventsParams {
  rpcRef: MutableRefObject<FeroRpcClient | null>;
  epochRef: MutableRefObject<number>;
  activeProjectRootRef: MutableRefObject<string | null>;
  activeSessionIdRef: MutableRefObject<string | null>;
  voiceStateRef: MutableRefObject<FeroWorkbenchState["voice"]>;
  voiceSynthRef: MutableRefObject<BrowserSpeechSynthesizer | null>;
  voiceMicRef: MutableRefObject<VoiceMicController | null>;
  voiceSpeechRecRef: MutableRefObject<BrowserSpeechRecognizer | null>;
  voicePlayerRef: MutableRefObject<VoiceAudioQueuePlayer | null>;
  pttHoldActiveRef: MutableRefObject<boolean>;
  setHandsFreeActive: Dispatch<SetStateAction<boolean>>;
  setVoiceMicBands: Dispatch<SetStateAction<OrbMicBands>>;
  activeSessionId: string | null;
  activeProjectRoot: string | null;
  connectionState: FeroWorkbenchState["connectionState"];
  activeWsUrl: string | null;
  setActiveWsUrl: Dispatch<SetStateAction<string | null>>;
  setState: Dispatch<SetStateAction<FeroWorkbenchState>>;
  setPreviewRevision: Dispatch<SetStateAction<number>>;
  interactionEnabled: boolean;
}

export function useTauriEvents({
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
  activeSessionId,
  activeProjectRoot,
  connectionState,
  activeWsUrl,
  setActiveWsUrl,
  setState,
  setPreviewRevision,
  interactionEnabled,
}: UseTauriEventsParams) {
  useEffect(() => {
    activeProjectRootRef.current = activeProjectRoot;
    activeSessionIdRef.current = activeSessionId;
  }, [activeProjectRoot, activeSessionId, activeProjectRootRef, activeSessionIdRef]);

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
  useEffect(() => {
    if (!tauriBridge.isTauriRuntime()) return;
    if (
      interactionEnabled &&
      connectionState === "connected" &&
      activeWsUrl
    ) {
      void invoke("open_interaction_windows", { wsUrl: activeWsUrl }).catch(
        () => {},
      );
    } else {
      void invoke("close_interaction_windows").catch(() => {});
    }
  }, [interactionEnabled, connectionState, activeWsUrl]);

  // Global keyboard shortcuts for pending PermissionApproval (Y / A / N) when not in an input


  useEffect(() => {
    if (connectionState !== "connected" || !activeProjectRoot) return;
    const timer = setInterval(() => {
      const client = rpcRef.current;
      if (!client) return;
      void client
        .call<{ sessions: SessionSummary[] }>("session.list", { limit: 40 })
        .then((res) => {
          setState((prev) => ({ ...prev, sessions: res.sessions ?? prev.sessions }));
        })
        .catch(() => {});
    }, 8000);
    return () => clearInterval(timer);
  }, [connectionState, activeProjectRoot, rpcRef, setState]);

  return { refreshFileTree, hydrateFromDaemon, selectProject };
}
