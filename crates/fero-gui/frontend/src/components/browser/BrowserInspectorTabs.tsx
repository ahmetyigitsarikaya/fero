//! Collapsible Console & Network inspector drawer for BrowserSandboxPanel.

import type { Dispatch, SetStateAction } from "react";
import { AlertCircle, Network, Terminal, Trash2 } from "lucide-react";
import type { BrowserSandboxState } from "../../store/useFeroStore";
import { consoleLevelStyle, formatConsoleTime, networkStatusStyle } from "./browserUtils";

export interface BrowserInspectorTabsProps {
  browser: BrowserSandboxState;
  consoleOpen: boolean;
  devtoolsTab: "console" | "network";
  setDevtoolsTab: Dispatch<SetStateAction<"console" | "network">>;
  totalErrorCount: number;
  onClearConsole: () => void;
  onClearNetwork: () => void;
}

export function BrowserInspectorTabs({
  browser,
  consoleOpen,
  devtoolsTab,
  setDevtoolsTab,
  totalErrorCount,
  onClearConsole,
  onClearNetwork,
}: BrowserInspectorTabsProps) {
  return (
    <>
      {/* Collapsible Console & Network Drawer */}
      {consoleOpen && (
        <section
          id="browser-sandbox-console"
          aria-label="Tarayıcı konsol ve ağ kayıtları"
          style={{
            height: 220,
            display: "flex",
            flexDirection: "column",
            backgroundColor: "var(--bg-panel)",
            borderTop: "1px solid var(--border-strong)",
            flexShrink: 0,
          }}
        >
          <div
            style={{
              display: "flex",
              alignItems: "center",
              justifyContent: "space-between",
              padding: "5px 12px",
              borderBottom: "1px solid var(--border-hairline)",
              fontSize: 11.5,
              color: "var(--text-secondary)",
              gap: 8,
            }}
          >
            <div style={{ display: "flex", alignItems: "center", gap: 6, flexWrap: "wrap" }}>
              <div
                role="tablist"
                aria-label="Geliştirici araçları sekmeleri"
                style={{ display: "inline-flex", alignItems: "center", gap: 4 }}
              >
                <button
                  type="button"
                  role="tab"
                  aria-selected={devtoolsTab === "console"}
                  onClick={() => setDevtoolsTab("console")}
                  style={{
                    display: "inline-flex",
                    alignItems: "center",
                    gap: 5,
                    height: 24,
                    padding: "0 8px",
                    borderRadius: 4,
                    fontSize: 11.5,
                    fontWeight: devtoolsTab === "console" ? 600 : 500,
                    border:
                      devtoolsTab === "console"
                        ? "1px solid var(--border-accent)"
                        : "1px solid transparent",
                    backgroundColor:
                      devtoolsTab === "console" ? "var(--bg-active)" : "transparent",
                    color:
                      devtoolsTab === "console"
                        ? "var(--text-primary)"
                        : "var(--text-secondary)",
                  }}
                >
                  <Terminal size={11} />
                  <span>Konsol ({browser.consoleEvents.length})</span>
                </button>

                <button
                  type="button"
                  role="tab"
                  aria-selected={devtoolsTab === "network"}
                  onClick={() => setDevtoolsTab("network")}
                  style={{
                    display: "inline-flex",
                    alignItems: "center",
                    gap: 5,
                    height: 24,
                    padding: "0 8px",
                    borderRadius: 4,
                    fontSize: 11.5,
                    fontWeight: devtoolsTab === "network" ? 600 : 500,
                    border:
                      devtoolsTab === "network"
                        ? "1px solid var(--border-accent)"
                        : "1px solid transparent",
                    backgroundColor:
                      devtoolsTab === "network" ? "var(--bg-active)" : "transparent",
                    color:
                      devtoolsTab === "network"
                        ? "var(--text-primary)"
                        : "var(--text-secondary)",
                  }}
                >
                  <Network size={11} />
                  <span>Ağ ({browser.networkEvents.length})</span>
                </button>
              </div>

              {totalErrorCount > 0 && (
                <span
                  className="mono"
                  style={{
                    display: "inline-flex",
                    alignItems: "center",
                    gap: 4,
                    color: "var(--crimson-text)",
                    fontSize: 11,
                    marginLeft: 4,
                  }}
                >
                  <AlertCircle size={11} />
                  {browser.consoleErrorCount} konsol / {browser.networkErrorCount} ağ
                  hatası
                </span>
              )}
            </div>

            <button
              type="button"
              onClick={devtoolsTab === "console" ? onClearConsole : onClearNetwork}
              disabled={
                devtoolsTab === "console"
                  ? browser.consoleEvents.length === 0
                  : browser.networkEvents.length === 0
              }
              aria-label={
                devtoolsTab === "console"
                  ? "Konsol kayıtlarını temizle"
                  : "Ağ kayıtlarını temizle"
              }
              style={{
                display: "inline-flex",
                alignItems: "center",
                gap: 4,
                height: 24,
                padding: "0 8px",
                borderRadius: 4,
                border: "1px solid var(--border-hairline)",
                color: "var(--text-secondary)",
                fontSize: 11,
                opacity: (
                  devtoolsTab === "console"
                    ? browser.consoleEvents.length === 0
                    : browser.networkEvents.length === 0
                )
                  ? 0.45
                  : 1,
              }}
            >
              <Trash2 size={11} />
              <span>Temizle</span>
            </button>
          </div>

          <div
            className="mono"
            style={{
              flex: 1,
              overflowY: "auto",
              padding: "6px 10px",
              display: "flex",
              flexDirection: "column",
              gap: 4,
              fontSize: 11.5,
            }}
          >
            {devtoolsTab === "console" ? (
              browser.consoleEvents.length === 0 ? (
                <div
                  style={{
                    padding: "16px 4px",
                    color: "var(--text-muted)",
                    fontFamily: "var(--font-sans)",
                    fontSize: 12,
                  }}
                >
                  Henüz konsol kaydı yok.
                </div>
              ) : (
                browser.consoleEvents.map((entry) => {
                  const badge = consoleLevelStyle(entry.level);
                  return (
                    <div
                      key={entry.id}
                      style={{
                        display: "grid",
                        gridTemplateColumns: "62px 44px 1fr",
                        alignItems: "baseline",
                        gap: 8,
                        padding: "3px 4px",
                        borderBottom: "1px solid rgba(255, 255, 255, 0.04)",
                      }}
                    >
                      <span style={{ color: "var(--text-muted)", fontSize: 10.5 }}>
                        {formatConsoleTime(entry.timestamp_ms)}
                      </span>
                      <span
                        style={{
                          display: "inline-block",
                          textAlign: "center",
                          padding: "1px 4px",
                          borderRadius: 3,
                          fontSize: 10,
                          fontWeight: 600,
                          color: badge.color,
                          backgroundColor: badge.bg,
                        }}
                      >
                        {badge.label}
                      </span>
                      <div style={{ minWidth: 0, wordBreak: "break-word" }}>
                        <span style={{ color: "var(--text-primary)" }}>
                          {entry.text}
                        </span>
                        {entry.source && (
                          <span
                            style={{
                              marginLeft: 8,
                              color: "var(--text-muted)",
                              fontSize: 10.5,
                            }}
                          >
                            {entry.source}
                          </span>
                        )}
                      </div>
                    </div>
                  );
                })
              )
            ) : browser.networkEvents.length === 0 ? (
              <div
                style={{
                  padding: "16px 4px",
                  color: "var(--text-muted)",
                  fontFamily: "var(--font-sans)",
                  fontSize: 12,
                }}
              >
                Henüz ağ isteği kaydı yok.
              </div>
            ) : (
              browser.networkEvents.map((entry) => {
                const statusBadge = networkStatusStyle(entry);
                return (
                  <div
                    key={entry.id}
                    style={{
                      display: "grid",
                      gridTemplateColumns: "58px 46px 42px 1fr",
                      alignItems: "baseline",
                      gap: 8,
                      padding: "3px 4px",
                      borderBottom: "1px solid rgba(255, 255, 255, 0.04)",
                    }}
                  >
                    <span style={{ color: "var(--text-muted)", fontSize: 10.5 }}>
                      {formatConsoleTime(entry.timestamp_ms)}
                    </span>
                    <span
                      style={{
                        color: "var(--accent-cyan)",
                        fontSize: 10.5,
                        fontWeight: 600,
                      }}
                    >
                      {entry.method.toUpperCase()}
                    </span>
                    <span
                      style={{
                        display: "inline-block",
                        textAlign: "center",
                        padding: "1px 4px",
                        borderRadius: 3,
                        fontSize: 10,
                        fontWeight: 600,
                        color: statusBadge.color,
                        backgroundColor: statusBadge.bg,
                      }}
                    >
                      {statusBadge.label}
                    </span>
                    <div
                      style={{
                        minWidth: 0,
                        display: "flex",
                        alignItems: "baseline",
                        gap: 8,
                      }}
                    >
                      <span
                        title={entry.url}
                        style={{
                          color: "var(--text-primary)",
                          overflow: "hidden",
                          textOverflow: "ellipsis",
                          whiteSpace: "nowrap",
                          minWidth: 0,
                          flex: 1,
                        }}
                      >
                        {entry.url}
                      </span>
                      {entry.error_text && (
                        <span
                          title={entry.error_text}
                          style={{
                            color: "var(--crimson-text)",
                            fontSize: 10.5,
                            whiteSpace: "nowrap",
                            flexShrink: 0,
                          }}
                        >
                          {entry.error_text}
                        </span>
                      )}
                    </div>
                  </div>
                );
              })
            )}
          </div>
        </section>
      )}
    </>
  );
}
