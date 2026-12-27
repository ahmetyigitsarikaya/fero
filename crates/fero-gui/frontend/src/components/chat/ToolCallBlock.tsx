//! Tool call card renderer: `run_shell` mini-terminal, file diff card, and generic tool card.

import type { Dispatch, SetStateAction } from "react";
import {
  ChevronDown,
  ChevronRight,
  Code2,
  Copy,
  Loader2,
  RotateCcw,
  Terminal,
} from "lucide-react";
import type { SnapshotItem } from "../../lib/protocol";
import type { StreamEntry } from "../../store/useFeroStore";
import {
  extractDiffSnippets,
  extractFilePathFromArgs,
  FILE_TOOLS,
  parseUnifiedDiff,
} from "./chatUtils";

type ToolEntry = Extract<StreamEntry, { kind: "tool" }>;

export interface ToolCallBlockProps {
  entry: ToolEntry;
  expandedTools: Record<string, boolean>;
  setExpandedTools: Dispatch<SetStateAction<Record<string, boolean>>>;
  diffDisplayMode: Record<string, "unified" | "split">;
  setDiffDisplayMode: Dispatch<SetStateAction<Record<string, "unified" | "split">>>;
  snapshots: SnapshotItem[];
  resolveTaskIdForShellEntry: (cmdStr: string, outObj: Record<string, unknown>) => string | undefined;
  onOpenTerminalTask: (taskId?: string) => void;
  onOpenFileInCode: (path: string) => void;
  onOpenReviewDrawer: () => void;
}

export function ToolCallBlock({
  entry,
  expandedTools,
  setExpandedTools,
  diffDisplayMode,
  setDiffDisplayMode,
  snapshots,
  resolveTaskIdForShellEntry,
  onOpenTerminalTask,
  onOpenFileInCode,
  onOpenReviewDrawer,
}: ToolCallBlockProps) {
            // Rich `run_shell` mini-terminal card -> clicks open Right Drawer Terminal tab on that task
            if (entry.tool === "run_shell") {
              const argsObj =
                entry.args && typeof entry.args === "object"
                  ? (entry.args as Record<string, unknown>)
                  : {};
              const cmdStr =
                typeof argsObj.command === "string"
                  ? argsObj.command
                  : typeof argsObj.cmd === "string"
                    ? argsObj.cmd
                    : "";
              const outObj =
                entry.output && typeof entry.output === "object"
                  ? (entry.output as Record<string, unknown>)
                  : {};
              const exitCode =
                typeof outObj.exit_code === "number" ? outObj.exit_code : null;
              const stdout = typeof outObj.stdout === "string" ? outObj.stdout : "";
              const stderr = typeof outObj.stderr === "string" ? outObj.stderr : "";
              const expanded = expandedTools[entry.id] ?? false;
              const linkedTaskId = resolveTaskIdForShellEntry(cmdStr, outObj);

              return (
                <div key={entry.id} className="terminal-card">
                  <div className="terminal-cmd-bar">
                    <button
                      type="button"
                      style={{
                        display: "inline-flex",
                        alignItems: "center",
                        gap: 6,
                        minWidth: 0,
                        flex: 1,
                        textAlign: "left",
                      }}
                      onClick={() =>
                        setExpandedTools((prev) => ({ ...prev, [entry.id]: !expanded }))
                      }
                    >
                      {entry.status === "running" ? (
                        <Loader2 size={12} className="spin" style={{ color: "var(--accent-cyan)", flexShrink: 0 }} />
                      ) : (
                        <Terminal size={12} style={{ color: "var(--accent-cyan)", flexShrink: 0 }} />
                      )}
                      <span
                        className="mono"
                        style={{
                          overflow: "hidden",
                          textOverflow: "ellipsis",
                          whiteSpace: "nowrap",
                        }}
                      >
                        $ {cmdStr || "run_shell"}
                      </span>
                    </button>

                    <div style={{ display: "inline-flex", alignItems: "center", gap: 6, flexShrink: 0 }}>
                      <button
                        type="button"
                        className="pill mono"
                        style={{ fontSize: 10, padding: "1px 6px" }}
                        onClick={() => onOpenTerminalTask(linkedTaskId)}
                        title="Open in Workbench Terminal"
                      >
                        Terminal
                      </button>
                      <span
                        className={`tool-badge ${
                          entry.status === "running"
                            ? "running"
                            : exitCode === 0
                              ? "ok"
                              : entry.status === "denied"
                                ? "denied"
                                : "err"
                        }`}
                      >
                        {entry.status === "running"
                          ? "RUNNING"
                          : exitCode !== null
                            ? `exit ${exitCode}${entry.duration_ms !== undefined ? ` · ${entry.duration_ms}ms` : ""}`
                            : entry.status.toUpperCase()}
                      </span>
                    </div>
                  </div>
                  {expanded && (stdout || stderr || entry.error) && (
                    <pre className="terminal-output">
                      {stdout}
                      {stderr ? (
                        <span style={{ color: "var(--crimson-text)" }}>
                          {stdout ? "\n" : ""}
                          {stderr}
                        </span>
                      ) : null}
                      {!stdout && !stderr && entry.error ? (
                        <span style={{ color: "var(--crimson-text)" }}>{entry.error}</span>
                      ) : null}
                    </pre>
                  )}
                </div>
              );
            }

            // Rich line-by-line diff card for edit_file / write_file / append_file
            const isFileEdit =
              entry.tool === "edit_file" ||
              entry.tool === "write_file" ||
              entry.tool === "append_file";
            const targetPath = extractFilePathFromArgs(entry.args);
            const snippets = isFileEdit ? extractDiffSnippets(entry.args) : {};
            const outObj =
              entry.output && typeof entry.output === "object"
                ? (entry.output as Record<string, unknown>)
                : {};
            const diffText = typeof outObj.diff === "string" ? outObj.diff : null;
            const addedLines =
              typeof outObj.added_lines === "number" ? outObj.added_lines : null;
            const removedLines =
              typeof outObj.removed_lines === "number" ? outObj.removed_lines : null;
            const mode = diffDisplayMode[entry.id] ?? (diffText ? "unified" : "split");
            const expanded = !!expandedTools[entry.id];

            if (isFileEdit && (diffText || snippets.before || snippets.after)) {
              const parsedRows = diffText ? parseUnifiedDiff(diffText) : [];
              return (
                <div key={entry.id} className="inline-diff-card">
                  <div className="diff-section-head">
                    <div style={{ display: "inline-flex", alignItems: "center", gap: 6, minWidth: 0 }}>
                      <span className="mono" style={{ color: "var(--text-primary)", fontWeight: 500 }}>
                        {entry.tool}
                      </span>
                      {targetPath && (
                        <button
                          type="button"
                          className="mono"
                          style={{ color: "var(--accent-cyan)", fontSize: 11.5 }}
                          onClick={() => onOpenFileInCode(targetPath)}
                        >
                          {targetPath}
                        </button>
                      )}
                      {addedLines !== null && removedLines !== null && (
                        <span className="mono" style={{ fontSize: 11 }}>
                          <span style={{ color: "var(--emerald)" }}>+{addedLines}</span>{" "}
                          <span style={{ color: "var(--crimson)" }}>-{removedLines}</span>
                        </span>
                      )}
                    </div>
                    <div style={{ display: "inline-flex", alignItems: "center", gap: 6 }}>
                      {diffText && (snippets.before || snippets.after) && (
                        <button
                          type="button"
                          className="pill"
                          style={{ padding: "1px 6px", fontSize: 10 }}
                          onClick={() =>
                            setDiffDisplayMode((prev) => ({
                              ...prev,
                              [entry.id]: mode === "unified" ? "split" : "unified",
                            }))
                          }
                        >
                          {mode === "unified" ? "Before/After" : "Unified"}
                        </button>
                      )}
                      <span className={`tool-badge ${entry.status}`}>
                        {entry.status === "running"
                          ? "RUNNING"
                          : `${entry.status.toUpperCase()}${entry.duration_ms !== undefined ? ` ${entry.duration_ms}ms` : ""}`}
                      </span>
                    </div>
                  </div>

                  {mode === "unified" && parsedRows.length > 0 ? (
                    <div className="unified-diff-rows">
                      {parsedRows.map((row, idx) => (
                        <div key={idx} className={`udiff-row ${row.kind}`}>
                          <span className="udiff-ln">{row.oldLine}</span>
                          <span className="udiff-ln">{row.newLine}</span>
                          <span>{row.text}</span>
                        </div>
                      ))}
                    </div>
                  ) : (
                    <>
                      {snippets.before && (
                        <>
                          <div className="diff-section-head">
                            <span style={{ display: "inline-flex", alignItems: "center", gap: 6 }}>
                              <span
                                className="status-dot"
                                style={{ backgroundColor: "var(--crimson)" }}
                              />
                              Before
                            </span>
                            <button
                              type="button"
                              className="icon-btn"
                              title="Copy Before snippet"
                              onClick={() =>
                                void navigator.clipboard?.writeText(snippets.before ?? "")
                              }
                            >
                              <Copy size={11} />
                            </button>
                          </div>
                          <pre className="diff-snippet">{snippets.before}</pre>
                        </>
                      )}

                      {snippets.after && (
                        <>
                          <div className="diff-section-head">
                            <span style={{ display: "inline-flex", alignItems: "center", gap: 6 }}>
                              <span
                                className="status-dot"
                                style={{ backgroundColor: "var(--emerald)" }}
                              />
                              After
                            </span>
                            <button
                              type="button"
                              className="icon-btn"
                              title="Copy After snippet"
                              onClick={() =>
                                void navigator.clipboard?.writeText(snippets.after ?? "")
                              }
                            >
                              <Copy size={11} />
                            </button>
                          </div>
                          <pre className="diff-snippet">{snippets.after}</pre>
                        </>
                      )}
                    </>
                  )}

                  <div className="inline-diff-footer">
                    {diffText && (
                      <button
                        type="button"
                        className="btn"
                        onClick={() => void navigator.clipboard?.writeText(diffText)}
                      >
                        <Copy size={12} />
                        Copy Diff
                      </button>
                    )}
                    {targetPath && (
                      <button
                        type="button"
                        className="btn"
                        onClick={() => onOpenFileInCode(targetPath)}
                      >
                        <Code2 size={12} />
                        Open in Code
                      </button>
                    )}
                    {snapshots.length > 0 && (
                      <button type="button" className="btn" onClick={onOpenReviewDrawer}>
                        <RotateCcw size={12} />
                        Review
                      </button>
                    )}
                  </div>
                </div>
              );
            }

            const isClickableFileTool = FILE_TOOLS.has(entry.tool) && !!targetPath;
            return (
              <div key={entry.id} className="tool-card">
                <div className="tool-card-header">
                  <button
                    type="button"
                    style={{
                      display: "inline-flex",
                      alignItems: "center",
                      gap: 6,
                      minWidth: 0,
                      flex: 1,
                      textAlign: "left",
                    }}
                    onClick={() =>
                      setExpandedTools((prev) => ({ ...prev, [entry.id]: !prev[entry.id] }))
                    }
                  >
                    {entry.status === "running" ? (
                      <Loader2 size={12} className="spin" style={{ color: "var(--accent-cyan)", flexShrink: 0 }} />
                    ) : expanded ? (
                      <ChevronDown size={12} style={{ flexShrink: 0 }} />
                    ) : (
                      <ChevronRight size={12} style={{ flexShrink: 0 }} />
                    )}
                    <span className="mono" style={{ fontSize: 12 }}>
                      {entry.tool}
                    </span>
                    {targetPath && (
                      <span
                        className="mono"
                        style={{
                          fontSize: 11,
                          color: "var(--text-muted)",
                          overflow: "hidden",
                          textOverflow: "ellipsis",
                          whiteSpace: "nowrap",
                        }}
                      >
                        {targetPath}
                      </span>
                    )}
                  </button>
                  <div style={{ display: "inline-flex", alignItems: "center", gap: 6, flexShrink: 0 }}>
                    {isClickableFileTool && targetPath && (
                      <button
                        type="button"
                        className="pill mono"
                        style={{ fontSize: 10, padding: "1px 6px" }}
                        onClick={() => onOpenFileInCode(targetPath)}
                      >
                        Code
                      </button>
                    )}
                    <span className={`tool-badge ${entry.status}`}>
                      {entry.status === "running"
                        ? "RUN"
                        : `${entry.status.toUpperCase()}${entry.duration_ms !== undefined ? ` ${entry.duration_ms}ms` : ""}`}
                    </span>
                  </div>
                </div>
                {expanded && (
                  <div className="tool-card-body">
                    {JSON.stringify(
                      { args: entry.args, output: entry.output, error: entry.error },
                      null,
                      2,
                    )}
                  </div>
                )}
              </div>
            );

}
