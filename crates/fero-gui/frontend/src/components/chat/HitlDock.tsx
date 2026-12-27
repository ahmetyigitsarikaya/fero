//! Pinned live Human-in-the-Loop (HITL) permission approval & clarification dock.

import type { Dispatch, SetStateAction } from "react";
import { Check, X } from "lucide-react";
import type { InputRequest } from "../../lib/protocol";
import type { ApprovalResponseOptions } from "./chatUtils";

export interface HitlDockProps {
  pendingInputs: InputRequest[];
  rightDrawerOpen: boolean;
  approvalReasons: Record<string, string>;
  setApprovalReasons: Dispatch<SetStateAction<Record<string, string>>>;
  clarificationText: Record<string, string>;
  setClarificationText: Dispatch<SetStateAction<Record<string, string>>>;
  formatOriginBadge: (req: InputRequest) => string | null;
  onRespondApproval: (requestId: string, options: ApprovalResponseOptions) => void;
  onRespondAnswer: (requestId: string, answer: string) => void;
}

export function HitlDock({
  pendingInputs,
  rightDrawerOpen,
  approvalReasons,
  setApprovalReasons,
  clarificationText,
  setClarificationText,
  formatOriginBadge,
  onRespondApproval,
  onRespondAnswer,
}: HitlDockProps) {
  return (
    <>
      {pendingInputs.length > 0 && (
        <div className="hitl-dock">
          <div className={`conversation-inner ${rightDrawerOpen ? "fluid" : ""}`}>
            <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
              {pendingInputs.map((req) => {
                if (req.kind.kind === "permission_approval") {
                  const reasonVal = approvalReasons[req.request_id] ?? "";
                  const sendDecision = (opts: ApprovalResponseOptions) => {
                    onRespondApproval(req.request_id, {
                      ...opts,
                      reason: reasonVal.trim() || undefined,
                    });
                    setApprovalReasons((prev) => {
                      const next = { ...prev };
                      delete next[req.request_id];
                      return next;
                    });
                  };
                  return (
                    <div
                      key={req.request_id}
                      className="inline-diff-card"
                      style={{ borderColor: "var(--border-accent)" }}
                    >
                      <div className="diff-section-head" style={{ color: "var(--accent-cyan)" }}>
                        <span>Approval Required · {req.kind.action}</span>
                        {formatOriginBadge(req) ? (
                          <span className="hitl-origin-pill mono">[{formatOriginBadge(req)}]</span>
                        ) : (
                          <span className="mono">{req.agent_id}</span>
                        )}
                      </div>
                      <div
                        style={{
                          padding: "8px 10px",
                          fontSize: 12.5,
                          display: "flex",
                          flexDirection: "column",
                          gap: 6,
                        }}
                      >
                        <div className="mono" style={{ color: "var(--text-primary)" }}>
                          {req.kind.target}
                        </div>
                        <div style={{ color: "var(--text-secondary)", fontSize: 12 }}>
                          {req.kind.rationale}
                        </div>
                        <label htmlFor={`approval-reason-${req.request_id}`} className="sr-only">
                          Optional feedback or deny reason
                        </label>
                        <input
                          id={`approval-reason-${req.request_id}`}
                          type="text"
                          className="input-field"
                          style={{ padding: "4px 8px", fontSize: 11.5 }}
                          value={reasonVal}
                          onChange={(e) =>
                            setApprovalReasons((prev) => ({
                              ...prev,
                              [req.request_id]: e.target.value,
                            }))
                          }
                          placeholder="Optional feedback or deny reason..."
                          onKeyDown={(e) => {
                            if (e.key === "Enter" && reasonVal.trim()) {
                              sendDecision({ approved: false });
                            }
                          }}
                        />
                      </div>
                      <div className="inline-diff-footer" style={{ flexWrap: "wrap" }}>
                        <button
                          type="button"
                          className="btn btn-danger"
                          onClick={() => sendDecision({ approved: false })}
                        >
                          <X size={12} />
                          Deny
                        </button>
                        <button
                          type="button"
                          className="btn"
                          onClick={() =>
                            sendDecision({ approved: true, rememberAlways: true })
                          }
                        >
                          Allow Always
                        </button>
                        <button
                          type="button"
                          className="btn"
                          onClick={() =>
                            sendDecision({ approved: true, rememberForSession: true })
                          }
                        >
                          Allow Session
                        </button>
                        <button
                          type="button"
                          className="btn btn-emerald"
                          onClick={() => sendDecision({ approved: true })}
                        >
                          <Check size={12} />
                          Allow Once
                        </button>
                      </div>
                    </div>
                  );
                }

                const freeform = clarificationText[req.request_id] ?? "";
                return (
                  <div
                    key={req.request_id}
                    className="inline-diff-card"
                    style={{ borderColor: "var(--border-accent)" }}
                  >
                    <div className="diff-section-head" style={{ color: "var(--accent-cyan)" }}>
                      <span>Clarification Requested</span>
                      {formatOriginBadge(req) ? (
                        <span className="hitl-origin-pill mono">[{formatOriginBadge(req)}]</span>
                      ) : (
                        <span className="mono">{req.agent_id}</span>
                      )}
                    </div>
                    <div style={{ padding: "8px 10px", display: "flex", flexDirection: "column", gap: 8 }}>
                      <div style={{ fontSize: 12.5 }}>{req.kind.prompt}</div>
                      {req.kind.options.length > 0 && (
                        <div style={{ display: "flex", flexWrap: "wrap", gap: 6 }}>
                          {req.kind.options.map((opt) => (
                            <button
                              key={opt}
                              type="button"
                              className="btn"
                              onClick={() => onRespondAnswer(req.request_id, opt)}
                            >
                              {opt}
                            </button>
                          ))}
                        </div>
                      )}
                      {req.kind.allow_freeform && (
                        <div style={{ display: "flex", gap: 6 }}>
                          <input
                            type="text"
                            className="input-field"
                            value={freeform}
                            onChange={(e) =>
                              setClarificationText((prev) => ({
                                ...prev,
                                [req.request_id]: e.target.value,
                              }))
                            }
                            placeholder="Type your reply..."
                            onKeyDown={(e) => {
                              if (e.key === "Enter" && freeform.trim()) {
                                onRespondAnswer(req.request_id, freeform.trim());
                              }
                            }}
                          />
                          <button
                            type="button"
                            className="btn btn-primary"
                            disabled={!freeform.trim()}
                            onClick={() => onRespondAnswer(req.request_id, freeform.trim())}
                          >
                            Send
                          </button>
                        </div>
                      )}
                    </div>
                  </div>
                );
              })}
            </div>
          </div>
        </div>
      )}


    </>
  );
}
