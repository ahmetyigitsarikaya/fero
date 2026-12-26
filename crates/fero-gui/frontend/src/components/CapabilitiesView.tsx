import { useState } from "react";
import { Brain, Code2, Loader2, Plug, RefreshCw, Search } from "lucide-react";
import type {
  BrainMemoryStatus,
  CapabilityDescriptor,
  CapabilityKind,
  LoadedSkill,
  McpServerStatus,
} from "../lib/protocol";

interface CapabilitiesViewProps {
  capabilities: CapabilityDescriptor[];
  mcpServers: McpServerStatus[];
  brainMemory?: BrainMemoryStatus;
  onSearch: (query: string) => Promise<void>;
  onLoadSkill: (name: string) => Promise<LoadedSkill | null>;
  onRefreshMcp: () => Promise<void>;
  onReindex: () => Promise<void>;
  onLoadAstMap: () => Promise<string>;
  onCallMcpTool?: (
    server: string,
    tool: string,
    args: Record<string, unknown>,
  ) => Promise<unknown>;
}

type FilterTab = "all" | CapabilityKind;

export function CapabilitiesView({
  capabilities,
  mcpServers,
  brainMemory,
  onSearch,
  onLoadSkill,
  onRefreshMcp,
  onReindex,
  onLoadAstMap,
  onCallMcpTool,
}: CapabilitiesViewProps) {
  const [query, setQuery] = useState("");
  const [tab, setTab] = useState<FilterTab>("all");
  const [selectedSkill, setSelectedSkill] = useState<LoadedSkill | null>(null);
  const [astOutline, setAstOutline] = useState<string | null>(null);
  const [brainQuery, setBrainQuery] = useState("");
  const [brainSearching, setBrainSearching] = useState(false);
  const [brainResult, setBrainResult] = useState<string | null>(null);
  const [brainError, setBrainError] = useState<string | null>(null);

  const brainConnected = !!brainMemory?.connected && !!brainMemory?.server_id;

  const handleBrainSearch = async () => {
    const trimmed = brainQuery.trim();
    if (!trimmed || !brainConnected || !brainMemory?.server_id || !onCallMcpTool) return;
    setBrainSearching(true);
    setBrainError(null);
    try {
      const preferredTool =
        brainMemory.tools.find((t) => t === "search_memory") ??
        brainMemory.tools.find((t) => t.includes("search")) ??
        "search_memory";
      const res = await onCallMcpTool(brainMemory.server_id, preferredTool, {
        query: trimmed,
        limit: 8,
      });
      if (typeof res === "string") {
        setBrainResult(res);
      } else {
        setBrainResult(JSON.stringify(res, null, 2));
      }
    } catch (err) {
      setBrainError(err instanceof Error ? err.message : String(err));
      setBrainResult(null);
    } finally {
      setBrainSearching(false);
    }
  };

  const filtered =
    tab === "all" ? capabilities : capabilities.filter((c) => c.kind === tab);

  const handleSelectCap = async (cap: CapabilityDescriptor) => {
    setAstOutline(null);
    if (cap.kind === "skill") {
      const loaded = await onLoadSkill(cap.name);
      setSelectedSkill(loaded);
    } else {
      setSelectedSkill({
        descriptor: cap,
        full_content: JSON.stringify(cap, null, 2),
        sibling_files: [],
      });
    }
  };

  const handleAst = async () => {
    setSelectedSkill(null);
    const out = await onLoadAstMap();
    setAstOutline(out);
  };

  return (
    <div className="panel-grid">
      <section className="panel-list" aria-label="Capabilities browser">
        <div style={{ display: "flex", gap: 6 }}>
          <label htmlFor="cap-search" style={{ position: "absolute", width: 1, height: 1, overflow: "hidden" }}>
            Search capabilities
          </label>
          <input
            id="cap-search"
            className="input-field"
            value={query}
            onChange={(e) => {
              setQuery(e.target.value);
              void onSearch(e.target.value);
            }}
            placeholder="Search skills, tools, MCP..."
          />
          <button
            type="button"
            className="icon-btn"
            onClick={() => void onSearch(query)}
            aria-label="Run FTS5 search"
          >
            <Search size={14} />
          </button>
        </div>

        <div style={{ display: "flex", flexWrap: "wrap", gap: 4 }}>
          {(["all", "skill", "python_tool", "mcp_tool", "automation"] as FilterTab[]).map(
            (item) => (
              <button
                key={item}
                type="button"
                className={`pill ${tab === item ? "btn-primary" : ""}`}
                onClick={() => setTab(item)}
              >
                {item}
              </button>
            ),
          )}
        </div>

        <div style={{ display: "flex", gap: 6 }}>
          <button type="button" className="btn" style={{ flex: 1 }} onClick={() => void onReindex()}>
            <RefreshCw size={12} />
            Reindex
          </button>
          <button type="button" className="btn" style={{ flex: 1 }} onClick={() => void handleAst()}>
            <Code2 size={12} />
            AST Map
          </button>
        </div>

        <div className="rail-list" style={{ marginTop: 4 }}>
          {filtered.map((cap) => (
            <button
              key={cap.id}
              type="button"
              className={`rail-item ${selectedSkill?.descriptor.id === cap.id ? "active" : ""}`}
              onClick={() => void handleSelectCap(cap)}
            >
              <span className="rail-item-main">
                <span className="rail-item-label">{cap.name}</span>
              </span>
              <span className="mono" style={{ fontSize: 10.5, color: "var(--text-muted)" }}>
                {cap.source}
              </span>
            </button>
          ))}
        </div>
      </section>

      <section className="panel-detail">
        <div className="card-surface">
          <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8, marginBottom: 10, flexWrap: "wrap" }}>
            <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
              <Plug size={15} color="var(--accent-cyan)" strokeWidth={1.6} />
              <strong style={{ fontSize: 14, fontWeight: 600 }}>External MCP Servers</strong>
              <span
                className="pill mono"
                style={{
                  fontSize: 10.5,
                  borderColor: brainConnected ? "var(--emerald-border)" : "var(--border-hairline)",
                  color: brainConnected ? "var(--emerald)" : "var(--text-muted)",
                  backgroundColor: brainConnected ? "var(--emerald-bg)" : undefined,
                }}
              >
                <Brain size={11} />
                Brain: {brainConnected ? "Active" : "Offline"}
              </span>
            </div>
            <button type="button" className="btn" onClick={() => void onRefreshMcp()}>
              <RefreshCw size={12} />
              Refresh MCP
            </button>
          </div>

          {brainConnected && onCallMcpTool && (
            <div
              style={{
                marginBottom: 12,
                padding: 10,
                borderRadius: "var(--radius-sm)",
                border: "1px solid var(--border-hairline)",
                backgroundColor: "var(--bg-canvas)",
                display: "flex",
                flexDirection: "column",
                gap: 8,
              }}
            >
              <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
                <label htmlFor="brain-memory-search" style={{ fontSize: 12, fontWeight: 600 }}>
                  Search Brain Memory ({brainMemory?.server_id})
                </label>
                <span className="mono" style={{ fontSize: 10.5, color: "var(--text-muted)" }}>
                  {brainMemory?.tools.length ?? 0} tools
                </span>
              </div>
              <div style={{ display: "flex", gap: 6 }}>
                <input
                  id="brain-memory-search"
                  type="text"
                  className="input-field"
                  value={brainQuery}
                  onChange={(e) => setBrainQuery(e.target.value)}
                  onKeyDown={(e) => {
                    if (e.key === "Enter") {
                      e.preventDefault();
                      void handleBrainSearch();
                    }
                  }}
                  placeholder="Query cross-project patterns, bugfixes, or architecture decisions..."
                />
                <button
                  type="button"
                  className="btn btn-primary"
                  disabled={brainSearching || !brainQuery.trim()}
                  onClick={() => void handleBrainSearch()}
                >
                  {brainSearching ? <Loader2 size={12} className="spin" /> : <Search size={12} />}
                  Search
                </button>
              </div>
              {brainError && (
                <div style={{ fontSize: 11.5, color: "var(--crimson-text)" }}>{brainError}</div>
              )}
              {brainResult !== null && (
                <pre className="code-block-pre" style={{ maxHeight: 220, margin: 0 }}>
                  {brainResult}
                </pre>
              )}
            </div>
          )}
          {mcpServers.length === 0 ? (
            <div style={{ fontSize: 12.5, color: "var(--text-secondary)" }}>
              No MCP servers declared in .fero/mcp.json or .agent/mcp.json.
            </div>
          ) : (
            <table className="data-table">
              <thead>
                <tr>
                  <th>Server</th>
                  <th>Source</th>
                  <th>Status</th>
                  <th>Tools</th>
                </tr>
              </thead>
              <tbody>
                {mcpServers.map((srv) => (
                  <tr key={srv.name}>
                    <td className="mono">{srv.name}</td>
                    <td className="mono" style={{ color: "var(--text-muted)" }}>
                      {srv.source}
                    </td>
                    <td>
                      <span className="pill mono">
                        {srv.disabled ? "disabled" : srv.connected ? "connected" : "idle"}
                      </span>
                    </td>
                    <td className="mono">{srv.tool_count}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          )}
        </div>

        {astOutline !== null ? (
          <div className="card-surface">
            <h3 style={{ margin: "0 0 10px", fontSize: 14, fontWeight: 600 }}>
              Workspace AST Symbol Map
            </h3>
            <pre className="code-block-pre">{astOutline || "No symbols indexed."}</pre>
          </div>
        ) : selectedSkill ? (
          <div className="card-surface">
            <h3 style={{ margin: "0 0 4px", fontSize: 15, fontWeight: 600 }}>
              {selectedSkill.descriptor.name}
            </h3>
            <div className="mono" style={{ fontSize: 12, color: "var(--text-muted)", marginBottom: 12 }}>
              {selectedSkill.descriptor.kind} · {selectedSkill.descriptor.source} ·{" "}
              {selectedSkill.descriptor.entrypoint_path}
            </div>
            <pre className="code-block-pre">
              {selectedSkill.full_content ?? selectedSkill.descriptor.summary}
            </pre>
          </div>
        ) : (
          <div className="empty-state">
            <span>Select a skill or tool on the left to inspect its definition, or click AST Map.</span>
          </div>
        )}
      </section>
    </div>
  );
}
