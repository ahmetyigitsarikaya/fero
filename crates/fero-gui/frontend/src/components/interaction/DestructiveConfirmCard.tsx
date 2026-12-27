//! Destructive action confirmation card with countdown bar, reject, and immediate approve actions.

import { Check, X } from "lucide-react";
import type { ConfirmState } from "./hudUtils";

export interface DestructiveConfirmCardProps {
  confirmRequired: ConfirmState;
  confirmProgressPct: number;
  confirmRemainingSecs: number;
  onConfirm: (approved: boolean) => void;
}

export function DestructiveConfirmCard({
  confirmRequired,
  confirmProgressPct,
  confirmRemainingSecs,
  onConfirm,
}: DestructiveConfirmCardProps) {
  const handleConfirm = onConfirm;
  return (
            <div
              style={{
                padding: 10,
                borderRadius: 10,
                backgroundColor: "rgba(245, 158, 11, 0.12)",
                border: "1px solid rgba(245, 158, 11, 0.45)",
                display: "flex",
                flexDirection: "column",
                gap: 8,
              }}
            >
              <div
                style={{
                  display: "flex",
                  justifyContent: "space-between",
                  alignItems: "center",
                  fontSize: 11.5,
                  fontWeight: 600,
                  color: "#fcd34d",
                }}
              >
                <span>Onay Gerekiyor ({confirmRequired.agent_id})</span>
                <span className="mono">{confirmRemainingSecs}s</span>
              </div>
              <div style={{ fontSize: 12, color: "#f8fafc", lineHeight: 1.35 }}>
                {confirmRequired.summary}
              </div>
              {/* 3-second animated countdown bar */}
              <div
                style={{
                  height: 4,
                  width: "100%",
                  borderRadius: 9999,
                  backgroundColor: "rgba(255, 255, 255, 0.12)",
                  overflow: "hidden",
                }}
              >
                <div
                  style={{
                    height: "100%",
                    width: `${confirmProgressPct}%`,
                    backgroundColor: "#f59e0b",
                    transition: "width 80ms linear",
                  }}
                />
              </div>
              <div style={{ display: "flex", gap: 6, justifyContent: "flex-end" }}>
                <button
                  type="button"
                  onClick={() => handleConfirm(false)}
                  style={{
                    display: "inline-flex",
                    alignItems: "center",
                    gap: 4,
                    padding: "4px 10px",
                    borderRadius: 7,
                    fontSize: 11.5,
                    fontWeight: 600,
                    backgroundColor: "rgba(239, 68, 68, 0.2)",
                    border: "1px solid rgba(239, 68, 68, 0.45)",
                    color: "#fca5a5",
                    cursor: "pointer",
                  }}
                >
                  <X size={12} />
                  İptal
                </button>
                <button
                  type="button"
                  onClick={() => handleConfirm(true)}
                  style={{
                    display: "inline-flex",
                    alignItems: "center",
                    gap: 4,
                    padding: "4px 10px",
                    borderRadius: 7,
                    fontSize: 11.5,
                    fontWeight: 600,
                    backgroundColor: "rgba(34, 197, 94, 0.22)",
                    border: "1px solid rgba(34, 197, 94, 0.5)",
                    color: "#86efac",
                    cursor: "pointer",
                  }}
                >
                  <Check size={12} />
                  Hemen Onayla
                </button>
              </div>
            </div>
  );
}
