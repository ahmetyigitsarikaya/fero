import { useState } from "react";
import {
  ChevronDown,
  ChevronRight,
  ChevronsDownUp,
  FileCode2,
  FileJson,
  FileText,
  Folder,
  FolderOpen,
  RefreshCw,
} from "lucide-react";
import type { FileTreeNode } from "../lib/protocol";

interface FileExplorerProps {
  projectName: string | null;
  nodes: FileTreeNode[];
  activeFilePath: string | null;
  onSelectFile: (relativePath: string) => void;
  onRefresh: () => void;
}

function fileIconColor(ext?: string | null): string {
  switch ((ext ?? "").toLowerCase()) {
    case "rs":
      return "#f97316";
    case "ts":
    case "tsx":
      return "#38bdf8";
    case "js":
    case "jsx":
      return "#facc15";
    case "py":
      return "#4ade80";
    case "html":
      return "#fb7185";
    case "css":
      return "#60a5fa";
    case "json":
    case "toml":
      return "#c084fc";
    default:
      return "#94a3b8";
  }
}

function filterTree(nodes: FileTreeNode[], query: string): FileTreeNode[] {
  if (!query.trim()) return nodes;
  const q = query.toLowerCase();
  const out: FileTreeNode[] = [];
  for (const node of nodes) {
    if (node.is_dir) {
      const matchedChildren = filterTree(node.children, q);
      if (node.name.toLowerCase().includes(q) || matchedChildren.length > 0) {
        out.push({ ...node, children: matchedChildren });
      }
    } else if (
      node.name.toLowerCase().includes(q) ||
      node.path.toLowerCase().includes(q)
    ) {
      out.push(node);
    }
  }
  return out;
}

export function FileExplorer({
  projectName,
  nodes,
  activeFilePath,
  onSelectFile,
  onRefresh,
}: FileExplorerProps) {
  const [query, setQuery] = useState("");
  const [collapsedDirs, setCollapsedDirs] = useState<Record<string, boolean>>({});

  const toggleDir = (path: string) => {
    setCollapsedDirs((prev) => ({ ...prev, [path]: !prev[path] }));
  };

  const collapseAll = () => {
    const next: Record<string, boolean> = {};
    const walk = (list: FileTreeNode[]) => {
      for (const n of list) {
        if (n.is_dir) {
          next[n.path] = true;
          walk(n.children);
        }
      }
    };
    walk(nodes);
    setCollapsedDirs(next);
  };

  const visibleNodes = filterTree(nodes, query);

  const renderNodes = (list: FileTreeNode[], depth: number) =>
    list.map((node) => {
      const padLeft = 8 + depth * 14;
      if (node.is_dir) {
        const isCollapsed = !query.trim() && !!collapsedDirs[node.path];
        return (
          <div key={node.path}>
            <button
              type="button"
              className="tree-row"
              style={{ paddingLeft: padLeft }}
              onClick={() => toggleDir(node.path)}
            >
              {isCollapsed ? (
                <ChevronRight size={13} strokeWidth={1.7} />
              ) : (
                <ChevronDown size={13} strokeWidth={1.7} />
              )}
              {isCollapsed ? (
                <Folder size={14} strokeWidth={1.6} style={{ color: "#94a3b8" }} />
              ) : (
                <FolderOpen size={14} strokeWidth={1.6} style={{ color: "#38bdf8" }} />
              )}
              <span style={{ overflow: "hidden", textOverflow: "ellipsis" }}>
                {node.name}
              </span>
            </button>
            {!isCollapsed && renderNodes(node.children, depth + 1)}
          </div>
        );
      }

      const ext = (node.extension ?? "").toLowerCase();
      const Icon =
        ext === "json" || ext === "toml"
          ? FileJson
          : ext === "md" || ext === "txt"
            ? FileText
            : FileCode2;
      const isActive = activeFilePath === node.path;

      return (
        <button
          key={node.path}
          type="button"
          className={`tree-row ${isActive ? "active" : ""}`}
          style={{ paddingLeft: padLeft + 14 }}
          onClick={() => onSelectFile(node.path)}
          title={node.path}
        >
          <Icon
            size={13}
            strokeWidth={1.7}
            style={{ color: fileIconColor(node.extension), flexShrink: 0 }}
          />
          <span style={{ overflow: "hidden", textOverflow: "ellipsis" }}>
            {node.name}
          </span>
        </button>
      );
    });

  return (
    <div style={{ display: "flex", flexDirection: "column", height: "100%" }}>
      <div className="panel-header">
        <span style={{ overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
          {projectName ? `Explorer · ${projectName}` : "Explorer"}
        </span>
        <div style={{ display: "flex", alignItems: "center", gap: 2 }}>
          <button
            type="button"
            className="icon-btn"
            title="Collapse all folders"
            aria-label="Collapse all folders"
            onClick={collapseAll}
          >
            <ChevronsDownUp size={13} strokeWidth={1.7} />
          </button>
          <button
            type="button"
            className="icon-btn"
            title="Refresh file tree"
            aria-label="Refresh file tree"
            onClick={onRefresh}
          >
            <RefreshCw size={13} strokeWidth={1.7} />
          </button>
        </div>
      </div>

      <div style={{ padding: "6px 8px", borderBottom: "1px solid var(--border-hairline)" }}>
        <input
          type="text"
          className="input-field"
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          placeholder="Filter files..."
          aria-label="Filter project files"
        />
      </div>

      <div className="panel-scroll">
        {visibleNodes.length === 0 ? (
          <div style={{ padding: "14px 10px", fontSize: 12, color: "var(--text-muted)" }}>
            {projectName ? "No files found in this folder." : "Select or add a project folder."}
          </div>
        ) : (
          renderNodes(visibleNodes, 0)
        )}
      </div>
    </div>
  );
}
