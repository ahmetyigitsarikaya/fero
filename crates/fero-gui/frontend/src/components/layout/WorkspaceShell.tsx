//! Left collapsible navigation sidebar: project switcher, nav links, and session list.

import type { Dispatch, RefObject, SetStateAction } from "react";
import {
  ChevronDown,
  FolderOpen,
  FolderPlus,
  GitBranch,
  Globe,
  History,
  PanelLeftClose,
  Plus,
  Puzzle,
  Search,
  Stethoscope,
  Trash2,
  Zap,
} from "lucide-react";
import type { ProjectEntry } from "../../lib/protocol";
import * as tauriBridge from "../../lib/tauriBridge";
import type { ActiveModalView, FeroWorkbenchState } from "../../store/useFeroStore";
import { openRightDrawer } from "../../store/useFeroStore";
import type { SettingsSection } from "../SettingsView";
import { StatusFooter } from "./StatusFooter";

function formatRelativeTime(iso: string): string {
  const ts = Date.parse(iso);
  if (Number.isNaN(ts)) return "";
  const diffSec = Math.max(0, Math.floor((Date.now() - ts) / 1000));
  if (diffSec < 60) return "now";
  const mins = Math.floor(diffSec / 60);
  if (mins < 60) return `${mins}m`;
  const hours = Math.floor(mins / 60);
  if (hours < 24) return `${hours}h`;
  const days = Math.floor(hours / 24);
  return `${days}d`;
}

export interface WorkspaceShellProps {
  state: FeroWorkbenchState;
  setState: Dispatch<SetStateAction<FeroWorkbenchState>>;
  projectPopRef: RefObject<HTMLDivElement>;
  projectMenuOpen: boolean;
  setProjectMenuOpen: Dispatch<SetStateAction<boolean>>;
  seedSkills: boolean;
  setSeedSkills: Dispatch<SetStateAction<boolean>>;
  sessionSearch: string;
  setSessionSearch: Dispatch<SetStateAction<string>>;
  runningSubagentsCount: number;
  activeSessions: FeroWorkbenchState["sessions"];
  idleSessions: FeroWorkbenchState["sessions"];
  filteredSessions: FeroWorkbenchState["sessions"];
  onAddProject: (seed?: boolean) => Promise<void>;
  onRemoveProject: (id: string) => Promise<void>;
  onNewSession: () => Promise<void>;
  onSelectSession: (sessionId: string) => Promise<void>;
  onOpenModal: (view: ActiveModalView, section?: SettingsSection) => void;
  onSelectProject: (project: ProjectEntry) => Promise<void>;
  onToggleBrowserDrawer: () => void;
  onToggleHistoryDrawer: () => void;
}

export function WorkspaceShell({
  state,
  setState,
  projectPopRef,
  projectMenuOpen,
  setProjectMenuOpen,
  seedSkills,
  setSeedSkills,
  sessionSearch,
  setSessionSearch,
  runningSubagentsCount,
  activeSessions,
  idleSessions,
  filteredSessions,
  onAddProject,
  onRemoveProject,
  onNewSession,
  onSelectSession,
  onOpenModal,
  onSelectProject,
  onToggleBrowserDrawer,
  onToggleHistoryDrawer,
}: WorkspaceShellProps) {
  if (state.leftPanelCollapsed) return null;

  return (
          <aside className="left-sidebar" aria-label="Workspace navigation and sessions">
            {/* Top Mini-Toolbar */}
            <div className="sidebar-top">
              <div className="sidebar-brand-row">
                <div className="brand-chip">
                  <span className="brand-mark-dot" aria-hidden="true" />
                  <span>FERO</span>
                </div>
                <button
                  type="button"
                  className="icon-btn"
                  title="Collapse sidebar"
                  aria-label="Collapse sidebar"
                  onClick={() =>
                    setState((prev) => ({ ...prev, leftPanelCollapsed: true }))
                  }
                >
                  <PanelLeftClose size={14} strokeWidth={1.7} />
                </button>
              </div>

              {/* Project Switcher Dropdown */}
              <div className="project-dropdown-wrap" ref={projectPopRef} style={{ width: "100%" }}>
                <button
                  type="button"
                  className="sidebar-project-btn"
                  aria-haspopup="menu"
                  aria-expanded={projectMenuOpen}
                  onClick={() => setProjectMenuOpen((v) => !v)}
                >
                  <span
                    className={`status-dot ${
                      state.connectionState === "connected" ? "online" : "offline"
                    }`}
                  />
                  <span className="sidebar-project-name">
                    {state.activeProject ? state.activeProject.name : "Select project"}
                  </span>
                  <ChevronDown size={13} strokeWidth={1.7} style={{ flexShrink: 0 }} />
                </button>

                {projectMenuOpen && (
                  <div className="project-popover" role="menu" style={{ width: 280 }}>
                    <div
                      style={{
                        maxHeight: 220,
                        overflowY: "auto",
                        display: "flex",
                        flexDirection: "column",
                        gap: 2,
                      }}
                    >
                      {state.projects.length === 0 ? (
                        <div style={{ padding: "8px", fontSize: 12, color: "var(--text-muted)" }}>
                          No projects added yet.
                        </div>
                      ) : (
                        state.projects.map((proj) => {
                          const isActive = state.activeProject?.id === proj.id;
                          return (
                            <div
                              key={proj.id}
                              style={{
                                display: "flex",
                                alignItems: "center",
                                gap: 4,
                                borderRadius: 6,
                                backgroundColor: isActive ? "var(--bg-active)" : "transparent",
                              }}
                            >
                              <button
                                type="button"
                                className="tree-row"
                                style={{
                                  flex: 1,
                                  color: isActive ? "var(--accent-cyan)" : undefined,
                                }}
                                onClick={() => {
                                  setProjectMenuOpen(false);
                                  void onSelectProject(proj);
                                }}
                              >
                                <span
                                  className={`status-dot ${
                                    proj.daemon_running ? "online" : "offline"
                                  }`}
                                />
                                <div style={{ minWidth: 0, overflow: "hidden" }}>
                                  <div style={{ fontWeight: 500, fontSize: 12 }}>{proj.name}</div>
                                  <div
                                    className="mono"
                                    style={{
                                      fontSize: 10,
                                      color: "var(--text-muted)",
                                      overflow: "hidden",
                                      textOverflow: "ellipsis",
                                    }}
                                  >
                                    {proj.root_path}
                                  </div>
                                </div>
                              </button>
                              <button
                                type="button"
                                className="icon-btn"
                                title="Open in Explorer"
                                aria-label={`Open ${proj.name} in Explorer`}
                                onClick={() => void tauriBridge.openPathInOs(proj.root_path)}
                              >
                                <FolderOpen size={12} />
                              </button>
                              <button
                                type="button"
                                className="icon-btn"
                                title="Remove project"
                                aria-label={`Remove ${proj.name}`}
                                onClick={() => void onRemoveProject(proj.id)}
                              >
                                <Trash2 size={12} />
                              </button>
                            </div>
                          );
                        })
                      )}
                    </div>

                    <div
                      style={{
                        borderTop: "1px solid var(--border-hairline)",
                        paddingTop: 6,
                        display: "flex",
                        flexDirection: "column",
                        gap: 6,
                      }}
                    >
                      <label
                        style={{
                          display: "inline-flex",
                          alignItems: "center",
                          gap: 6,
                          fontSize: 11,
                          color: "var(--text-secondary)",
                          cursor: "pointer",
                        }}
                      >
                        <input
                          type="checkbox"
                          checked={seedSkills}
                          onChange={(e) => setSeedSkills(e.target.checked)}
                        />
                        Seed skills (.fero/skills)
                      </label>
                      <div style={{ display: "flex", gap: 6 }}>
                        <button
                          type="button"
                          className="btn btn-primary"
                          style={{ flex: 1 }}
                          onClick={() => {
                            setProjectMenuOpen(false);
                            void onAddProject(seedSkills);
                          }}
                        >
                          <FolderPlus size={12} />
                          Add Folder...
                        </button>
                        {state.activeProject && (
                          <button
                            type="button"
                            className="btn"
                            title="Open active folder in Explorer"
                            onClick={() => {
                              setProjectMenuOpen(false);
                              if (state.activeProject) {
                                void tauriBridge.openPathInOs(state.activeProject.root_path);
                              }
                            }}
                          >
                            <FolderOpen size={12} />
                          </button>
                        )}
                      </div>
                    </div>
                  </div>
                )}
              </div>

              {/* Session Search Filter */}
              <div className="sidebar-search-wrap">
                <Search size={12} style={{ color: "var(--text-muted)", flexShrink: 0 }} />
                <input
                  type="text"
                  className="sidebar-search-input"
                  value={sessionSearch}
                  onChange={(e) => setSessionSearch(e.target.value)}
                  placeholder="Filter sessions..."
                  aria-label="Filter sessions"
                />
              </div>
            </div>

            {/* Primary Navigation Links */}
            <nav className="sidebar-nav" aria-label="Primary actions">
              <button
                type="button"
                className="sidebar-nav-item primary"
                disabled={state.connectionState !== "connected"}
                onClick={() => void onNewSession()}
              >
                <Plus size={13} strokeWidth={2} />
                <span>New Conversation</span>
              </button>

              <button
                type="button"
                className={`sidebar-nav-item ${
                  state.activeModalView === "automations" ? "active" : ""
                }`}
                onClick={() => onOpenModal("automations")}
              >
                <Zap size={13} strokeWidth={1.7} />
                <span>Automations</span>
                {state.automations.length > 0 && (
                  <span className="sidebar-count mono">{state.automations.length}</span>
                )}
              </button>

              <button
                type="button"
                className={`sidebar-nav-item ${
                  state.activeModalView === "capabilities" ? "active" : ""
                }`}
                onClick={() => onOpenModal("capabilities")}
              >
                <Puzzle size={13} strokeWidth={1.7} />
                <span>Capabilities &amp; MCP</span>
                {state.capabilities.length > 0 && (
                  <span className="sidebar-count mono">{state.capabilities.length}</span>
                )}
              </button>

              <button
                type="button"
                className={`sidebar-nav-item ${
                  state.rightDrawerOpen && state.rightDrawerTab === "swarm" ? "active" : ""
                }`}
                onClick={() => setState((prev) => openRightDrawer(prev, "swarm"))}
              >
                <GitBranch size={13} strokeWidth={1.7} />
                <span>Swarm &amp; Agents</span>
                {runningSubagentsCount > 0 && (
                  <span className="topbar-count-badge mono">{runningSubagentsCount}</span>
                )}
              </button>

              <button
                type="button"
                className={`sidebar-nav-item ${
                  state.rightDrawerOpen && state.rightDrawerTab === "browser" ? "active" : ""
                }`}
                onClick={onToggleBrowserDrawer}
              >
                <Globe size={13} strokeWidth={1.7} />
                <span>Browser Sandbox</span>
                {state.browser.active && (
                  <span
                    aria-label={
                      state.browser.pausedByUser
                        ? "Senin Kontrolünde"
                        : "AI Kontrolünde"
                    }
                    style={{
                      marginLeft: "auto",
                      width: 7,
                      height: 7,
                      borderRadius: "50%",
                      backgroundColor: state.browser.pausedByUser
                        ? "var(--amber)"
                        : "#3b82f6",
                      boxShadow: state.browser.pausedByUser
                        ? "0 0 6px rgba(245, 158, 11, 0.65)"
                        : "0 0 6px rgba(59, 130, 246, 0.7)",
                    }}
                  />
                )}
              </button>

              <button
                type="button"
                className={`sidebar-nav-item ${
                  state.rightDrawerOpen && state.rightDrawerTab === "history" ? "active" : ""
                }`}
                onClick={onToggleHistoryDrawer}
              >
                <History size={13} strokeWidth={1.7} />
                <span>Zaman Makinesi</span>
              </button>

              <button
                type="button"
                className={`sidebar-nav-item ${
                  state.activeModalView === "logs" ? "active" : ""
                }`}
                onClick={() => onOpenModal("logs")}
              >
                <Stethoscope size={13} strokeWidth={1.7} />
                <span>Logs &amp; Doctor</span>
              </button>
            </nav>

            {/* Real Active / Idle Session List */}
            <div className="sidebar-sessions" aria-label="Sessions list">
              {activeSessions.length > 0 && (
                <div className="sidebar-section">
                  <div className="sidebar-section-label">Active</div>
                  {activeSessions.map((sess) => {
                    const isCurrent = sess.id === state.activeSessionId;
                    return (
                      <button
                        key={sess.id}
                        type="button"
                        className={`sidebar-session-row ${isCurrent ? "active" : ""}`}
                        onClick={() => void onSelectSession(sess.id)}
                      >
                        <span
                          className={`status-dot ${isCurrent ? "online" : "offline"}`}
                        />
                        <span className="sidebar-session-id mono">
                          {sess.id.slice(0, 12)}
                        </span>
                        <span className="sidebar-session-time mono">
                          {formatRelativeTime(sess.updated_at)}
                        </span>
                      </button>
                    );
                  })}
                </div>
              )}

              {idleSessions.length > 0 && (
                <div className="sidebar-section">
                  <div className="sidebar-section-label">Idle</div>
                  {idleSessions.map((sess) => (
                    <button
                      key={sess.id}
                      type="button"
                      className="sidebar-session-row"
                      onClick={() => void onSelectSession(sess.id)}
                    >
                      <span className="status-dot offline" />
                      <span className="sidebar-session-id mono">
                        {sess.id.slice(0, 12)}
                      </span>
                      <span className="sidebar-session-time mono">
                        {formatRelativeTime(sess.updated_at)}
                      </span>
                    </button>
                  ))}
                </div>
              )}

              {filteredSessions.length === 0 && (
                <div style={{ padding: "12px 10px", fontSize: 11.5, color: "var(--text-muted)" }}>
                  {state.connectionState === "connected"
                    ? "No sessions yet."
                    : "Connect a project to view sessions."}
                </div>
              )}
            </div>


      <StatusFooter state={state} onOpenModal={onOpenModal} onSelectProject={onSelectProject} />
    </aside>
  );
}
