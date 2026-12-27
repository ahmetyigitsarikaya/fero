//! Modular InteractionHudWindow rendering the Skydive pill and expandable companion drawer.

import { useInteractionHudController } from "../../hooks/useInteractionHudController";
import { AgentRosterBar } from "./AgentRosterBar";
import { CompanionChatView } from "./CompanionChatView";
import { DestructiveConfirmCard } from "./DestructiveConfirmCard";
import { FloatingPillHud } from "./FloatingPillHud";
import { ModeSpeedControls } from "./ModeSpeedControls";

export function InteractionHudWindow() {
  const {
    expanded,
    mode,
    interactionState,
    cursorSpeed,
    emergencyReason,
    confirmRequired,
    confirmProgressPct,
    confirmRemainingSecs,
    effectiveRoster,
    toolCount,
    messages,
    draft,
    setDraft,
    sending,
    hudThinkMode,
    voiceConfig,
    micActive,
    micBands,
    meta,
    chatEndRef,
    handleToggleExpand,
    handleModeSwitch,
    handleStopOrResume,
    handleConfirm,
    handleSpeedChange,
    handleToggleHudMic,
    handleSubmitChat,
    clearAnnotations,
    releaseAgent,
    setThinkLevel,
  } = useInteractionHudController();

  return (
    <div
      style={{
        width: "100vw",
        height: "100vh",
        display: "flex",
        flexDirection: "column",
        alignItems: "center",
        paddingTop: 6,
        backgroundColor: "transparent",
        pointerEvents: "none",
        userSelect: "none",
      }}
    >
      <style>{`
        @keyframes fero-hud-aura-breathe {
          0%, 100% {
            transform: scale(0.95);
            opacity: 0.72;
          }
          50% {
            transform: scale(1.12);
            opacity: 1;
          }
        }
      `}</style>

      <FloatingPillHud
        expanded={expanded}
        mode={mode}
        interactionState={interactionState}
        meta={meta}
        onToggleExpand={handleToggleExpand}
        onStopOrResume={handleStopOrResume}
      />

      {/* Expandable Compact Integrated Companion Drawer */}
      {expanded && (
        <div
          style={{
            pointerEvents: "auto",
            marginTop: 8,
            width: 416,
            maxHeight: 472,
            padding: 12,
            borderRadius: 14,
            backgroundColor: "rgba(9, 13, 24, 0.94)",
            backdropFilter: "blur(18px)",
            border: "1px solid rgba(148, 163, 184, 0.22)",
            boxShadow: "0 18px 40px rgba(0, 0, 0, 0.65)",
            color: "#e2e8f0",
            display: "flex",
            flexDirection: "column",
            gap: 9,
            overflow: "hidden",
          }}
        >
          {confirmRequired && (
            <DestructiveConfirmCard
              confirmRequired={confirmRequired}
              confirmProgressPct={confirmProgressPct}
              confirmRemainingSecs={confirmRemainingSecs}
              onConfirm={handleConfirm}
            />
          )}

          {emergencyReason && (
            <div
              style={{
                padding: "6px 8px",
                borderRadius: 8,
                backgroundColor: "rgba(245, 158, 11, 0.12)",
                border: "1px solid rgba(245, 158, 11, 0.35)",
                color: "#fcd34d",
                fontSize: 11,
              }}
            >
              {emergencyReason}
            </div>
          )}

          <ModeSpeedControls
            mode={mode}
            hudThinkMode={hudThinkMode}
            cursorSpeed={cursorSpeed}
            onChangeThinkMode={setThinkLevel}
            onModeSwitch={handleModeSwitch}
            onSpeedChange={handleSpeedChange}
            onClearAnnotations={clearAnnotations}
          />

          <AgentRosterBar
            toolCount={toolCount}
            effectiveRoster={effectiveRoster}
            onReleaseAgent={releaseAgent}
          />

          <CompanionChatView
            messages={messages}
            chatEndRef={chatEndRef}
            voiceConfig={voiceConfig}
            micActive={micActive}
            micBands={micBands}
            draft={draft}
            setDraft={setDraft}
            sending={sending}
            onToggleHudMic={handleToggleHudMic}
            onSubmitChat={handleSubmitChat}
          />
        </div>
      )}
    </div>
  );
}
