//! Pinned bottom sidebar footer showing Settings, Daemon, and Brain status.

import { Brain, Settings } from "lucide-react";
import type { ProjectEntry } from "../../lib/protocol";
import type { ActiveModalView, FeroWorkbenchState } from "../../store/useFeroStore";
import type { SettingsSection } from "../SettingsView";

export interface StatusFooterProps {
  state: FeroWorkbenchState;
  onOpenModal: (view: ActiveModalView, section?: SettingsSection) => void;
  onSelectProject: (project: ProjectEntry) => Promise<void>;
}

export function StatusFooter({ state, onOpenModal, onSelectProject }: StatusFooterProps) {
  return (
            <div className="sidebar-footer">
              <button
                type="button"
                className={`sidebar-nav-item ${
                  state.activeModalView === "settings" ? "active" : ""
                }`}
                onClick={() => onOpenModal("settings")}
              >
                <Settings size={13} strokeWidth={1.7} />
                <span>Settings</span>
              </button>

              <div className="sidebar-status-strip mono">
                <span className="sidebar-status-item">
                  <span
                    className={`status-dot ${
                      state.connectionState === "connected" ? "online" : "offline"
                    }`}
                  />
                  {state.connectionState === "connected" ? (
                    "Daemon"
                  ) : (
                    <button
                      type="button"
                      style={{ color: "var(--amber)", fontSize: 10.5 }}
                      disabled={!state.activeProject}
                      onClick={() => {
                        if (state.activeProject) void onSelectProject(state.activeProject);
                      }}
                    >
                      Reconnect
                    </button>
                  )}
                </span>

                <button
                  type="button"
                  className="sidebar-status-item"
                  title={
                    state.brainMemory.connected
                      ? `Brain Memory active (${state.brainMemory.server_id ?? "mcp"})`
                      : "Brain Memory offline"
                  }
                  onClick={() => onOpenModal("capabilities")}
                >
                  <Brain
                    size={11}
                    style={{
                      color: state.brainMemory.connected
                        ? "var(--emerald)"
                        : "var(--text-muted)",
                    }}
                  />
                  <span>Brain: {state.brainMemory.connected ? "Active" : "Offline"}</span>
                </button>
              </div>
            </div>
  );
}
