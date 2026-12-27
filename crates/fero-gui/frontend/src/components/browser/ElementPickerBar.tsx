//! Element picker confirmation bar showing picked DOM selector and "Insert into Chat" action.

import type { Dispatch, SetStateAction } from "react";
import { Check, Crosshair, Loader2, MessageSquarePlus, X } from "lucide-react";
import type { BrowserPickElementResult } from "../../lib/rpcClient";
import type { BrowserSandboxState } from "../../store/useFeroStore";

export interface ElementPickerBarProps {
  browser: BrowserSandboxState;
  pickMode: boolean;
  picking: boolean;
  pickedElement: BrowserPickElementResult | null;
  setPickedElement: Dispatch<SetStateAction<BrowserPickElementResult | null>>;
  insertedFeedback: boolean;
  onInsertIntoChat?: (snippet: string) => void;
  onInsertPickedElement: () => void;
}

export function ElementPickerBar({
  browser,
  pickMode,
  picking,
  pickedElement,
  setPickedElement,
  insertedFeedback,
  onInsertIntoChat,
  onInsertPickedElement,
}: ElementPickerBarProps) {
  const handleInsertPickedElement = onInsertPickedElement;
  return (
    <>
      {/* Element Picker Confirmation Bar */}
      {browser.active && (pickMode || picking || pickedElement) && (
        <div
          role="status"
          aria-live="polite"
          style={{
            display: "flex",
            alignItems: "center",
            justifyContent: "space-between",
            gap: 10,
            padding: "7px 12px",
            backgroundColor: "rgba(14, 165, 233, 0.1)",
            borderBottom: "1px solid var(--border-accent)",
            fontSize: 12,
            flexShrink: 0,
            minWidth: 0,
          }}
        >
          {picking ? (
            <div style={{ display: "flex", alignItems: "center", gap: 7, color: "var(--accent-cyan)" }}>
              <Loader2 size={13} className="spin" />
              <span>Öğe inceleniyor...</span>
            </div>
          ) : pickedElement && pickedElement.found ? (
            <>
              <div
                style={{
                  display: "flex",
                  alignItems: "center",
                  gap: 8,
                  minWidth: 0,
                  flex: 1,
                }}
              >
                {pickedElement.tag && (
                  <span
                    className="mono"
                    style={{
                      padding: "1px 6px",
                      borderRadius: 4,
                      backgroundColor: "var(--bg-canvas)",
                      border: "1px solid var(--border-accent)",
                      color: "var(--accent-cyan)",
                      fontSize: 11,
                      fontWeight: 600,
                      flexShrink: 0,
                    }}
                  >
                    &lt;{pickedElement.tag.toLowerCase()}&gt;
                  </span>
                )}
                <code
                  className="mono"
                  title={pickedElement.selector || ""}
                  style={{
                    color: "var(--text-primary)",
                    fontSize: 11.5,
                    overflow: "hidden",
                    textOverflow: "ellipsis",
                    whiteSpace: "nowrap",
                    maxWidth: 260,
                  }}
                >
                  {pickedElement.selector || "(seçici yok)"}
                </code>
                {(pickedElement.text ||
                  pickedElement.aria_label ||
                  pickedElement.outer_html_excerpt) && (
                  <span
                    title={
                      pickedElement.text ||
                      pickedElement.aria_label ||
                      pickedElement.outer_html_excerpt
                    }
                    style={{
                      color: "var(--text-secondary)",
                      fontSize: 11.5,
                      overflow: "hidden",
                      textOverflow: "ellipsis",
                      whiteSpace: "nowrap",
                      minWidth: 0,
                    }}
                  >
                    &ldquo;
                    {(
                      pickedElement.text ||
                      pickedElement.aria_label ||
                      pickedElement.outer_html_excerpt ||
                      ""
                    )
                      .replace(/\s+/g, " ")
                      .trim()}
                    &rdquo;
                  </span>
                )}
              </div>

              <div style={{ display: "flex", alignItems: "center", gap: 6, flexShrink: 0 }}>
                <button
                  type="button"
                  disabled={!onInsertIntoChat}
                  onClick={handleInsertPickedElement}
                  style={{
                    display: "inline-flex",
                    alignItems: "center",
                    gap: 5,
                    height: 26,
                    padding: "0 10px",
                    borderRadius: "var(--radius-sm)",
                    border: insertedFeedback
                      ? "1px solid var(--emerald-border)"
                      : "1px solid var(--border-accent)",
                    backgroundColor: insertedFeedback
                      ? "var(--emerald-bg)"
                      : "var(--bg-active)",
                    color: insertedFeedback ? "var(--emerald)" : "var(--accent-cyan)",
                    fontSize: 11.5,
                    fontWeight: 600,
                    whiteSpace: "nowrap",
                  }}
                >
                  {insertedFeedback ? (
                    <Check size={12} strokeWidth={2.2} />
                  ) : (
                    <MessageSquarePlus size={12} strokeWidth={1.8} />
                  )}
                  <span>{insertedFeedback ? "Eklendi" : "Sohbete Ekle"}</span>
                </button>
                <button
                  type="button"
                  aria-label="Seçimi temizle"
                  title="Seçimi temizle"
                  onClick={() => setPickedElement(null)}
                  style={{
                    display: "inline-flex",
                    alignItems: "center",
                    justifyContent: "center",
                    width: 24,
                    height: 24,
                    borderRadius: 4,
                    color: "var(--text-secondary)",
                  }}
                >
                  <X size={13} />
                </button>
              </div>
            </>
          ) : pickedElement && !pickedElement.found ? (
            <>
              <span style={{ color: "var(--text-secondary)" }}>
                Bu noktada seçilebilir öğe bulunamadı. Başka bir öğeye tıkla.
              </span>
              <button
                type="button"
                aria-label="Bildirimi kapat"
                onClick={() => setPickedElement(null)}
                style={{
                  display: "inline-flex",
                  alignItems: "center",
                  justifyContent: "center",
                  width: 24,
                  height: 24,
                  color: "var(--text-secondary)",
                }}
              >
                <X size={13} />
              </button>
            </>
          ) : (
            <div style={{ display: "flex", alignItems: "center", gap: 7, color: "var(--accent-cyan)" }}>
              <Crosshair size={13} />
              <span>Öğe seçme modu aktif — incelemek için sayfadaki herhangi bir öğeye tıkla.</span>
            </div>
          )}
        </div>
      )}


    </>
  );
}
