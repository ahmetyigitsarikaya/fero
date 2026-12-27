//! Collapsible reasoning/thinking accordion block for assistant messages.

import { Brain, ChevronDown, ChevronRight } from "lucide-react";

export interface ThinkingBlockProps {
  entryId: string;
  reasoning: string;
  thinkOpen: boolean;
  isActivelyThinking: boolean;
  lastThinkLine: string;
  onToggle: (entryId: string) => void;
}

export function ThinkingBlock({
  entryId,
  reasoning,
  thinkOpen,
  isActivelyThinking,
  lastThinkLine,
  onToggle,
}: ThinkingBlockProps) {
  return (
    <div className="thinking-accordion">
      <button
        type="button"
        className="thinking-header"
        aria-expanded={thinkOpen}
        onClick={() => onToggle(entryId)}
      >
        {thinkOpen ? <ChevronDown size={12} /> : <ChevronRight size={12} />}
        <Brain size={12} style={{ color: "var(--accent-cyan)" }} />
        <span>{isActivelyThinking ? "Thinking..." : "Thought"}</span>
        {!thinkOpen && lastThinkLine && (
          <span
            className="mono"
            style={{
              marginLeft: 4,
              color: "var(--text-muted)",
              fontWeight: 400,
              overflow: "hidden",
              textOverflow: "ellipsis",
              whiteSpace: "nowrap",
              maxWidth: 380,
            }}
          >
            {lastThinkLine}
          </span>
        )}
      </button>
      {thinkOpen && <div className="thinking-body">{reasoning}</div>}
    </div>
  );
}
