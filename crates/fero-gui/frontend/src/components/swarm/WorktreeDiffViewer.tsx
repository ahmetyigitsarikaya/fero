//! Isolated Git worktree list and inline unified diff viewer.

import { GitBranch, GitMerge, Trash2 } from "lucide-react";
import type { WorktreeInfo } from "../../lib/protocol";

export interface WorktreeDiffViewerProps {
  worktrees: WorktreeInfo[];
  selectedTaskId: string | null;
  diffText: string;
  onInspectDiff: (taskId: string) => Promise<void>;
  onMergeWorktree: (taskId: string) => Promise<void>;
  onCleanupWorktree: (taskId: string) => Promise<void>;
}

export function WorktreeDiffViewer({
  worktrees,
  selectedTaskId,
  diffText,
  onInspectDiff,
  onMergeWorktree,
  onCleanupWorktree,
}: WorktreeDiffViewerProps) {
  const inspectDiff = onInspectDiff;
  return (
        <section className="card-surface">
          <div className="rail-section-header" style={{ padding: 0, marginBottom: 10 }}>
            <span>Isolated Git worktrees ({worktrees.length})</span>
          </div>
          {worktrees.length === 0 ? (
            <div className="empty-state">
              <span>No active temporary worktrees under .fero/state/worktrees/.</span>
            </div>
          ) : (
            <table className="data-table">
              <thead>
                <tr>
                  <th>Task</th>
                  <th>Branch</th>
                  <th>Path</th>
                  <th>Actions</th>
                </tr>
              </thead>
              <tbody>
                {worktrees.map((wt) => (
                  <tr key={wt.task_id}>
                    <td className="mono">{wt.task_id}</td>
                    <td className="mono">
                      <GitBranch
                        size={12}
                        style={{ marginRight: 6, verticalAlign: "middle" }}
                      />
                      {wt.branch}
                    </td>
                    <td className="mono" style={{ color: "var(--text-secondary)", fontSize: 12 }}>
                      {wt.path}
                    </td>
                    <td>
                      <div style={{ display: "flex", gap: 6 }}>
                        <button
                          type="button"
                          className="btn"
                          onClick={() => void inspectDiff(wt.task_id)}
                        >
                          Diff
                        </button>
                        <button
                          type="button"
                          className="btn btn-primary"
                          onClick={() => void onMergeWorktree(wt.task_id)}
                        >
                          <GitMerge size={12} />
                          Merge
                        </button>
                        <button
                          type="button"
                          className="btn btn-danger"
                          onClick={() => void onCleanupWorktree(wt.task_id)}
                        >
                          <Trash2 size={12} />
                          Cleanup
                        </button>
                      </div>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          )}

          {selectedTaskId && (
            <div style={{ marginTop: 14 }}>
              <div
                className="mono"
                style={{ fontSize: 12, color: "var(--text-muted)", marginBottom: 6 }}
              >
                Diff preview: {selectedTaskId}
              </div>
              <div className="diff-view">
                {(diffText || "(no diff output)").split("\n").map((line, idx) => (
                  <div
                    key={idx}
                    className={`diff-line ${
                      line.startsWith("+") ? "add" : line.startsWith("-") ? "del" : ""
                    }`}
                  >
                    {line || " "}
                  </div>
                ))}
              </div>
            </div>
          )}
        </section>
  );
}
