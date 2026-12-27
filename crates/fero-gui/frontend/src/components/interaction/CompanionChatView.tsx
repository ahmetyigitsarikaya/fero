//! Isolated compact companion chat feed with Mini FeroCursor orb, mic toggle, and message composer.

import type { FormEvent, RefObject } from "react";
import { Mic, MicOff, Send } from "lucide-react";
import type { VoiceStatusSnapshot } from "../../lib/rpcClient";
import type { OrbMicBands } from "../FeroOrb";
import type { HudChatMessage } from "./hudUtils";

export interface CompanionChatViewProps {
  messages: HudChatMessage[];
  chatEndRef: RefObject<HTMLDivElement>;
  voiceConfig: VoiceStatusSnapshot | null;
  micActive: boolean;
  micBands: OrbMicBands;
  draft: string;
  setDraft: (next: string) => void;
  sending: boolean;
  onToggleHudMic: () => Promise<void>;
  onSubmitChat: (e: FormEvent) => void;
}

export function CompanionChatView({
  messages,
  chatEndRef,
  voiceConfig,
  micActive,
  micBands,
  draft,
  setDraft,
  sending,
  onToggleHudMic,
  onSubmitChat,
}: CompanionChatViewProps) {
  const handleToggleHudMic = onToggleHudMic;
  const handleSubmitChat = onSubmitChat;
  return (
          <div
            style={{
              display: "flex",
              flexDirection: "column",
              gap: 6,
              paddingTop: 6,
              borderTop: "1px solid rgba(148, 163, 184, 0.14)",
              minHeight: 0,
              flex: 1,
            }}
          >
            <div
              style={{
                flex: 1,
                minHeight: 110,
                maxHeight: 190,
                overflowY: "auto",
                display: "flex",
                flexDirection: "column",
                gap: 6,
                paddingRight: 2,
              }}
            >
              {messages.length === 0 ? (
                <div
                  style={{
                    fontSize: 11.5,
                    color: "rgba(148, 163, 184, 0.72)",
                    padding: "8px 4px",
                  }}
                >
                  İzole FeroInteraction oturumu hazır. Komut yazın veya mikrofonla konuşun.
                </div>
              ) : (
                messages.map((m) => (
                  <div
                    key={m.id}
                    style={{
                      alignSelf: m.role === "user" ? "flex-end" : "flex-start",
                      maxWidth: "88%",
                      padding: "6px 9px",
                      borderRadius: 10,
                      fontSize: 11.5,
                      lineHeight: 1.4,
                      backgroundColor:
                        m.role === "user"
                          ? "rgba(37, 99, 235, 0.28)"
                          : m.role === "notice"
                            ? "rgba(245, 158, 11, 0.14)"
                            : "rgba(15, 23, 42, 0.88)",
                      border:
                        m.role === "user"
                          ? "1px solid rgba(59, 130, 246, 0.4)"
                          : "1px solid rgba(148, 163, 184, 0.18)",
                      color: m.role === "notice" ? "#fcd34d" : "#f1f5f9",
                      whiteSpace: "pre-wrap",
                    }}
                  >
                    {m.text}
                  </div>
                ))
              )}
              <div ref={chatEndRef} />
            </div>

            <form
              onSubmit={handleSubmitChat}
              style={{
                display: "flex",
                alignItems: "center",
                gap: 6,
              }}
            >
              <button
                type="button"
                title={micActive ? "Mikrofonu Kapat" : "Sesli Komut"}
                onClick={() => void handleToggleHudMic()}
                style={{
                  position: "relative",
                  width: 32,
                  height: 32,
                  borderRadius: "9999px",
                  border: micActive
                    ? "1px solid rgba(34, 211, 238, 0.65)"
                    : "1px solid rgba(148, 163, 184, 0.25)",
                  backgroundColor: micActive
                    ? "rgba(34, 211, 238, 0.16)"
                    : "rgba(15, 23, 42, 0.9)",
                  color: micActive ? "#22d3ee" : "#94a3b8",
                  display: "inline-flex",
                  alignItems: "center",
                  justifyContent: "center",
                  cursor: "pointer",
                  flexShrink: 0,
                  overflow: "hidden",
                }}
              >
                {micActive ? (
                  <span
                    style={{
                      display: "inline-flex",
                      alignItems: "center",
                      justifyContent: "center",
                      width: 28,
                      height: 28,
                      borderRadius: "9999px",
                      boxShadow: `0 0 ${Math.round(6 + micBands.rms * 24)}px rgba(34, 211, 238, 0.85)`,
                    }}
                  >
                    <Mic size={13} />
                  </span>
                ) : voiceConfig?.active ? (
                  <Mic size={13} />
                ) : (
                  <MicOff size={13} />
                )}
              </button>
              <input
                type="text"
                value={draft}
                onChange={(e) => setDraft(e.target.value)}
                placeholder="Masaüstü görevi yaz..."
                style={{
                  flex: 1,
                  height: 32,
                  padding: "0 10px",
                  borderRadius: 9,
                  backgroundColor: "rgba(15, 23, 42, 0.9)",
                  border: "1px solid rgba(148, 163, 184, 0.22)",
                  color: "#f8fafc",
                  fontSize: 12,
                  outline: "none",
                }}
              />
              <button
                type="submit"
                disabled={sending || !draft.trim()}
                style={{
                  width: 32,
                  height: 32,
                  borderRadius: 9,
                  border: "1px solid rgba(59, 130, 246, 0.45)",
                  backgroundColor: "rgba(37, 99, 235, 0.3)",
                  color: "#93c5fd",
                  display: "inline-flex",
                  alignItems: "center",
                  justifyContent: "center",
                  cursor: sending || !draft.trim() ? "not-allowed" : "pointer",
                  opacity: sending || !draft.trim() ? 0.5 : 1,
                  flexShrink: 0,
                }}
              >
                <Send size={13} />
              </button>
            </form>
          </div>
  );
}
