//! Auto-reconnecting full-duplex WebSocket JSON-RPC 2.0 + EventBus client.

import type {
  EventEnvelope,
  JsonRpcRequest,
  JsonRpcResponse,
  SessionSummary,
} from "./protocol";

export type ConnectionState = "disconnected" | "connecting" | "connected";

export interface BrowserStateChangedEvent {
  type: "browser_state_changed";
  active: boolean;
  url: string;
  title: string;
  paused_by_user: boolean;
  headless: boolean;
  console_error_count: number;
  network_error_count: number;
}

export interface BrowserFrameEvent {
  type: "browser_frame";
  jpeg_base64: string;
  url: string;
  title: string;
  width: number;
  height: number;
  cursor_x: number;
  cursor_y: number;
  action_label?: string;
}

export interface BrowserConsoleEvent {
  type: "browser_console_event";
  level: string;
  text: string;
  source?: string;
  timestamp_ms: number;
}

export interface BrowserNetworkEvent {
  type: "browser_network_event";
  method: string;
  url: string;
  status?: number;
  failed: boolean;
  error_text?: string;
  timestamp_ms: number;
}

export type BrowserDaemonEvent =
  | BrowserStateChangedEvent
  | BrowserFrameEvent
  | BrowserConsoleEvent
  | BrowserNetworkEvent;

export interface BrowserViewportParams {
  preset?: "desktop" | "tablet" | "mobile";
  width?: number;
  height?: number;
  mobile?: boolean;
}

export interface BrowserPickElementRect {
  x: number;
  y: number;
  width: number;
  height: number;
}

export interface BrowserPickElementResult {
  found: boolean;
  selector?: string;
  tag?: string;
  id?: string;
  classes?: string[];
  text?: string;
  aria_label?: string;
  rect?: BrowserPickElementRect;
  outer_html_excerpt?: string;
}

export interface TurnCheckpointSummary {
  id: string;
  session_id: string;
  turn_index: number;
  label: string;
  created_at: string;
  file_count: number;
}

export interface CheckpointDiffEntry {
  path: string;
  status: "added" | "modified" | "deleted";
  added_lines: number;
  removed_lines: number;
  unified_diff: string;
}

export interface CheckpointRestoreResult {
  checkpoint_id: string;
  restored_files: string[];
  deleted_files: string[];
}

export interface BrowserStatusResponse {
  active: boolean;
  url: string;
  title: string;
  paused_by_user: boolean;
  headless: boolean;
  console_error_count: number;
  network_error_count: number;
  viewport_width: number;
  viewport_height: number;
  binary_path?: string;
}

export interface BrowserNavigateResponse {
  url: string;
  title: string;
  [key: string]: unknown;
}

export interface BrowserMouseInputParams {
  kind: "move" | "down" | "up" | "wheel";
  x: number;
  y: number;
  button?: "left" | "right" | "middle";
  delta_y?: number;
}

export interface BrowserKeyInputParams {
  kind: "down" | "up" | "char" | "combo";
  key?: string;
  text?: string;
  combo?: string;
}

export type VoiceMode =
  | "off"
  | "dictation_only"
  | "push_to_talk"
  | "hands_free";

export type SttProviderKind = "none" | "browser" | "openai_compat";

export type TtsProviderKind =
  | "none"
  | "browser"
  | "edge_tts"
  | "openai_compat";

export interface VoiceSttConfig {
  provider: SttProviderKind;
  base_url: string;
  api_key_env: string;
  model: string;
  domain_vocabulary: string[];
  filter_hallucinations: boolean;
  pre_roll_ms: number;
}

export interface VoiceTtsConfig {
  provider: TtsProviderKind;
  base_url: string;
  api_key_env: string;
  model: string;
  voice: string;
  speed: number;
  format: string;
}

export interface VoiceConfig {
  enabled: boolean;
  mode: VoiceMode;
  language: string;
  auto_send: boolean;
  speak_responses: boolean;
  barge_in: boolean;
  barge_in_min_speech_ms: number;
  barge_in_stop_words: string[];
  vad_silence_ms: number;
  vad_threshold: number;
  read_code_blocks: boolean;
  input_device_id?: string | null;
  stt: VoiceSttConfig;
  tts: VoiceTtsConfig;
}

export interface VoiceStatusSnapshot {
  active: boolean;
  stt_active: boolean;
  tts_active: boolean;
  config: VoiceConfig;
  stt_has_key: boolean;
  tts_has_key: boolean;
}

export interface VoiceTranscribeParams {
  audio_base64: string;
  mime_type: string;
  filename?: string;
  session_id?: string;
  context_hint?: string;
}

export interface VoiceTranscribeResponse {
  text: string;
  language?: string;
  duration_ms?: number;
  ignored?: boolean;
  ignore_reason?: string;
}

export interface VoiceInterruptParams {
  session_id: string;
  reason?: string;
  stop_only?: boolean;
}

export interface VoiceInterruptResponse {
  ok: boolean;
}

export interface VoiceSpeakParams {
  session_id: string;
  text: string;
}

export interface VoiceSpeakResponse {
  sentence_count: number;
}

export interface VoiceCancelParams {
  session_id?: string;
  reason?: string;
}

export interface VoiceCancelResponse {
  ok: boolean;
}

export interface VoiceTestParams {
  kind: "tts" | "stt";
  text?: string;
}

export interface VoiceTestResponse {
  ok: boolean;
  provider?: string;
  voice?: string;
  audio_base64?: string;
  mime_type?: string;
  mode?: string;
  detail?: string;
}

export interface AgentPromptParams {
  session_id: string;
  agent_id: string;
  prompt: string;
  modality?: "text" | "voice";
}

export type VoiceEvent =
  | { type: "voice_speech_started"; session_id: string; turn_id: string }
  | {
      type: "voice_audio_chunk";
      session_id: string;
      turn_id: string;
      sentence_index: number;
      text: string;
      mime_type: string;
      audio_base64: string;
    }
  | {
      type: "voice_speech_ended";
      session_id: string;
      turn_id: string;
      sentence_count: number;
    }
  | { type: "voice_playback_stopped"; session_id: string; reason: string }
  | { type: "voice_config_changed"; config: VoiceConfig }
  | { type: "voice_error"; session_id?: string; stage: string; message: string }
  | { type: "voice_transcript_ignored"; session_id?: string; reason: string }
  | {
      type: "voice_interrupted";
      session_id: string;
      reason: string;
      stop_only: boolean;
    }
  | {
      type: "voice_mic_focus_changed";
      owner_window: string;
    };

export type SessionKind =
  | { kind: "main_workspace" }
  | { kind: "interaction_app" }
  | { kind: "custom_integration"; name: string };

export interface ScopedSessionSummary extends SessionSummary {
  session_kind?: SessionKind;
}

export interface AgentIdentity {
  agent_id: string;
  display_name: string;
  color_hex: string;
  short_role?: string | null;
  state: InteractionState;
  queued?: boolean;
}

export type InteractionMode = "off" | "guide" | "autopilot";

export type InteractionState =
  | "idle"
  | "listening"
  | "inspecting"
  | "guiding"
  | "acting"
  | "awaiting_confirm"
  | "paused_by_user";

export interface InteractionConfig {
  enabled: boolean;
  default_mode: InteractionMode;
  cursor_speed: number;
  prefer_uia_over_vision: boolean;
  rolling_vision_max_frames: number;
  vision_max_width: number;
  vision_jpeg_quality: number;
  confirm_destructive_secs: number;
  max_concurrent_overlay_agents: number;
}

export type InteractionAnnotationKind =
  | "highlight"
  | "circle"
  | "arrow"
  | "callout";

export interface InteractionRect {
  x: number;
  y: number;
  width: number;
  height: number;
}

export interface InteractionStatusResponse {
  enabled: boolean;
  mode: InteractionMode;
  state: InteractionState;
  holder_agent_id?: string | null;
  queued_agents?: string[];
  config?: InteractionConfig;
  roster?: AgentIdentity[];
  tool_count?: number;
}

export type InteractionEvent =
  | {
      type: "interaction_cursor_update";
      agent_id: string;
      agent_label: string;
      display_name?: string;
      accent_color: string;
      color_hex?: string;
      x: number;
      y: number;
      clicking: boolean;
      state: InteractionState;
    }
  | {
      type: "interaction_annotation_upsert";
      id: string;
      agent_id: string;
      display_name?: string;
      kind: InteractionAnnotationKind;
      rect: InteractionRect;
      label?: string;
      accent_color: string;
      color_hex?: string;
      ttl_ms: number;
    }
  | {
      type: "interaction_annotation_clear";
      agent_id?: string;
    }
  | {
      type: "interaction_lease_changed";
      holder_agent_id?: string;
      queued_agents: string[];
    }
  | {
      type: "interaction_roster_updated";
      agents: AgentIdentity[];
    }
  | {
      type: "interaction_confirm_required";
      action_id: string;
      agent_id: string;
      summary: string;
      countdown_secs: number;
    }
  | {
      type: "interaction_emergency_takeover";
      reason: string;
    }
  | {
      type: "interaction_state_changed";
      enabled: boolean;
      mode: InteractionMode;
      state: InteractionState;
    };

interface PendingCall {
  resolve: (value: unknown) => void;
  reject: (err: Error) => void;
  timer: ReturnType<typeof setTimeout>;
}

export type WebSocketFactory = (url: string) => WebSocket;

export function buildRpcRequest(
  id: string,
  method: string,
  params: Record<string, unknown> = {},
): JsonRpcRequest {
  return {
    jsonrpc: "2.0",
    id,
    method,
    params,
  };
}

export function parseIncomingFrame(
  raw: string,
): { kind: "response"; frame: JsonRpcResponse } | { kind: "event"; frame: EventEnvelope } | null {
  try {
    const parsed = JSON.parse(raw) as Record<string, unknown>;
    if ("jsonrpc" in parsed && "id" in parsed) {
      return { kind: "response", frame: parsed as unknown as JsonRpcResponse };
    }
    if ("event" in parsed && "seq" in parsed) {
      return { kind: "event", frame: parsed as unknown as EventEnvelope };
    }
    return null;
  } catch {
    return null;
  }
}

export class FeroRpcClient {
  private ws: WebSocket | null = null;
  private url: string | null = null;
  private seq = 1;
  private pending = new Map<string, PendingCall>();
  private shouldReconnect = false;
  private reconnectTimer: ReturnType<typeof setTimeout> | null = null;
  private onEvent: (env: EventEnvelope) => void;
  private onStateChange: (state: ConnectionState) => void;
  private wsFactory: WebSocketFactory;

  constructor(
    onEvent: (env: EventEnvelope) => void,
    onStateChange: (state: ConnectionState) => void,
    wsFactory: WebSocketFactory = (u) => new WebSocket(u),
  ) {
    this.onEvent = onEvent;
    this.onStateChange = onStateChange;
    this.wsFactory = wsFactory;
  }

  connect(url: string): Promise<void> {
    this.disconnect();
    this.url = url;
    this.shouldReconnect = true;
    return this.openSocket(url);
  }

  private openSocket(url: string): Promise<void> {
    this.onStateChange("connecting");
    return new Promise((resolve, reject) => {
      let settled = false;
      const socket = this.wsFactory(url);
      this.ws = socket;

      socket.onopen = () => {
        settled = true;
        this.onStateChange("connected");
        resolve();
      };

      socket.onmessage = (ev: MessageEvent) => {
        const text = typeof ev.data === "string" ? ev.data : "";
        const parsed = parseIncomingFrame(text);
        if (!parsed) return;

        if (parsed.kind === "response") {
          const key = String(parsed.frame.id);
          const waiter = this.pending.get(key);
          if (waiter) {
            clearTimeout(waiter.timer);
            this.pending.delete(key);
            if (parsed.frame.error) {
              waiter.reject(new Error(parsed.frame.error.message));
            } else {
              waiter.resolve(parsed.frame.result);
            }
          }
        } else {
          this.onEvent(parsed.frame);
        }
      };

      socket.onerror = () => {
        if (!settled) {
          settled = true;
          reject(new Error(`WebSocket connection failed: ${url}`));
        }
      };

      socket.onclose = () => {
        this.failAllPending("WebSocket connection closed");
        this.onStateChange("disconnected");
        if (this.shouldReconnect && this.url === url) {
          this.reconnectTimer = setTimeout(() => {
            if (this.shouldReconnect && this.url === url) {
              void this.openSocket(url).catch(() => {});
            }
          }, 1500);
        }
      };
    });
  }

  disconnect(): void {
    this.shouldReconnect = false;
    if (this.reconnectTimer) {
      clearTimeout(this.reconnectTimer);
      this.reconnectTimer = null;
    }
    this.failAllPending("Disconnected");
    if (this.ws) {
      this.ws.onclose = null;
      this.ws.close();
      this.ws = null;
    }
    this.onStateChange("disconnected");
  }

  call<T = unknown>(
    method: string,
    params: Record<string, unknown> = {},
    timeoutMs = 20_000,
  ): Promise<T> {
    if (!this.ws || this.ws.readyState !== WebSocket.OPEN) {
      return Promise.reject(new Error(`Daemon not connected (cannot call ${method})`));
    }
    const id = `gui-${this.seq++}`;
    const req = buildRpcRequest(id, method, params);

    return new Promise<T>((resolve, reject) => {
      const timer = setTimeout(() => {
        this.pending.delete(id);
        reject(new Error(`RPC timeout for ${method}`));
      }, timeoutMs);

      this.pending.set(id, {
        resolve: (v) => resolve(v as T),
        reject,
        timer,
      });

      try {
        this.ws?.send(JSON.stringify(req));
      } catch (err) {
        clearTimeout(timer);
        this.pending.delete(id);
        reject(err instanceof Error ? err : new Error(String(err)));
      }
    });
  }

  private failAllPending(reason: string): void {
    for (const [, waiter] of this.pending) {
      clearTimeout(waiter.timer);
      waiter.reject(new Error(reason));
    }
    this.pending.clear();
  }

  browserStatus(): Promise<BrowserStatusResponse> {
    return this.call<BrowserStatusResponse>("browser.status", {});
  }

  browserOpen(
    params: { url?: string; headless?: boolean } = {},
  ): Promise<BrowserStatusResponse> {
    return this.call<BrowserStatusResponse>("browser.open", params, 45_000);
  }

  browserNavigate(url: string): Promise<BrowserNavigateResponse> {
    return this.call<BrowserNavigateResponse>("browser.navigate", { url }, 30_000);
  }

  browserPause(paused: boolean): Promise<BrowserStatusResponse> {
    return this.call<BrowserStatusResponse>("browser.pause", { paused });
  }

  browserMouseInput(params: BrowserMouseInputParams): Promise<{ ok: boolean }> {
    return this.call<{ ok: boolean }>(
      "browser.input.mouse",
      params as unknown as Record<string, unknown>,
      10_000,
    );
  }

  browserKeyInput(params: BrowserKeyInputParams): Promise<{ ok: boolean }> {
    return this.call<{ ok: boolean }>(
      "browser.input.key",
      params as unknown as Record<string, unknown>,
      10_000,
    );
  }

  browserClose(): Promise<BrowserStatusResponse> {
    return this.call<BrowserStatusResponse>("browser.close", {});
  }

  browserViewport(params: BrowserViewportParams): Promise<BrowserStatusResponse> {
    return this.call<BrowserStatusResponse>(
      "browser.viewport",
      params as unknown as Record<string, unknown>,
      15_000,
    );
  }

  browserPickElement(x: number, y: number): Promise<BrowserPickElementResult> {
    return this.call<BrowserPickElementResult>(
      "browser.pick_element",
      { x, y },
      15_000,
    );
  }

  checkpointList(
    sessionId: string,
  ): Promise<{ checkpoints: TurnCheckpointSummary[] }> {
    return this.call<{ checkpoints: TurnCheckpointSummary[] }>(
      "checkpoint.list",
      { session_id: sessionId },
      20_000,
    );
  }

  checkpointDiff(
    sessionId: string,
    checkpointId: string,
  ): Promise<{ diffs: CheckpointDiffEntry[] }> {
    return this.call<{ diffs: CheckpointDiffEntry[] }>(
      "checkpoint.diff",
      { session_id: sessionId, checkpoint_id: checkpointId },
      30_000,
    );
  }

  checkpointRestore(
    sessionId: string,
    checkpointId: string,
  ): Promise<CheckpointRestoreResult> {
    return this.call<CheckpointRestoreResult>(
      "checkpoint.restore",
      { session_id: sessionId, checkpoint_id: checkpointId },
      30_000,
    );
  }

  agentPrompt(params: AgentPromptParams): Promise<unknown> {
    return this.call("agent.prompt", params as unknown as Record<string, unknown>);
  }

  voiceStatus(): Promise<VoiceStatusSnapshot> {
    return this.call<VoiceStatusSnapshot>("voice.status", {});
  }

  voiceTranscribe(params: VoiceTranscribeParams): Promise<VoiceTranscribeResponse> {
    return this.call<VoiceTranscribeResponse>(
      "voice.transcribe",
      params as unknown as Record<string, unknown>,
      60_000,
    );
  }

  voiceSpeak(params: VoiceSpeakParams): Promise<VoiceSpeakResponse> {
    return this.call<VoiceSpeakResponse>(
      "voice.speak",
      params as unknown as Record<string, unknown>,
      30_000,
    );
  }

  voiceCancel(params: VoiceCancelParams = {}): Promise<VoiceCancelResponse> {
    return this.call<VoiceCancelResponse>(
      "voice.cancel",
      params as unknown as Record<string, unknown>,
      10_000,
    );
  }

  voiceInterrupt(params: VoiceInterruptParams): Promise<VoiceInterruptResponse> {
    return this.call<VoiceInterruptResponse>(
      "voice.interrupt",
      params as unknown as Record<string, unknown>,
      10_000,
    );
  }

  voiceTest(params: VoiceTestParams): Promise<VoiceTestResponse> {
    return this.call<VoiceTestResponse>(
      "voice.test",
      params as unknown as Record<string, unknown>,
      30_000,
    );
  }

  voiceSetMicOwner(ownerWindow: string): Promise<unknown> {
    return this.call("voice.set_mic_owner", { owner_window: ownerWindow });
  }

  sessionCreate(
    params: { profile?: string; session_kind?: SessionKind } = {},
  ): Promise<{ session_id: string }> {
    return this.call<{ session_id: string }>(
      "session.create",
      params as unknown as Record<string, unknown>,
    );
  }

  sessionList(
    params: { limit?: number; session_kind?: SessionKind } = {},
  ): Promise<{ sessions: ScopedSessionSummary[] }> {
    return this.call<{ sessions: ScopedSessionSummary[] }>(
      "session.list",
      params as unknown as Record<string, unknown>,
    );
  }

  interactionStatus(): Promise<InteractionStatusResponse> {
    return this.call<InteractionStatusResponse>("interaction.status", {});
  }

  interactionSetMode(mode: InteractionMode): Promise<unknown> {
    return this.call("interaction.set_mode", { mode });
  }

  interactionStop(): Promise<unknown> {
    return this.call("interaction.stop", {});
  }

  interactionResume(): Promise<unknown> {
    return this.call("interaction.resume", {});
  }

  interactionConfirm(actionId: string, approved: boolean): Promise<unknown> {
    return this.call("interaction.confirm", {
      action_id: actionId,
      approved,
    });
  }

  interactionClearAnnotations(): Promise<unknown> {
    return this.call("interaction.clear_annotations", {});
  }

  interactionReleaseAgent(agentId: string): Promise<unknown> {
    return this.call("interaction.release_agent", { agent_id: agentId });
  }
}
