//! Single stream entry renderer: user bubble, assistant message + thinking, notice, and tool block.

import type { Dispatch, SetStateAction } from "react";
import { Check, Copy } from "lucide-react";
import type { SnapshotItem } from "../../lib/protocol";
import type { StreamEntry } from "../../store/useFeroStore";
import { formatDuration, splitThinking } from "./chatUtils";
import { ThinkingBlock } from "./ThinkingBlock";
import { ToolCallBlock } from "./ToolCallBlock";

export interface MessageItemProps {
  entry: StreamEntry;
  expandedThinking: Record<string, boolean>;
  setExpandedThinking: Dispatch<SetStateAction<Record<string, boolean>>>;
  expandedTools: Record<string, boolean>;
  setExpandedTools: Dispatch<SetStateAction<Record<string, boolean>>>;
  diffDisplayMode: Record<string, "unified" | "split">;
  setDiffDisplayMode: Dispatch<SetStateAction<Record<string, "unified" | "split">>>;
  copiedMsgId: string | null;
  onCopyAssistant: (id: string, text: string) => void;
  snapshots: SnapshotItem[];
  resolveTaskIdForShellEntry: (cmdStr: string, outObj: Record<string, unknown>) => string | undefined;
  onOpenTerminalTask: (taskId?: string) => void;
  onOpenFileInCode: (path: string) => void;
  onOpenReviewDrawer: () => void;
}

export function MessageItem({
  entry,
  expandedThinking,
  setExpandedThinking,
  expandedTools,
  setExpandedTools,
  diffDisplayMode,
  setDiffDisplayMode,
  copiedMsgId,
  onCopyAssistant,
  snapshots,
  resolveTaskIdForShellEntry,
  onOpenTerminalTask,
  onOpenFileInCode,
  onOpenReviewDrawer,
}: MessageItemProps) {
  const handleCopyAssistant = onCopyAssistant;
  if (entry.kind === "user") {
    return <div className="user-bubble">{entry.text}</div>;
  }

  if (entry.kind === "assistant") {
    const { thinking: inlineThinking, visible } = splitThinking(entry.text);
    const combinedParts = [
      entry.reasoning?.trim() || "",
      inlineThinking?.trim() || "",
    ].filter(Boolean);
    const reasoning = combinedParts.length > 0 ? combinedParts.join("\n\n") : null;
    const thinkOpen = !!expandedThinking[entry.id];
    const isActivelyThinking = entry.streaming && !!reasoning && !visible;
    const lastThinkLine = reasoning
      ? reasoning
          .split("\n")
          .map((l) => l.trim())
          .filter(Boolean)
          .slice(-1)[0] ?? ""
      : "";
    return (
      <div className="assistant-bubble">
        {reasoning && (
          <ThinkingBlock
            entryId={entry.id}
            reasoning={reasoning}
            thinkOpen={thinkOpen}
            isActivelyThinking={isActivelyThinking}
            lastThinkLine={lastThinkLine}
            onToggle={(id) =>
              setExpandedThinking((prev) => ({
                ...prev,
                [id]: !prev[id],
              }))
            }
          />
        )}
        {visible && <div style={{ whiteSpace: "pre-wrap" }}>{visible}</div>}
        {!visible && entry.streaming && !reasoning && (
          <span className="cursor-blink" style={{ color: "var(--text-muted)" }}>
            ▋
          </span>
        )}
        {!entry.streaming && (visible || entry.model || entry.durationMs != null || entry.totalTokens != null) && (
          <div className="assistant-meta-bar">
            {visible && (
              <button
                type="button"
                className="assistant-copy-btn"
                title="Yanıtı kopyala"
                aria-label="Yanıtı kopyala"
                onClick={() => handleCopyAssistant(entry.id, visible)}
              >
                {copiedMsgId === entry.id ? (
                  <>
                    <Check size={12} style={{ color: "var(--emerald-text)" }} />
                    <span>Kopyalandı</span>
                  </>
                ) : (
                  <Copy size={12} />
                )}
              </button>
            )}
            {entry.model && (
              <span className="mono assistant-meta-chip">{entry.model}</span>
            )}
            {entry.durationMs != null && entry.durationMs > 0 && (
              <span className="mono assistant-meta-chip">
                {formatDuration(entry.durationMs)}
              </span>
            )}
            {entry.totalTokens != null && entry.totalTokens > 0 && (
              <span className="mono assistant-meta-chip">
                {entry.totalTokens.toLocaleString()} tok
              </span>
            )}
          </div>
        )}
      </div>
    );
  }

  if (entry.kind === "notice") {
    return (
      <div
        className={`notice-line ${entry.level === "err" ? "error" : ""}`}
      >
        {entry.text}
      </div>
    );
  }

  return (
    <ToolCallBlock
      entry={entry}
      expandedTools={expandedTools}
      setExpandedTools={setExpandedTools}
      diffDisplayMode={diffDisplayMode}
      setDiffDisplayMode={setDiffDisplayMode}
      snapshots={snapshots}
      resolveTaskIdForShellEntry={resolveTaskIdForShellEntry}
      onOpenTerminalTask={onOpenTerminalTask}
      onOpenFileInCode={onOpenFileInCode}
      onOpenReviewDrawer={onOpenReviewDrawer}
    />
  );
}
