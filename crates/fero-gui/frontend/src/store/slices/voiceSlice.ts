//! Voice chat state helpers and daemon event reducer.

import type { DaemonEvent, FeroFullConfig } from "../../lib/protocol";
import type { BrowserDaemonEvent, InteractionEvent, VoiceConfig, VoiceEvent, VoiceStatusSnapshot } from "../../lib/rpcClient";
import type { FeroWorkbenchState, VoicePhase } from "../types";

export function deriveVoiceStatusFromConfig(
  config: VoiceConfig,
  prev: VoiceStatusSnapshot | null,
): VoiceStatusSnapshot {
  const sttActive = config.enabled && config.mode !== "off" && config.stt.provider !== "none";
  const ttsActive =
    config.enabled &&
    config.mode !== "off" &&
    config.speak_responses &&
    config.tts.provider !== "none";
  return {
    active: sttActive || ttsActive,
    stt_active: sttActive,
    tts_active: ttsActive,
    config,
    stt_has_key: prev?.stt_has_key ?? false,
    tts_has_key: prev?.tts_has_key ?? false,
  };
}

export function applyVoiceStatus(
  state: FeroWorkbenchState,
  status: VoiceStatusSnapshot,
): FeroWorkbenchState {
  return {
    ...state,
    voice: {
      ...state.voice,
      status,
    },
  };
}

export function setVoicePhase(
  state: FeroWorkbenchState,
  phase: VoicePhase,
): FeroWorkbenchState {
  return {
    ...state,
    voice: {
      ...state.voice,
      phase,
    },
  };
}

export function setVoiceVadLevel(
  state: FeroWorkbenchState,
  vadLevel: number,
): FeroWorkbenchState {
  return {
    ...state,
    voice: {
      ...state.voice,
      vadLevel,
    },
  };
}

export function setVoiceError(
  state: FeroWorkbenchState,
  lastError: string | null,
): FeroWorkbenchState {
  return {
    ...state,
    voice: {
      ...state.voice,
      lastError,
    },
  };
}


export function applyVoiceDaemonEvent(
  state: FeroWorkbenchState,
  event: DaemonEvent | VoiceEvent | InteractionEvent | BrowserDaemonEvent,
): FeroWorkbenchState | null {
  if (event.type === "voice_speech_started") {
    return {
      ...state,
      voice: {
        ...state.voice,
        phase: "speaking",
        activeTurnId: event.turn_id,
        lastError: null,
      },
    };
  }

  if (event.type === "voice_audio_chunk") {
    return {
      ...state,
      voice: {
        ...state.voice,
        phase: "speaking",
        activeTurnId: event.turn_id,
        lastSpokenText: event.text || state.voice.lastSpokenText,
      },
    };
  }

  if (event.type === "voice_speech_ended") {
    return {
      ...state,
      voice: {
        ...state.voice,
        phase: state.voice.phase === "speaking" ? "idle" : state.voice.phase,
        activeTurnId:
          state.voice.activeTurnId === event.turn_id ? null : state.voice.activeTurnId,
      },
    };
  }

  if (event.type === "voice_playback_stopped") {
    return {
      ...state,
      voice: {
        ...state.voice,
        phase: state.voice.phase === "speaking" ? "idle" : state.voice.phase,
        activeTurnId: null,
      },
    };
  }

  if (event.type === "voice_config_changed") {
    return {
      ...state,
      voice: {
        ...state.voice,
        status: deriveVoiceStatusFromConfig(event.config, state.voice.status),
      },
      fullConfig: state.fullConfig
        ? ({
            ...state.fullConfig,
            voice: event.config,
          } as FeroFullConfig)
        : null,
    };
  }

  if (event.type === "voice_error") {
    return {
      ...state,
      voice: {
        ...state.voice,
        lastError: event.message,
        phase:
          state.voice.phase === "transcribing" || state.voice.phase === "speaking"
            ? "idle"
            : state.voice.phase,
      },
    };
  }

  if (event.type === "voice_transcript_ignored") {
    return {
      ...state,
      voice: {
        ...state.voice,
        lastIgnoreReason: event.reason,
        phase: state.voice.phase === "transcribing" ? "idle" : state.voice.phase,
      },
    };
  }

  if (event.type === "voice_mic_focus_changed") {
    return {
      ...state,
      voice: {
        ...state.voice,
        micOwner: event.owner_window,
      },
    };
  }

  if (event.type === "voice_interrupted") {
    return {
      ...state,
      voice: {
        ...state.voice,
        phase: "interrupted",
        activeTurnId: null,
        lastError: null,
      },
    };
  }

  return null;
}
