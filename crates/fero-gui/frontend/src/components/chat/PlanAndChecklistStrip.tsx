//! Expandable Plan & Contract card, Verification Gate checklist, and live Task Checklist strip.

import { AlertCircle, CheckCircle2, Circle, Loader2 } from "lucide-react";
import type {
  PlanDocument,
  TaskChecklistItem,
  VerificationGateResult,
} from "../../lib/protocol";

export interface PlanAndChecklistStripProps {
  rightDrawerOpen: boolean;
  activePlan: PlanDocument | null;
  planOpen: boolean;
  verificationGate: VerificationGateResult | null;
  gateOpen: boolean;
  taskChecklist: TaskChecklistItem[];
  checklistOpen: boolean;
}

export function PlanAndChecklistStrip({
  rightDrawerOpen,
  activePlan,
  planOpen,
  verificationGate,
  gateOpen,
  taskChecklist,
  checklistOpen,
}: PlanAndChecklistStripProps) {
  return (
    <>
      {/* Expandable Plan & Contract Card */}
      {activePlan && planOpen && (
        <div className="checklist-drawer" aria-label="Plan and contract">
          <div className={`conversation-inner ${rightDrawerOpen ? "fluid" : ""}`}>
            <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
              <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
                <span style={{ fontSize: 12.5, fontWeight: 600, color: "var(--text-primary)" }}>
                  {activePlan.goal}
                </span>
                <span className="pill mono" style={{ fontSize: 10.5 }}>
                  {activePlan.complexity}
                </span>
              </div>

              {activePlan.tasks.length > 0 && (
                <div className="checklist-items">
                  {activePlan.tasks.map((t) => (
                    <div key={t.id} className={`checklist-item status-${t.status}`}>
                      {t.status === "completed" ? (
                        <CheckCircle2 size={13} style={{ color: "var(--emerald)", flexShrink: 0 }} />
                      ) : t.status === "in_progress" ? (
                        <Loader2 size={13} className="spin" style={{ color: "var(--accent-cyan)", flexShrink: 0 }} />
                      ) : t.status === "blocked" || t.status === "failed" ? (
                        <AlertCircle size={13} style={{ color: "var(--crimson)", flexShrink: 0 }} />
                      ) : (
                        <Circle size={13} style={{ color: "var(--text-muted)", flexShrink: 0 }} />
                      )}
                      <span className="mono" style={{ fontSize: 11, color: "var(--text-muted)" }}>
                        [{t.role}]
                      </span>
                      <span className="checklist-item-title">{t.title}</span>
                      <span className="mono checklist-item-status">{t.status.replace("_", " ")}</span>
                    </div>
                  ))}
                </div>
              )}

              {(activePlan.contract.api_routes.length > 0 ||
                activePlan.contract.dom_ids_and_classes.length > 0) && (
                <div
                  className="mono"
                  style={{
                    fontSize: 11,
                    color: "var(--text-secondary)",
                    display: "flex",
                    flexDirection: "column",
                    gap: 4,
                    paddingTop: 4,
                    borderTop: "1px solid var(--border-subtle)",
                  }}
                >
                  {activePlan.contract.api_routes.length > 0 && (
                    <div>
                      <span style={{ color: "var(--text-muted)" }}>Routes: </span>
                      {activePlan.contract.api_routes.join(", ")}
                    </div>
                  )}
                  {activePlan.contract.dom_ids_and_classes.length > 0 && (
                    <div>
                      <span style={{ color: "var(--text-muted)" }}>DOM IDs: </span>
                      {activePlan.contract.dom_ids_and_classes.join(", ")}
                    </div>
                  )}
                </div>
              )}
            </div>
          </div>
        </div>
      )}

      {/* Expandable Verification Gate Check List */}
      {verificationGate && !verificationGate.passed && gateOpen && (
        <div className="checklist-drawer" aria-label="Verification gate checks">
          <div className={`conversation-inner ${rightDrawerOpen ? "fluid" : ""}`}>
            <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
              <div style={{ fontSize: 12, fontWeight: 600, color: "var(--crimson-text)" }}>
                {verificationGate.summary}
              </div>
              <div className="checklist-items">
                {verificationGate.checks.map((chk, idx) => (
                  <div key={`${chk.name}-${idx}`} className="checklist-item">
                    {chk.passed ? (
                      <CheckCircle2 size={13} style={{ color: "var(--emerald)", flexShrink: 0 }} />
                    ) : (
                      <AlertCircle size={13} style={{ color: "var(--crimson)", flexShrink: 0 }} />
                    )}
                    <span className="mono" style={{ fontSize: 11.5, fontWeight: 600 }}>
                      {chk.name}
                    </span>
                    <span className="checklist-item-title" style={{ color: "var(--text-secondary)" }}>
                      {chk.detail}
                    </span>
                  </div>
                ))}
              </div>
            </div>
          </div>
        </div>
      )}

      {/* Expandable Live Task Checklist Strip */}
      {taskChecklist.length > 0 && checklistOpen && (
        <div className="checklist-drawer" aria-label="Task checklist">
          <div className={`conversation-inner ${rightDrawerOpen ? "fluid" : ""}`}>
            <div className="checklist-items">
              {taskChecklist.map((item) => (
                <div key={item.id} className={`checklist-item status-${item.status}`}>
                  {item.status === "completed" ? (
                    <CheckCircle2 size={13} style={{ color: "var(--emerald)", flexShrink: 0 }} />
                  ) : item.status === "in_progress" ? (
                    <Loader2 size={13} className="spin" style={{ color: "var(--accent-cyan)", flexShrink: 0 }} />
                  ) : item.status === "blocked" ? (
                    <AlertCircle size={13} style={{ color: "var(--crimson)", flexShrink: 0 }} />
                  ) : (
                    <Circle size={13} style={{ color: "var(--text-muted)", flexShrink: 0 }} />
                  )}
                  <span className="checklist-item-title">{item.title}</span>
                  <span className="mono checklist-item-status">{item.status.replace("_", " ")}</span>
                </div>
              ))}
            </div>
          </div>
        </div>
      )}


    </>
  );
}
