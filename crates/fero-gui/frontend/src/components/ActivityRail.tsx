import {
  Folder,
  FolderOpen,
  GitBranch,
  Power,
  Puzzle,
  ScrollText,
  Settings,
  Zap,
} from "lucide-react";
import type { ConnectionState } from "../lib/rpcClient";
import type { ActivityTab } from "../store/useFeroStore";

interface ActivityRailProps {
  activeTab: ActivityTab;
  leftPanelCollapsed: boolean;
  connectionState: ConnectionState;
  hasActiveProject: boolean;
  runningSubagentsCount: number;
  multiProviderRouting: boolean;
  onSelectTab: (tab: ActivityTab) => void;
  onStopDaemon: () => void;
  onOpenFolder: () => void;
}

const TOP_ITEMS: { id: ActivityTab; label: string; icon: typeof Folder }[] = [
  { id: "explorer", label: "Explorer", icon: Folder },
  { id: "swarm", label: "Swarm & Agents", icon: GitBranch },
  { id: "capabilities", label: "Capabilities & MCP", icon: Puzzle },
  { id: "automations", label: "Automations", icon: Zap },
  { id: "logs", label: "Logs & Doctor", icon: ScrollText },
];

export function ActivityRail({
  activeTab,
  leftPanelCollapsed,
  connectionState,
  hasActiveProject,
  runningSubagentsCount,
  multiProviderRouting,
  onSelectTab,
  onStopDaemon,
  onOpenFolder,
}: ActivityRailProps) {
  return (
    <aside className="activity-rail" aria-label="Workspace activity rail">
      <div className="rail-stack">
        {TOP_ITEMS.map((item) => {
          const Icon = item.icon;
          const isActive =
            item.id === "explorer"
              ? !leftPanelCollapsed && activeTab === item.id
              : activeTab === item.id;
          const isSwarm = item.id === "swarm";
          const swarmTitle = isSwarm
            ? runningSubagentsCount > 0
              ? `Swarm & Agents (${runningSubagentsCount} running)`
              : multiProviderRouting
                ? "Swarm & Agents (Multi-Model Routing ON)"
                : "Swarm & Agents"
            : item.label;
          return (
            <button
              key={item.id}
              type="button"
              className={`rail-icon-btn ${isActive ? "active" : ""}`}
              title={swarmTitle}
              aria-label={swarmTitle}
              aria-pressed={isActive}
              onClick={() => onSelectTab(item.id)}
            >
              <Icon size={17} strokeWidth={1.7} />
              {isSwarm && runningSubagentsCount > 0 && (
                <span className="rail-badge mono" aria-hidden="true">
                  {runningSubagentsCount > 9 ? "9+" : runningSubagentsCount}
                </span>
              )}
              {isSwarm && runningSubagentsCount === 0 && multiProviderRouting && (
                <span className="rail-cyan-dot" aria-hidden="true" />
              )}
            </button>
          );
        })}
      </div>

      <div className="rail-stack">
        <button
          type="button"
          className={`rail-icon-btn ${activeTab === "settings" ? "active" : ""}`}
          title="Settings"
          aria-label="Settings"
          aria-pressed={activeTab === "settings"}
          onClick={() => onSelectTab("settings")}
        >
          <Settings size={17} strokeWidth={1.7} />
        </button>

        <button
          type="button"
          className="rail-icon-btn"
          title={
            connectionState === "connected"
              ? "Daemon online — click to stop workspace daemon"
              : "Daemon offline"
          }
          aria-label="Stop workspace daemon"
          disabled={!hasActiveProject || connectionState !== "connected"}
          onClick={onStopDaemon}
        >
          <Power
            size={16}
            strokeWidth={1.7}
            style={{
              color:
                connectionState === "connected"
                  ? "var(--emerald)"
                  : "var(--text-muted)",
            }}
          />
        </button>

        <button
          type="button"
          className="rail-icon-btn"
          title="Open project folder in OS Explorer"
          aria-label="Open project folder in OS Explorer"
          disabled={!hasActiveProject}
          onClick={onOpenFolder}
        >
          <FolderOpen size={16} strokeWidth={1.7} />
        </button>
      </div>
    </aside>
  );
}
