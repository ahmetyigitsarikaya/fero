//! General & Workspace settings section.

import type { Dispatch, SetStateAction } from "react";
import type { UiPreferences } from "../../lib/protocol";
import { PROFILES, type FullConfigWithVoice } from "./types";

export interface GeneralSectionProps {
  draft: FullConfigWithVoice;
  setDraft: Dispatch<SetStateAction<FullConfigWithVoice>>;
  uiPrefs: UiPreferences;
  onSetUiPrefs: (patch: Partial<UiPreferences>) => void;
}

export function GeneralSection({
  draft,
  setDraft,
  uiPrefs,
  onSetUiPrefs,
}: GeneralSectionProps) {
  return (
            <>
              <section className="card-surface settings-card">
                <h3 className="settings-card-title">General &amp; Workspace</h3>
                <p className="settings-card-desc">
                  Default workspace behavior and config file locations for this project.
                </p>

                <div className="settings-row">
                  <div>
                    <div className="settings-row-label">Default Permission Profile</div>
                    <div className="settings-row-help">
                      Applied automatically when starting a new session.
                    </div>
                  </div>
                  <div className="segmented-track" role="radiogroup" aria-label="Default permission profile">
                    {PROFILES.map((p) => (
                      <button
                        key={p}
                        type="button"
                        role="radio"
                        aria-checked={draft.general.default_profile === p}
                        className={`profile-btn ${
                          draft.general.default_profile === p ? `active-${p}` : ""
                        }`}
                        onClick={() =>
                          setDraft((prev) => ({
                            ...prev,
                            general: { ...prev.general, default_profile: p },
                          }))
                        }
                      >
                        {p.toUpperCase()}
                      </button>
                    ))}
                  </div>
                </div>

                <div className="settings-row">
                  <div>
                    <label htmlFor="cfg-auto-seed" className="settings-row-label">
                      Auto-seed workspace skills on project add
                    </label>
                    <div className="settings-row-help">
                      Copies baseline skill definitions into .fero/skills when adding a new folder.
                    </div>
                  </div>
                  <label className="switch-control" htmlFor="cfg-auto-seed">
                    <input
                      id="cfg-auto-seed"
                      type="checkbox"
                      role="switch"
                      checked={draft.general.auto_seed_skills_on_project_add}
                      onChange={(e) =>
                        setDraft((prev) => ({
                          ...prev,
                          general: {
                            ...prev.general,
                            auto_seed_skills_on_project_add: e.target.checked,
                          },
                        }))
                      }
                    />
                    <span className="switch-track" aria-hidden="true" />
                  </label>
                </div>

                <div className="settings-kv-grid mono">
                  <div>
                    <span className="diag-label">Workspace Root</span>
                    <div className="settings-path-val">{draft.general.workspace_root || "—"}</div>
                  </div>
                  <div>
                    <span className="diag-label">Project Config</span>
                    <div className="settings-path-val">{draft.general.project_config_path || "—"}</div>
                  </div>
                  <div>
                    <span className="diag-label">Global Config</span>
                    <div className="settings-path-val">{draft.general.global_config_path || "—"}</div>
                  </div>
                </div>
              </section>

              <section className="card-surface settings-card">
                <h3 className="settings-card-title">UI Preferences (Local)</h3>
                <p className="settings-card-desc">
                  Saved immediately in your local workbench browser profile.
                </p>

                <div className="settings-row">
                  <div>
                    <label htmlFor="pref-follow-edits" className="settings-row-label">
                      Follow AI Edits
                    </label>
                    <div className="settings-row-help">
                      Automatically switch the center editor to files while the agent writes them.
                    </div>
                  </div>
                  <label className="switch-control" htmlFor="pref-follow-edits">
                    <input
                      id="pref-follow-edits"
                      type="checkbox"
                      role="switch"
                      checked={uiPrefs.followAiEdits}
                      onChange={(e) => onSetUiPrefs({ followAiEdits: e.target.checked })}
                    />
                    <span className="switch-track" aria-hidden="true" />
                  </label>
                </div>

                <div className="settings-row">
                  <div>
                    <label htmlFor="pref-auto-scroll" className="settings-row-label">
                      Auto-scroll Chat
                    </label>
                    <div className="settings-row-help">
                      Keep the chat stream pinned to the latest token as responses arrive.
                    </div>
                  </div>
                  <label className="switch-control" htmlFor="pref-auto-scroll">
                    <input
                      id="pref-auto-scroll"
                      type="checkbox"
                      role="switch"
                      checked={uiPrefs.autoScrollChat}
                      onChange={(e) => onSetUiPrefs({ autoScrollChat: e.target.checked })}
                    />
                    <span className="switch-track" aria-hidden="true" />
                  </label>
                </div>

                <div className="settings-row">
                  <div>
                    <label htmlFor="pref-expand-reasoning" className="settings-row-label">
                      Show Reasoning Expanded by Default
                    </label>
                    <div className="settings-row-help">
                      Open thinking blocks automatically instead of collapsing them.
                    </div>
                  </div>
                  <label className="switch-control" htmlFor="pref-expand-reasoning">
                    <input
                      id="pref-expand-reasoning"
                      type="checkbox"
                      role="switch"
                      checked={uiPrefs.expandReasoningByDefault}
                      onChange={(e) =>
                        onSetUiPrefs({ expandReasoningByDefault: e.target.checked })
                      }
                    />
                    <span className="switch-track" aria-hidden="true" />
                  </label>
                </div>

                <div className="settings-row">
                  <div>
                    <div className="settings-row-label">Chat Density</div>
                    <div className="settings-row-help">
                      Adjust vertical spacing between messages and tool cards.
                    </div>
                  </div>
                  <div className="segmented-track" role="radiogroup" aria-label="Chat density">
                    {(["comfortable", "compact"] as const).map((density) => (
                      <button
                        key={density}
                        type="button"
                        role="radio"
                        aria-checked={uiPrefs.chatDensity === density}
                        className={`segmented-btn ${
                          uiPrefs.chatDensity === density ? "active" : ""
                        }`}
                        onClick={() => onSetUiPrefs({ chatDensity: density })}
                      >
                        {density === "comfortable" ? "Comfortable" : "Compact"}
                      </button>
                    ))}
                  </div>
                </div>
              </section>
            </>
  );
}
