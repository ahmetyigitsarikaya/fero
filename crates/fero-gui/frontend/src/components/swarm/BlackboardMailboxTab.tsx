//! Subagent mailbox messages and live blackboard key-value feed tab.

import type { SubagentMailboxMessage } from "../../lib/protocol";
import type { BlackboardNotice } from "../../store/useFeroStore";

export interface BlackboardMailboxTabProps {
  allMailboxMessages: SubagentMailboxMessage[];
  blackboardFeed: BlackboardNotice[];
}

export function BlackboardMailboxTab({
  allMailboxMessages,
  blackboardFeed,
}: BlackboardMailboxTabProps) {
  return (
    <>
      <section className="card-surface" aria-label="Recent subagent mailbox messages">
        <div className="rail-section-header" style={{ padding: 0, marginBottom: 10 }}>
          <span>Subagent Mailbox ({allMailboxMessages.length})</span>
        </div>
        {allMailboxMessages.length === 0 ? (
          <div className="empty-state">
            <span>No subagent mailbox messages recorded across runs yet.</span>
          </div>
        ) : (
          <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
            {allMailboxMessages.map((m) => (
              <div key={m.id} className="swarm-subcard">
                <div
                  style={{
                    display: "flex",
                    alignItems: "center",
                    justifyContent: "space-between",
                    gap: 8,
                    marginBottom: 4,
                    fontSize: 11.5,
                  }}
                >
                  <span className="mono" style={{ color: "var(--accent-cyan)" }}>
                    {m.from_agent} -&gt; {m.to_agent}
                  </span>
                  <span style={{ fontWeight: 600 }}>{m.subject}</span>
                  <span className="mono" style={{ color: "var(--text-muted)", fontSize: 10.5 }}>
                    {m.created_at}
                  </span>
                </div>
                <div
                  style={{
                    fontSize: 12,
                    color: "var(--text-secondary)",
                    whiteSpace: "pre-wrap",
                  }}
                >
                  {m.body}
                </div>
              </div>
            ))}
          </div>
        )}
      </section>

      <section className="card-surface" aria-label="Live blackboard feed">
        <div className="rail-section-header" style={{ padding: 0, marginBottom: 10 }}>
          <span>Live Blackboard Feed ({blackboardFeed.length})</span>
        </div>
        {blackboardFeed.length === 0 ? (
          <div className="empty-state">
            <span>No blackboard updates in this session yet.</span>
          </div>
        ) : (
          <div className="rail-list">
            {blackboardFeed.map((item, idx) => (
              <div
                key={`${item.key}-${idx}`}
                style={{
                  display: "flex",
                  justifyContent: "space-between",
                  padding: "6px 8px",
                  borderBottom: "1px solid var(--border-hairline)",
                  fontSize: 12.5,
                }}
              >
                <span className="mono" style={{ color: "var(--accent-cyan)" }}>
                  {item.key}
                </span>
                <span className="mono" style={{ color: "var(--text-muted)" }}>
                  {item.agent_id}
                </span>
              </div>
            ))}
          </div>
        )}
      </section>
    </>
  );
}
