//! Composer model picker pill and grouped provider/model popover.

import type { Dispatch, RefObject, SetStateAction } from "react";
import { Brain, Check, ChevronDown, Cpu } from "lucide-react";
import type { ModelOption, ProviderModelEntry, ThinkLevel } from "../../lib/protocol";
import { formatContextShort } from "./chatUtils";

export interface ModelPickerPopoverProps {
  modelPickerRef: RefObject<HTMLDivElement>;
  modelPickerOpen: boolean;
  setModelPickerOpen: Dispatch<SetStateAction<boolean>>;
  connected: boolean;
  groupedEnabledModels: { provider: ModelOption; models: ProviderModelEntry[] }[];
  shortModelLabel: string;
  visibleThinkLevels: { value: ThinkLevel; label: string }[];
  thinkLevel: ThinkLevel;
  activeProvider: string;
  activeModel: string;
  onSelectModel?: (provider: string, model?: string) => void | Promise<void>;
  onOpenModelsModal: () => void;
}

export function ModelPickerPopover({
  modelPickerRef,
  modelPickerOpen,
  setModelPickerOpen,
  connected,
  groupedEnabledModels,
  shortModelLabel,
  visibleThinkLevels,
  thinkLevel,
  activeProvider,
  activeModel,
  onSelectModel,
  onOpenModelsModal,
}: ModelPickerPopoverProps) {
  return (
                <div className="composer-model-picker-wrap" ref={modelPickerRef}>
                  <button
                    type="button"
                    className="pill mono composer-model-pill"
                    disabled={!connected}
                    onClick={() => {
                      if (groupedEnabledModels.length > 0 && onSelectModel) {
                        setModelPickerOpen((v) => !v);
                      } else {
                        onOpenModelsModal();
                      }
                    }}
                    title="Switch provider or model"
                    aria-haspopup="menu"
                    aria-expanded={modelPickerOpen}
                  >
                    <Cpu size={12} style={{ color: "var(--accent-cyan)", flexShrink: 0 }} />
                    <span style={{ overflow: "hidden", textOverflow: "ellipsis", maxWidth: 220 }}>
                      {shortModelLabel}
                      {visibleThinkLevels.length > 0 ? ` · ${thinkLevel}` : ""}
                    </span>
                    <ChevronDown size={11} style={{ flexShrink: 0, opacity: 0.7 }} />
                  </button>

                  {modelPickerOpen && (
                    <div className="composer-model-popover" role="menu">
                      <div className="composer-model-popover-list">
                        {groupedEnabledModels.map(({ provider, models }) => (
                          <div key={provider.id} className="composer-model-group">
                            <div className="composer-model-group-head mono">
                              <span>{provider.id}</span>
                              <span style={{ color: "var(--text-muted)", fontSize: 10 }}>
                                {provider.kind}
                              </span>
                            </div>
                            {models.map((m) => {
                              const isCurrent =
                                (activeProvider === provider.id ||
                                  activeProvider === provider.provider) &&
                                activeModel === m.id;
                              const ctx = formatContextShort(m.context_window);
                              return (
                                <button
                                  key={`${provider.id}:${m.id}`}
                                  type="button"
                                  role="menuitem"
                                  className={`composer-model-option ${isCurrent ? "active" : ""}`}
                                  onClick={() => {
                                    setModelPickerOpen(false);
                                    void onSelectModel?.(provider.id, m.id);
                                  }}
                                >
                                  <span
                                    className="mono"
                                    style={{
                                      overflow: "hidden",
                                      textOverflow: "ellipsis",
                                      whiteSpace: "nowrap",
                                      flex: 1,
                                      textAlign: "left",
                                    }}
                                  >
                                    {m.id}
                                  </span>
                                  <span
                                    style={{
                                      display: "inline-flex",
                                      alignItems: "center",
                                      gap: 5,
                                      flexShrink: 0,
                                    }}
                                  >
                                    {ctx && (
                                      <span className="mono" style={{ fontSize: 10, color: "var(--text-muted)" }}>
                                        {ctx}
                                      </span>
                                    )}
                                    {m.supports_thinking && (
                                      <Brain size={11} style={{ color: "var(--accent-cyan)" }} />
                                    )}
                                    {isCurrent && (
                                      <Check size={12} style={{ color: "var(--accent-cyan)" }} />
                                    )}
                                  </span>
                                </button>
                              );
                            })}
                          </div>
                        ))}
                      </div>
                      <div className="composer-model-popover-foot">
                        <button
                          type="button"
                          className="btn"
                          style={{ width: "100%", fontSize: 11.5 }}
                          onClick={() => {
                            setModelPickerOpen(false);
                            onOpenModelsModal();
                          }}
                        >
                          Manage Providers &amp; Models...
                        </button>
                      </div>
                    </div>
                  )}
                </div>
  );
}
