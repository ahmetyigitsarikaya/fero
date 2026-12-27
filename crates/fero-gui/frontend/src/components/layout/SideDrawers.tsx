//! On-demand collapsible right workbench drawer hosting Terminal, Browser, History, Review, Code, Preview, and Swarm.

import type { CSSProperties, Dispatch, MouseEvent as ReactMouseEvent, MutableRefObject, SetStateAction } from "react";
import {
  Code2,
  Eye,
  FileCode2,
  GitBranch,
  GitCompare,
  Globe,
  History,
  Maximize2,
  Minimize2,
  Terminal,
  X,
} from "lucide-react";
import type { AgentProfile, AstSymbolEntry, SnapshotDiffResponse, SnapshotItem, SubagentMergeResult, SwarmConfig, UiPreferences } from "../../lib/protocol";
import type {
  BrowserKeyInputParams,
  BrowserMouseInputParams,
  BrowserPickElementResult,
  BrowserViewportParams,
  CheckpointDiffEntry,
  CheckpointRestoreResult,
  FeroRpcClient,
  TurnCheckpointSummary,
} from "../../lib/rpcClient";
import * as tauriBridge from "../../lib/tauriBridge";
import {
  closeRightDrawer,
  openRightDrawer,
  type FeroWorkbenchState,
  type RightDrawerTab,
} from "../../store/useFeroStore";
import { BrowserSandboxPanel } from "../BrowserSandboxPanel";
import { CenterCanvas } from "../CenterCanvas";
import { FileExplorer } from "../FileExplorer";
import { SwarmWorktreeView, type SwarmSubTab } from "../SwarmWorktreeView";
import { TerminalTasksPanel } from "../TerminalTasksPanel";
import { TimeMachinePanel } from "../TimeMachinePanel";

const DRAWER_TABS: { id: RightDrawerTab; label: string; icon: typeof Terminal }[] = [
  { id: "terminal", label: "Terminal", icon: Terminal },
  { id: "browser", label: "Browser", icon: Globe },
  { id: "history", label: "Zaman Makinesi", icon: History },
  { id: "review", label: "Review", icon: GitCompare },
  { id: "code", label: "Code", icon: Code2 },
  { id: "preview", label: "Preview", icon: Eye },
  { id: "swarm", label: "Swarm", icon: GitBranch },
];

export interface SideDrawersProps {
  state: FeroWorkbenchState;
  setState: Dispatch<SetStateAction<FeroWorkbenchState>>;
  rpcRef: MutableRefObject<FeroRpcClient | null>;
  epochRef: MutableRefObject<number>;
  refreshFileTree: (projectRoot: string, epoch: number) => Promise<void>;
  onSetUiPrefs: (patch: Partial<UiPreferences>) => void;
  onResetModelBreaker: (provider: string, model?: string) => Promise<void>;
  drawerStyle: CSSProperties;
  previewRevision: number;
  setPreviewRevision: Dispatch<SetStateAction<number>>;
  codeExplorerOpen: boolean;
  setCodeExplorerOpen: Dispatch<SetStateAction<boolean>>;
  requestedSwarmTab: { tab: SwarmSubTab; seq: number } | null;
  onStartResize: (e: ReactMouseEvent) => void;
  onOpenFileInDrawer: (relativePath: string) => Promise<void>;
  onSaveOpenFile: () => Promise<void>;
  onRefreshTerminalTasks: () => Promise<void>;
  onSelectTerminalTask: (taskId: string) => Promise<void>;
  onStopTerminalTask: (taskId: string) => Promise<void>;
  onBrowserOpen: (url?: string, headless?: boolean) => Promise<void>;
  onBrowserNavigate: (url: string) => Promise<void>;
  onBrowserPause: (paused: boolean) => Promise<void>;
  onBrowserMouseInput: (params: BrowserMouseInputParams) => Promise<void>;
  onBrowserKeyInput: (params: BrowserKeyInputParams) => Promise<void>;
  onBrowserClose: () => Promise<void>;
  onClearBrowserConsole: () => void;
  onClearBrowserNetwork: () => void;
  onBrowserViewport: (params: BrowserViewportParams) => Promise<void>;
  onBrowserPickElement: (x: number, y: number) => Promise<BrowserPickElementResult | null>;
  onInsertIntoChat: (snippet: string) => void;
  onListCheckpoints: (sessionId: string) => Promise<TurnCheckpointSummary[]>;
  onLoadCheckpointDiff: (sessionId: string, checkpointId: string) => Promise<CheckpointDiffEntry[]>;
  onRestoreCheckpoint: (sessionId: string, checkpointId: string) => Promise<CheckpointRestoreResult>;
  onRefreshSwarm: () => Promise<void>;
  onUpdateSwarmConfig: (patch: Partial<SwarmConfig>) => Promise<void>;
  onUpsertAgentProfile: (profile: AgentProfile) => Promise<void>;
  onDeleteAgentProfile: (name: string) => Promise<void>;
  onInspectSubagent: (agentId: string) => Promise<void>;
  onSteerSubagent: (agentId: string, message: string) => Promise<void>;
  onReassignSubagent: (agentId: string, provider: string, model: string) => Promise<void>;
  onResumeSubagent: (agentId: string) => Promise<void>;
  onCancelSubagent: (agentId: string) => Promise<void>;
  onMergeSubagent: (agentId: string, strategy?: "merge" | "squash") => Promise<SubagentMergeResult>;
}

export function SideDrawers({
  state,
  setState,
  rpcRef,
  epochRef,
  refreshFileTree,
  onSetUiPrefs,
  onResetModelBreaker,
  drawerStyle,
  previewRevision,
  setPreviewRevision,
  codeExplorerOpen,
  setCodeExplorerOpen,
  requestedSwarmTab,
  onStartResize,
  onOpenFileInDrawer,
  onSaveOpenFile,
  onRefreshTerminalTasks,
  onSelectTerminalTask,
  onStopTerminalTask,
  onBrowserOpen,
  onBrowserNavigate,
  onBrowserPause,
  onBrowserMouseInput,
  onBrowserKeyInput,
  onBrowserClose,
  onClearBrowserConsole,
  onClearBrowserNetwork,
  onBrowserViewport,
  onBrowserPickElement,
  onInsertIntoChat,
  onListCheckpoints,
  onLoadCheckpointDiff,
  onRestoreCheckpoint,
  onRefreshSwarm,
  onUpdateSwarmConfig,
  onUpsertAgentProfile,
  onDeleteAgentProfile,
  onInspectSubagent,
  onSteerSubagent,
  onReassignSubagent,
  onResumeSubagent,
  onCancelSubagent,
  onMergeSubagent,
}: SideDrawersProps) {
  if (!state.rightDrawerOpen) return null;

  return (
          <section
            className={`right-drawer ${state.rightDrawerMaximized ? "maximized" : ""}`}
            style={drawerStyle}
            aria-label="Workbench drawer"
          >
            {!state.rightDrawerMaximized && (
              <div
                className="drawer-resize-handle"
                role="separator"
                aria-orientation="vertical"
                aria-label="Resize workbench drawer"
                onMouseDown={onStartResize}
              />
            )}

            <div className="drawer-header">
              <div className="drawer-tabs" role="tablist" aria-label="Workbench drawer tabs">
                {DRAWER_TABS.map((t) => {
                  const Icon = t.icon;
                  const active = state.rightDrawerTab === t.id;
                  return (
                    <button
                      key={t.id}
                      type="button"
                      role="tab"
                      aria-selected={active}
                      className={`drawer-tab-btn ${active ? "active" : ""}`}
                      onClick={() => {
                        setState((prev) => openRightDrawer(prev, t.id));
                        if (t.id === "terminal") {
                          void onRefreshTerminalTasks();
                        }
                      }}
                    >
                      <Icon size={12} strokeWidth={1.7} />
                      <span>{t.label}</span>
                      {t.id === "terminal" &&
                        state.terminalTasks.some((task) => task.status === "running") && (
                          <span className="drawer-tab-dot" />
                        )}
                      {t.id === "browser" && state.browser.active && (
                        <span
                          aria-hidden="true"
                          style={{
                            width: 6,
                            height: 6,
                            borderRadius: "50%",
                            backgroundColor: state.browser.pausedByUser
                              ? "var(--amber)"
                              : "#3b82f6",
                            boxShadow: state.browser.pausedByUser
                              ? "0 0 5px rgba(245, 158, 11, 0.65)"
                              : "0 0 5px rgba(59, 130, 246, 0.7)",
                          }}
                        />
                      )}
                    </button>
                  );
                })}
              </div>

              <div className="drawer-actions">
                {state.rightDrawerTab === "code" && (
                  <button
                    type="button"
                    className={`icon-btn ${codeExplorerOpen ? "active" : ""}`}
                    title={codeExplorerOpen ? "Hide file tree" : "Show file tree"}
                    aria-label="Toggle file tree"
                    onClick={() => setCodeExplorerOpen((v) => !v)}
                  >
                    <FileCode2 size={13} />
                  </button>
                )}

                <button
                  type="button"
                  className="icon-btn"
                  title={state.rightDrawerMaximized ? "Restore drawer" : "Maximize drawer"}
                  aria-label={state.rightDrawerMaximized ? "Restore drawer" : "Maximize drawer"}
                  onClick={() =>
                    setState((prev) => ({
                      ...prev,
                      rightDrawerMaximized: !prev.rightDrawerMaximized,
                    }))
                  }
                >
                  {state.rightDrawerMaximized ? (
                    <Minimize2 size={13} />
                  ) : (
                    <Maximize2 size={13} />
                  )}
                </button>

                <button
                  type="button"
                  className="icon-btn"
                  title="Close drawer"
                  aria-label="Close workbench drawer"
                  onClick={() => setState((prev) => closeRightDrawer(prev))}
                >
                  <X size={14} />
                </button>
              </div>
            </div>

            <div className="drawer-body">
              {state.rightDrawerTab === "terminal" && (
                <TerminalTasksPanel
                  tasks={state.terminalTasks}
                  selectedTaskId={state.selectedTerminalTaskId}
                  outputs={state.terminalOutputs}
                  connected={state.connectionState === "connected"}
                  onSelectTask={(id) => void onSelectTerminalTask(id)}
                  onStopTask={onStopTerminalTask}
                  onRefreshTasks={onRefreshTerminalTasks}
                />
              )}

              {state.rightDrawerTab === "browser" && (
                <BrowserSandboxPanel
                  browser={state.browser}
                  connected={state.connectionState === "connected"}
                  onOpen={onBrowserOpen}
                  onNavigate={onBrowserNavigate}
                  onPause={onBrowserPause}
                  onMouseInput={onBrowserMouseInput}
                  onKeyInput={onBrowserKeyInput}
                  onClose={onBrowserClose}
                  onClearConsole={onClearBrowserConsole}
                  onClearNetwork={onClearBrowserNetwork}
                  onViewport={onBrowserViewport}
                  onPickElement={onBrowserPickElement}
                  onInsertIntoChat={onInsertIntoChat}
                />
              )}

              {state.rightDrawerTab === "history" && (
                <TimeMachinePanel
                  sessionId={state.activeSessionId}
                  connected={state.connectionState === "connected"}
                  onListCheckpoints={onListCheckpoints}
                  onLoadDiff={onLoadCheckpointDiff}
                  onRestoreCheckpoint={onRestoreCheckpoint}
                />
              )}

              {state.rightDrawerTab === "review" && (
                <CenterCanvas
                  centerMode="diff"
                  projectName={state.activeProject?.name ?? null}
                  fileTree={state.fileTree}
                  openFile={state.openFile}
                  liveCodeStream={state.liveCodeStream}
                  followAiEdits={state.followAiEdits}
                  snapshots={state.snapshots}
                  previewRevision={previewRevision}
                  onToggleFollowAiEdits={() =>
                    onSetUiPrefs({ followAiEdits: !state.uiPrefs.followAiEdits })
                  }
                  onChangeFileContent={(content) =>
                    setState((prev) =>
                      prev.openFile
                        ? { ...prev, openFile: { ...prev.openFile, content } }
                        : prev,
                    )
                  }
                  onSaveFile={onSaveOpenFile}
                  onSelectFile={(path) => void onOpenFileInDrawer(path)}
                  onLoadAstSymbols={async (path) => {
                    if (!rpcRef.current) return [];
                    const res = await rpcRef.current.call<{
                      value?: { symbols?: AstSymbolEntry[] };
                    }>("ast.map", { path, max_symbols: 120 });
                    return res.value?.symbols ?? [];
                  }}
                  onBuildHtmlPreview={async (relativeHtmlPath) => {
                    if (!state.activeProject) return "";
                    return tauriBridge.buildHtmlPreviewBundle(
                      state.activeProject.root_path,
                      relativeHtmlPath,
                    );
                  }}
                  onOpenExternal={(pathOrUrl) => void tauriBridge.openPathInOs(pathOrUrl)}
                  onCreateSnapshot={async (label) => {
                    if (!rpcRef.current || !state.activeSessionId) return;
                    try {
                      await rpcRef.current.call("session.snapshot", {
                        session_id: state.activeSessionId,
                        label,
                        reason: "manual_gui_snapshot",
                      });
                      const snaps = await rpcRef.current.call<{ snapshots: SnapshotItem[] }>(
                        "session.snapshots",
                        { session_id: state.activeSessionId },
                      );
                      setState((prev) => ({ ...prev, snapshots: snaps.snapshots ?? [] }));
                    } catch (err) {
                      setState((prev) => ({
                        ...prev,
                        errorBanner: err instanceof Error ? err.message : String(err),
                      }));
                    }
                  }}
                  onLoadSnapshotDiff={async (snapshotId) => {
                    if (!rpcRef.current || !state.activeSessionId) return null;
                    return rpcRef.current.call<SnapshotDiffResponse>("session.snapshot_diff", {
                      session_id: state.activeSessionId,
                      snapshot_id: snapshotId,
                    });
                  }}
                  onRollbackSnapshot={async (snapshotId) => {
                    if (!rpcRef.current || !state.activeSessionId || !state.activeProject) return;
                    await rpcRef.current.call("session.rollback", {
                      session_id: state.activeSessionId,
                      snapshot_id: snapshotId,
                    });
                    await refreshFileTree(state.activeProject.root_path, epochRef.current);
                    setPreviewRevision((v) => v + 1);
                  }}
                />
              )}

              {state.rightDrawerTab === "code" && (
                <div className="drawer-code-split">
                  {codeExplorerOpen && (
                    <div className="drawer-file-tree">
                      <FileExplorer
                        projectName={state.activeProject?.name ?? null}
                        nodes={state.fileTree}
                        activeFilePath={state.openFile?.path ?? null}
                        onSelectFile={(path) => void onOpenFileInDrawer(path)}
                        onRefresh={() => {
                          if (state.activeProject) {
                            void refreshFileTree(
                              state.activeProject.root_path,
                              epochRef.current,
                            );
                          }
                        }}
                      />
                    </div>
                  )}
                  <div style={{ flex: 1, minWidth: 0, display: "flex", flexDirection: "column" }}>
                    <CenterCanvas
                      centerMode="code"
                      projectName={state.activeProject?.name ?? null}
                      fileTree={state.fileTree}
                      openFile={state.openFile}
                      liveCodeStream={state.liveCodeStream}
                      followAiEdits={state.followAiEdits}
                      snapshots={state.snapshots}
                      previewRevision={previewRevision}
                      onToggleFollowAiEdits={() =>
                        onSetUiPrefs({ followAiEdits: !state.uiPrefs.followAiEdits })
                      }
                      onChangeFileContent={(content) =>
                        setState((prev) =>
                          prev.openFile
                            ? { ...prev, openFile: { ...prev.openFile, content } }
                            : prev,
                        )
                      }
                      onSaveFile={onSaveOpenFile}
                      onSelectFile={(path) => void onOpenFileInDrawer(path)}
                      onLoadAstSymbols={async (path) => {
                        if (!rpcRef.current) return [];
                        const res = await rpcRef.current.call<{
                          value?: { symbols?: AstSymbolEntry[] };
                        }>("ast.map", { path, max_symbols: 120 });
                        return res.value?.symbols ?? [];
                      }}
                      onBuildHtmlPreview={async (relativeHtmlPath) => {
                        if (!state.activeProject) return "";
                        return tauriBridge.buildHtmlPreviewBundle(
                          state.activeProject.root_path,
                          relativeHtmlPath,
                        );
                      }}
                      onOpenExternal={(pathOrUrl) => void tauriBridge.openPathInOs(pathOrUrl)}
                      onLoadSnapshotDiff={async () => null}
                      onRollbackSnapshot={async () => {}}
                    />
                  </div>
                </div>
              )}

              {state.rightDrawerTab === "preview" && (
                <CenterCanvas
                  centerMode="preview"
                  projectName={state.activeProject?.name ?? null}
                  fileTree={state.fileTree}
                  openFile={state.openFile}
                  liveCodeStream={state.liveCodeStream}
                  followAiEdits={state.followAiEdits}
                  snapshots={state.snapshots}
                  previewRevision={previewRevision}
                  onToggleFollowAiEdits={() =>
                    onSetUiPrefs({ followAiEdits: !state.uiPrefs.followAiEdits })
                  }
                  onChangeFileContent={() => {}}
                  onSaveFile={async () => {}}
                  onSelectFile={(path) => void onOpenFileInDrawer(path)}
                  onLoadAstSymbols={async () => []}
                  onBuildHtmlPreview={async (relativeHtmlPath) => {
                    if (!state.activeProject) return "";
                    return tauriBridge.buildHtmlPreviewBundle(
                      state.activeProject.root_path,
                      relativeHtmlPath,
                    );
                  }}
                  onOpenExternal={(pathOrUrl) => void tauriBridge.openPathInOs(pathOrUrl)}
                  onLoadSnapshotDiff={async () => null}
                  onRollbackSnapshot={async () => {}}
                />
              )}

              {state.rightDrawerTab === "swarm" && (
                <SwarmWorktreeView
                  swarmTasks={state.swarmTasks}
                  worktrees={state.worktrees}
                  blackboardFeed={state.blackboardFeed}
                  swarmConfig={state.swarmConfig}
                  modelPool={state.modelPool}
                  agentProfiles={state.agentProfiles}
                  capabilities={state.capabilities}
                  subagentRuns={state.subagentRuns}
                  subagentLive={state.subagentLive}
                  selectedSubagentId={state.selectedSubagentId}
                  subagentInspect={state.subagentInspect}
                  requestedSubTab={requestedSwarmTab}
                  onRefresh={() => void onRefreshSwarm()}
                  onUpdateSwarmConfig={onUpdateSwarmConfig}
                  onResetModelBreaker={onResetModelBreaker}
                  onUpsertAgentProfile={onUpsertAgentProfile}
                  onDeleteAgentProfile={onDeleteAgentProfile}
                  onInspectSubagent={onInspectSubagent}
                  onSteerSubagent={onSteerSubagent}
                  onReassignSubagent={onReassignSubagent}
                  onResumeSubagent={onResumeSubagent}
                  onCancelSubagent={onCancelSubagent}
                  onMergeSubagent={onMergeSubagent}
                  onSpawnSubagent={async (name, prompt, isolateWorktree, role) => {
                    if (!rpcRef.current || !state.activeSessionId) return;
                    try {
                      await rpcRef.current.call("swarm.spawn", {
                        session_id: state.activeSessionId,
                        tasks: [
                          {
                            name,
                            prompt,
                            isolate_worktree: isolateWorktree,
                            ...(role ? { role } : {}),
                          },
                        ],
                        auto_merge: false,
                      });
                      await onRefreshSwarm();
                    } catch (err) {
                      setState((prev) => ({
                        ...prev,
                        errorBanner: err instanceof Error ? err.message : String(err),
                      }));
                    }
                  }}
                  onDiffWorktree={async (taskId) => {
                    if (!rpcRef.current) return "";
                    const res = await rpcRef.current.call<{ diff: string }>("worktree.diff", {
                      task_id: taskId,
                    });
                    return res.diff;
                  }}
                  onMergeWorktree={async (taskId) => {
                    if (!rpcRef.current) return;
                    await rpcRef.current.call("worktree.merge", { task_id: taskId });
                    await onRefreshSwarm();
                  }}
                  onCleanupWorktree={async (taskId) => {
                    if (!rpcRef.current) return;
                    await rpcRef.current.call("worktree.cleanup", { task_id: taskId });
                    await onRefreshSwarm();
                  }}
                />
              )}
            </div>
          </section>
  );
}
