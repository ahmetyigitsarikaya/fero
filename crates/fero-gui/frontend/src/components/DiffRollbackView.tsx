import { useState } from "react";
import { Camera, History, RotateCcw } from "lucide-react";
import type { SnapshotDiffResponse, SnapshotItem } from "../lib/protocol";

interface DiffRollbackViewProps {
  snapshots: SnapshotItem[];
  onCreateSnapshot?: (label: string) => Promise<void>;
  onLoadDiff: (snapshotId: string) => Promise<SnapshotDiffResponse | null>;
  onRollback: (snapshotId: string) => Promise<void>;
}

export function DiffRollbackView({
  snapshots,
  onCreateSnapshot,
  onLoadDiff,
  onRollback,
}: DiffRollbackViewProps) {
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [diff, setDiff] = useState<SnapshotDiffResponse | null>(null);
  const [confirming, setConfirming] = useState(false);
  const [loading, setLoading] = useState(false);
  const [creating, setCreating] = useState(false);

  const selectSnapshot = async (id: string) => {
    setSelectedId(id);
    setConfirming(false);
    setLoading(true);
    try {
      const res = await onLoadDiff(id);
      setDiff(res);
    } finally {
      setLoading(false);
    }
  };

  const handleRollback = async () => {
    if (!selectedId) return;
    await onRollback(selectedId);
    setConfirming(false);
  };

  return (
    <div className="panel-grid">
      <section className="panel-list" aria-label="Session snapshots">
        <div className="rail-section-header" style={{ display: "flex", alignItems: "center", justifyContent: "space-between" }}>
          <span>Snapshots ({snapshots.length})</span>
          {onCreateSnapshot && (
            <button
              type="button"
              className="btn btn-sm"
              disabled={creating}
              onClick={async () => {
                setCreating(true);
                try {
                  await onCreateSnapshot(`manual-${new Date().toISOString().slice(11, 19)}`);
                } finally {
                  setCreating(false);
                }
              }}
            >
              <Camera size={12} strokeWidth={1.6} />
              {creating ? "Saving..." : "+ Snapshot"}
            </button>
          )}
        </div>
        {snapshots.length === 0 ? (
          <div className="empty-state">
            <span>No snapshots recorded in this session yet.</span>
          </div>
        ) : (
          snapshots.map((snap) => (
            <button
              key={snap.id}
              type="button"
              className={`rail-item ${selectedId === snap.id ? "active" : ""}`}
              onClick={() => void selectSnapshot(snap.id)}
            >
              <span className="rail-item-main">
                <History size={14} strokeWidth={1.6} />
                <span className="rail-item-label">{snap.label}</span>
              </span>
              <span className="mono" style={{ fontSize: 11, color: "var(--text-muted)" }}>
                {snap.id.slice(0, 7)}
              </span>
            </button>
          ))
        )}
      </section>

      <section className="panel-detail" aria-label="Snapshot diff preview">
        {!selectedId ? (
          <div className="empty-state">
            <strong style={{ color: "var(--text-primary)", fontWeight: 500 }}>
              Select a snapshot
            </strong>
            <span>Inspect the unified file diff before restoring workspace state.</span>
          </div>
        ) : loading ? (
          <div style={{ color: "var(--text-secondary)" }}>Loading diff...</div>
        ) : !diff ? (
          <div className="empty-state">
            <span>Diff data is unavailable for this snapshot.</span>
          </div>
        ) : (
          <>
            <div
              style={{
                display: "flex",
                alignItems: "center",
                justifyContent: "space-between",
                gap: 12,
              }}
            >
              <div>
                <h2 style={{ margin: 0, fontSize: 16, fontWeight: 600 }}>{diff.label}</h2>
                <div className="mono" style={{ fontSize: 12, color: "var(--text-muted)" }}>
                  {diff.snapshot_id} · {diff.created_at}
                </div>
              </div>
              {confirming ? (
                <div style={{ display: "flex", gap: 8 }}>
                  <button type="button" className="btn" onClick={() => setConfirming(false)}>
                    Cancel
                  </button>
                  <button
                    type="button"
                    className="btn btn-danger"
                    onClick={() => void handleRollback()}
                  >
                    Confirm rollback
                  </button>
                </div>
              ) : (
                <button
                  type="button"
                  className="btn btn-danger"
                  onClick={() => setConfirming(true)}
                >
                  <RotateCcw size={13} strokeWidth={1.6} />
                  Rollback to snapshot
                </button>
              )}
            </div>

            {diff.files.length === 0 ? (
              <div className="empty-state">
                <span>No file backups attached to this snapshot.</span>
              </div>
            ) : (
              diff.files.map((file) => (
                <div key={file.path} className="diff-view">
                  {file.diff.split("\n").map((line, idx) => {
                    const cls =
                      line.startsWith("+++") || line.startsWith("---")
                        ? "hdr"
                        : line.startsWith("+")
                          ? "add"
                          : line.startsWith("-")
                            ? "del"
                            : "";
                    return (
                      <div key={idx} className={`diff-line ${cls}`}>
                        {line || " "}
                      </div>
                    );
                  })}
                </div>
              ))
            )}
          </>
        )}
      </section>
    </div>
  );
}
