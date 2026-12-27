//! Floating chat composer, diff summary bar, voice orb dock, model picker, and slash-command menu.

import type { Dispatch, MutableRefObject, RefObject, SetStateAction } from "react";
import {
  ArrowUp,
  GitCompare,
  Keyboard,
  Mic,
  MicOff,
  Plus,
  Shield,
  Sparkles,
  Square,
  VolumeX,
} from "lucide-react";
import type {
  ContextProfile,
  ModelOption,
  PermissionProfile,
  ProviderModelEntry,
  ThinkLevel,
  TokenTelemetry,
} from "../../lib/protocol";
import type { VoiceState } from "../../store/useFeroStore";
import type { OrbMicBands } from "../FeroOrb";
import { ModelPickerPopover } from "./ModelPickerPopover";
import { VoiceOrbDock } from "./VoiceOrbDock";
import { ContextTelemetryPill } from "./ContextTelemetryPill";

export interface ChatComposerProps {
  rightDrawerOpen: boolean;
  diffSummary: { fileCount: number; added: number; removed: number };
  onOpenReviewDrawer: () => void;
  onOpenCapabilities: () => void;
  voice?: VoiceState;
  handsFreeActive?: boolean;
  runningSubagentsCount: number;
  runningTerminalTasksCount: number;
  voiceDockOpen?: boolean;
  voiceOrbFocused?: boolean;
  voiceKeyboardExpanded?: boolean;
  voiceMicMuted?: boolean;
  voiceMicBands?: OrbMicBands;
  voiceTtsLevel?: number;
  voiceInterimTranscript?: string;
  onVoiceOrbClick?: () => void;
  onVoiceToggleMute?: () => void;
  onVoiceInterrupt?: () => void;
  onVoiceToggleKeyboard?: () => void;
  onVoiceToggleFocus?: () => void;
  onVoiceExitMode?: () => void;
  onVoicePttStart?: () => void;
  onVoicePttStop?: () => void;
  onVoiceHandsFreeToggle?: () => void;
  onVoiceStopSpeaking?: () => void;
  onOpenVoiceSettings?: () => void;
  pttPointerDownRef: MutableRefObject<boolean>;
  draft: string;
  setDraft: Dispatch<SetStateAction<string>>;
  connected: boolean;
  submitDraft: () => void;
  openFilePath: string | null;
  modelPickerRef: RefObject<HTMLDivElement>;
  modelPickerOpen: boolean;
  setModelPickerOpen: Dispatch<SetStateAction<boolean>>;
  groupedEnabledModels: { provider: ModelOption; models: ProviderModelEntry[] }[];
  shortModelLabel: string;
  visibleThinkLevels: { value: ThinkLevel; label: string }[];
  thinkLevel: ThinkLevel;
  activeProvider: string;
  activeModel: string;
  onSelectModel?: (provider: string, model?: string) => void | Promise<void>;
  onOpenModelsModal: () => void;
  onChangeThinkLevel: (level: ThinkLevel) => void;
  profile: PermissionProfile;
  onCycleProfile: () => void;
  slashMatches: string[];
  contextTelemetry: TokenTelemetry | null;
  contextProfile: ContextProfile;
  contextPopoverOpen: boolean;
  setContextPopoverOpen: Dispatch<SetStateAction<boolean>>;
  onChangeContextProfile?: (profile: ContextProfile) => void;
  onHardResetContext?: () => void;
  isRunning: boolean;
  onCancel: () => void;
}

export function ChatComposer({
  rightDrawerOpen,
  diffSummary,
  onOpenReviewDrawer,
  onOpenCapabilities,
  voice,
  handsFreeActive = false,
  runningSubagentsCount,
  runningTerminalTasksCount,
  voiceDockOpen = false,
  voiceOrbFocused = false,
  voiceKeyboardExpanded = false,
  voiceMicMuted = false,
  voiceMicBands,
  voiceTtsLevel = 0,
  voiceInterimTranscript = "",
  onVoiceOrbClick,
  onVoiceToggleMute,
  onVoiceInterrupt,
  onVoiceToggleKeyboard,
  onVoiceToggleFocus,
  onVoiceExitMode,
  onVoicePttStart,
  onVoicePttStop,
  onVoiceHandsFreeToggle,
  onVoiceStopSpeaking,
  onOpenVoiceSettings,
  pttPointerDownRef,
  draft,
  setDraft,
  connected,
  submitDraft,
  openFilePath,
  modelPickerRef,
  modelPickerOpen,
  setModelPickerOpen,
  groupedEnabledModels,
  shortModelLabel,
  visibleThinkLevels,
  thinkLevel,
  activeProvider,
  activeModel,
  onSelectModel,
  onOpenModelsModal,
  onChangeThinkLevel,
  profile,
  onCycleProfile,
  slashMatches,
  contextTelemetry,
  contextProfile,
  contextPopoverOpen,
  setContextPopoverOpen,
  onChangeContextProfile,
  onHardResetContext,
  isRunning,
  onCancel,
}: ChatComposerProps) {
  return (
    <>
      {/* Bottom Turn Diff Summary Bar + Floating Composer */}
      <div className="conversation-composer-wrap">
        <div className={`conversation-inner ${rightDrawerOpen ? "fluid" : ""}`}>
          {diffSummary.fileCount > 0 && (
            <div className="turn-diff-summary-bar">
              <div style={{ display: "inline-flex", alignItems: "center", gap: 8 }}>
                <GitCompare size={13} style={{ color: "var(--accent-cyan)" }} />
                <span className="mono" style={{ fontSize: 12 }}>
                  {diffSummary.fileCount} {diffSummary.fileCount === 1 ? "file" : "files"} changed
                </span>
                <span className="mono" style={{ fontSize: 11.5 }}>
                  <span style={{ color: "var(--emerald)" }}>+{diffSummary.added}</span>{" "}
                  <span style={{ color: "var(--crimson)" }}>-{diffSummary.removed}</span>
                </span>
              </div>
              <button
                type="button"
                className="btn"
                style={{ padding: "3px 9px", fontSize: 11.5 }}
                onClick={onOpenReviewDrawer}
              >
                Review
              </button>
            </div>
          )}

          {slashMatches.length > 0 && (
            <div style={{ display: "flex", gap: 4, flexWrap: "wrap", marginBottom: 6 }}>
              {slashMatches.map((cmd) => (
                <button
                  key={cmd}
                  type="button"
                  className="pill mono"
                  onClick={() => setDraft(`${cmd} `)}
                >
                  {cmd}
                </button>
              ))}
            </div>
          )}

          <VoiceOrbDock
            voice={voice}
            isRunning={isRunning}
            runningSubagentsCount={runningSubagentsCount}
            runningTerminalTasks={runningTerminalTasksCount}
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
          />
          {voiceDockOpen && voice?.status?.active && !voiceKeyboardExpanded ? (
            <div style={{ display: "flex", justifyContent: "center" }}>
              <button
                type="button"
                className="pill"
                onClick={() => onVoiceToggleKeyboard?.()}
                style={{
                  padding: "7px 16px",
                  borderRadius: 999,
                  background: "var(--bg-composer)",
                  border: "1px solid var(--border-hairline)",
                  color: "var(--text-secondary)",
                  fontSize: 12.5,
                  gap: 8,
                }}
              >
                <Keyboard size={13} />
                <span>Klavye ile yaz...</span>
              </button>
            </div>
          ) : (
            <div className="chat-composer-box">
            <textarea
              className="chat-textarea"
              value={draft}
              disabled={!connected}
              onChange={(e) => setDraft(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter" && !e.shiftKey) {
                  e.preventDefault();
                  submitDraft();
                }
              }}
              placeholder={
                connected
                  ? "Ask anything, @ to mention files, / for commands"
                  : "Connect a project to start chatting"
              }
              aria-label="Chat prompt composer"
            />

            <div className="chat-composer-bar">
              <div style={{ display: "flex", alignItems: "center", gap: 6, flexWrap: "wrap", minWidth: 0 }}>
                <button
                  type="button"
                  className="icon-btn"
                  title={openFilePath ? `Attach @${openFilePath}` : "Open a file to attach"}
                  aria-label="Attach active file path"
                  disabled={!openFilePath}
                  onClick={() => {
                    if (openFilePath) {
                      setDraft(
                        (prev) =>
                          `${prev}${prev && !prev.endsWith(" ") ? " " : ""}@${openFilePath} `,
                      );
                    }
                  }}
                >
                  <Plus size={14} strokeWidth={1.8} />
                </button>

                <ModelPickerPopover
                  modelPickerRef={modelPickerRef}
                  modelPickerOpen={modelPickerOpen}
                  setModelPickerOpen={setModelPickerOpen}
                  connected={connected}
                  groupedEnabledModels={groupedEnabledModels}
                  shortModelLabel={shortModelLabel}
                  visibleThinkLevels={visibleThinkLevels}
                  thinkLevel={thinkLevel}
                  activeProvider={activeProvider}
                  activeModel={activeModel}
                  onSelectModel={onSelectModel}
                  onOpenModelsModal={onOpenModelsModal}
                />

                {visibleThinkLevels.length > 0 && (
                  <div
                    className="segmented-track think-toggle"
                    role="radiogroup"
                    aria-label="Thinking depth"
                    title="Control model reasoning effort"
                  >
                    <span className="think-toggle-label">Think</span>
                    {visibleThinkLevels.map((lvl) => (
                      <button
                        key={lvl.value}
                        type="button"
                        role="radio"
                        aria-checked={thinkLevel === lvl.value}
                        disabled={!connected}
                        className={`think-toggle-btn ${thinkLevel === lvl.value ? "active" : ""}`}
                        onClick={() => onChangeThinkLevel(lvl.value)}
                      >
                        {lvl.label}
                      </button>
                    ))}
                  </div>
                )}

                <button
                  type="button"
                  className={`pill mono profile-chip profile-${profile}`}
                  onClick={onCycleProfile}
                  title="Click to cycle permission profile (SAFE / DEV / TURBO)"
                >
                  <Shield size={11} />
                  {profile.toUpperCase()}
                </button>

                <ContextTelemetryPill
                  contextTelemetry={contextTelemetry}
                  contextProfile={contextProfile}
                  thinkLevel={thinkLevel}
                  contextPopoverOpen={contextPopoverOpen}
                  setContextPopoverOpen={setContextPopoverOpen}
                  onChangeContextProfile={onChangeContextProfile}
                  onHardResetContext={onHardResetContext}
                />

                <button
                  type="button"
                  className="icon-btn"
                  title="Browse skills and capabilities"
                  aria-label="Browse skills and capabilities"
                  onClick={onOpenCapabilities}
                >
                  <Sparkles size={13} strokeWidth={1.7} />
                </button>

                {!voice?.status?.active ? (
                  <button
                    type="button"
                    className="icon-btn"
                    style={{ opacity: 0.55 }}
                    title="Ayarlar -> Sesli Sohbet'ten bir konuşma modeli ekleyin"
                    aria-label="Sesli sohbet kapalı. Ayarlar Sesli Sohbet sekmesini aç"
                    onClick={() => onOpenVoiceSettings?.()}
                  >
                    <MicOff size={13} strokeWidth={1.7} />
                  </button>
                ) : (
                  <div
                    style={{
                      display: "inline-flex",
                      alignItems: "center",
                      gap: 5,
                    }}
                  >
                    {voice.status.config.mode === "hands_free" ? (
                      <button
                        type="button"
                        className={`pill mono ${handsFreeActive ? "active" : ""}`}
                        disabled={!connected}
                        style={{
                          borderColor: handsFreeActive
                            ? "var(--emerald-border)"
                            : "var(--border-hairline)",
                          color: handsFreeActive
                            ? "var(--emerald-text)"
                            : "var(--text-secondary)",
                        }}
                        title={
                          handsFreeActive
                            ? "Eller serbest dinlemeyi durdur"
                            : "Eller serbest dinlemeyi başlat"
                        }
                        aria-pressed={handsFreeActive}
                        aria-label={
                          handsFreeActive
                            ? "Eller serbest dinlemeyi durdur"
                            : "Eller serbest dinlemeyi başlat"
                        }
                        onClick={() => onVoiceHandsFreeToggle?.()}
                      >
                        <Mic size={11} />
                        {handsFreeActive ? "VAD Açık" : "Dinle"}
                      </button>
                    ) : (
                      <button
                        type="button"
                        className={`pill mono ${voice.phase === "listening" ? "active" : ""}`}
                        disabled={!connected}
                        style={{
                          borderColor:
                            voice.phase === "listening"
                              ? "var(--emerald-border)"
                              : "var(--border-hairline)",
                          color:
                            voice.phase === "listening"
                              ? "var(--emerald-text)"
                              : "var(--text-secondary)",
                        }}
                        title="Basılı tutarak konuşun (Alt+V)"
                        aria-label="Basılı tutarak konuşun (Alt+V)"
                        onPointerDown={() => {
                          if (!connected || pttPointerDownRef.current) return;
                          pttPointerDownRef.current = true;
                          onVoicePttStart?.();
                        }}
                        onPointerUp={() => {
                          if (!pttPointerDownRef.current) return;
                          pttPointerDownRef.current = false;
                          onVoicePttStop?.();
                        }}
                        onPointerLeave={() => {
                          if (!pttPointerDownRef.current) return;
                          pttPointerDownRef.current = false;
                          onVoicePttStop?.();
                        }}
                        onPointerCancel={() => {
                          if (!pttPointerDownRef.current) return;
                          pttPointerDownRef.current = false;
                          onVoicePttStop?.();
                        }}
                      >
                        <Mic size={11} />
                        {voice.phase === "listening" ? "Dinliyor..." : "Konuş"}
                      </button>
                    )}

                    {voice.phase === "speaking" && (
                      <button
                        type="button"
                        className="pill mono"
                        style={{
                          borderColor: "var(--crimson)",
                          color: "var(--crimson-text)",
                        }}
                        title="Sustur (Esc)"
                        aria-label="Konuşmayı sustur (Esc)"
                        onClick={() => onVoiceStopSpeaking?.()}
                      >
                        <VolumeX size={11} />
                        Sustur
                      </button>
                    )}

                    {(voice.phase === "transcribing" ||
                      voice.phase === "listening" ||
                      voice.lastError) && (
                      <span
                        className="mono"
                        aria-live="polite"
                        style={{
                          fontSize: 10.5,
                          color: voice.lastError
                            ? "var(--crimson-text)"
                            : "var(--text-muted)",
                          maxWidth: 180,
                          overflow: "hidden",
                          textOverflow: "ellipsis",
                          whiteSpace: "nowrap",
                        }}
                        title={voice.lastError ?? undefined}
                      >
                        {voice.lastError
                          ? voice.lastError
                          : voice.phase === "transcribing"
                            ? "Yazıya çevriliyor..."
                            : `RMS ${(voice.vadLevel * 100).toFixed(0)}%`}
                      </span>
                    )}
                  </div>
                )}
              </div>

              {isRunning ? (
                <button
                  type="button"
                  className="circle-stop-btn"
                  title="Cancel running agent"
                  aria-label="Cancel running agent"
                  onClick={onCancel}
                >
                  <Square size={11} fill="currentColor" />
                </button>
              ) : (
                <button
                  type="button"
                  className="circle-send-btn"
                  title="Send prompt"
                  aria-label="Send prompt"
                  disabled={!connected || !draft.trim()}
                  onClick={submitDraft}
                >
                  <ArrowUp size={14} strokeWidth={2.2} />
                </button>
              )}
            </div>
          </div>
          )}
        </div>
      </div>
    </>
  );
}
