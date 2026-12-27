//! Audio-reactive FeroOrb voice dock rendered above the chat composer when Voice Chat is active.

import type { VoiceState } from "../../store/useFeroStore";
import { FeroOrb, type OrbMicBands } from "../FeroOrb";

export interface VoiceOrbDockProps {
  voice?: VoiceState;
  isRunning: boolean;
  runningSubagentsCount: number;
  runningTerminalTasks: number;
  voiceDockOpen: boolean;
  voiceOrbFocused: boolean;
  voiceKeyboardExpanded: boolean;
  voiceMicMuted: boolean;
  voiceMicBands?: OrbMicBands;
  voiceTtsLevel: number;
  voiceInterimTranscript: string;
  onVoiceOrbClick?: () => void;
  onVoiceToggleMute?: () => void;
  onVoiceInterrupt?: () => void;
  onVoiceToggleKeyboard?: () => void;
  onVoiceToggleFocus?: () => void;
  onVoiceExitMode?: () => void;
}

export function VoiceOrbDock({
  voice,
  isRunning,
  runningSubagentsCount,
  runningTerminalTasks,
  voiceDockOpen,
  voiceOrbFocused,
  voiceKeyboardExpanded,
  voiceMicMuted,
  voiceMicBands = { rms: 0, bass: 0, mid: 0, high: 0 },
  voiceTtsLevel,
  voiceInterimTranscript,
  onVoiceOrbClick,
  onVoiceToggleMute,
  onVoiceInterrupt,
  onVoiceToggleKeyboard,
  onVoiceToggleFocus,
  onVoiceExitMode,
}: VoiceOrbDockProps) {
  return (
    <>
          {voiceDockOpen && voice?.status?.active && (
            <FeroOrb
              phase={
                isRunning && voice.phase === "idle"
                  ? "thinking"
                  : voice.phase
              }
              micBands={voiceMicBands}
              ttsLevel={voiceTtsLevel}
              hasActiveTools={
                runningSubagentsCount > 0 || runningTerminalTasks > 0
              }
              interimTranscript={voiceInterimTranscript || voice.interimTranscript}
              lastSpokenText={voice.lastSpokenText}
              lastError={voice.lastError}
              micMuted={voiceMicMuted}
              focused={voiceOrbFocused}
              keyboardOpen={voiceKeyboardExpanded}
              onOrbClick={() => onVoiceOrbClick?.()}
              onToggleMute={() => onVoiceToggleMute?.()}
              onInterrupt={() => onVoiceInterrupt?.()}
              onToggleKeyboard={() => onVoiceToggleKeyboard?.()}
              onToggleFocus={() => onVoiceToggleFocus?.()}
              onExitVoiceMode={() => onVoiceExitMode?.()}
            />
          )}


    </>
  );
}
