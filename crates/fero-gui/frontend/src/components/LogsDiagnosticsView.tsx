import { useCallback, useEffect, useState } from "react";
import {
  Activity,
  Check,
  Copy,
  FolderOpen,
  RefreshCw,
  Search,
} from "lucide-react";
import type {
  DaemonHealth,
  LogsExportResponse,
  LogsTailResponse,
  StructuredLogRecord,
  TurnTelemetry,
} from "../lib/protocol";

interface LogsDiagnosticsViewProps {
  health: DaemonHealth | null;
  lastTelemetry: TurnTelemetry | null;
  onFetchLogs: (params: {
    limit?: number;
    level?: string;
    component?: string;
    search?: string;
  }) => Promise<LogsTailResponse>;
  onExportLogs: (limit?: number) => Promise<LogsExportResponse>;
  onOpenLogsFolder: (logDir: string) => void;
}

type LogLevelFilter = "ALL" | "INFO" | "WARN" | "ERROR";
const LEVELS: LogLevelFilter[] = ["ALL", "INFO", "WARN", "ERROR"];

function formatUptime(secs?: number): string {
  if (secs === undefined || secs === null || secs < 0) return "—";
  const h = Math.floor(secs / 3600);
  const m = Math.floor((secs % 3600) / 60);
  const s = Math.floor(secs % 60);
  if (h > 0) return `${h}h ${m}m ${s}s`;
  if (m > 0) return `${m}m ${s}s`;
  return `${s}s`;
}

function formatShortTime(ts: string): string {
  const idx = ts.indexOf("T");
  if (idx >= 0) {
    return ts.slice(idx + 1, idx + 13).replace("Z", "");
  }
  return ts.slice(0, 12);
}

export function LogsDiagnosticsView({
  health,
  lastTelemetry,
  onFetchLogs,
  onExportLogs,
  onOpenLogsFolder,
}: LogsDiagnosticsViewProps) {
  const [level, setLevel] = useState<LogLevelFilter>("ALL");
  const [component, setComponent] = useState("");
  const [search, setSearch] = useState("");
  const [autoRefresh, setAutoRefresh] = useState(true);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [entries, setEntries] = useState<StructuredLogRecord[]>([]);
  const [logDir, setLogDir] = useState<string>(health?.log_dir ?? "");
  const [copied, setCopied] = useState(false);

  const fetchLogs = useCallback(async () => {
    setLoading(true);
    setError(null);
    try {
      const res = await onFetchLogs({
        limit: 200,
        level: level === "ALL" ? undefined : level,
        component: component.trim() || undefined,
        search: search.trim() || undefined,
      });
      setEntries(res.entries ?? []);
      if (res.log_dir) setLogDir(res.log_dir);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setLoading(false);
    }
  }, [onFetchLogs, level, component, search]);

  useEffect(() => {
    void fetchLogs();
  }, [fetchLogs]);

  useEffect(() => {
    if (!autoRefresh) return;
    const id = setInterval(() => {
      void fetchLogs();
    }, 3000);
    return () => clearInterval(id);
  }, [autoRefresh, fetchLogs]);

  const handleCopyBundle = async () => {
    try {
      const exported = await onExportLogs(500);
      const header = JSON.stringify({
        diagnostic_bundle: true,
        daemon: {
          version: health?.version ?? null,
          pid: health?.pid ?? null,
          uptime_secs: health?.uptime_secs ?? null,
          provider: health?.active_provider ?? health?.provider ?? null,
          model: health?.active_model ?? health?.model ?? null,
          think_level: health?.think_level ?? null,
          log_dir: exported.log_dir || logDir || health?.log_dir || null,
        },
        last_telemetry: lastTelemetry,
      });
      await navigator.clipboard?.writeText(`${header}\n${exported.jsonl}`);
      setCopied(true);
      setTimeout(() => setCopied(false), 2000);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    }
  };

  const resolvedLogDir = logDir || health?.log_dir || "";

  return (
    <div className="logs-view">
      {/* Telemetry & Daemon Diagnostics Strip */}
      <div className="diagnostics-strip">
        <div className="diagnostics-metrics">
          <div className="diag-metric">
            <span className="diag-label">Daemon PID</span>
            <span className="diag-value mono">{health?.pid ?? "—"}</span>
          </div>
          <div className="diag-metric">
            <span className="diag-label">Uptime</span>
            <span className="diag-value mono">{formatUptime(health?.uptime_secs)}</span>
          </div>
          <div className="diag-metric">
            <span className="diag-label">Last TTFT</span>
            <span className="diag-value mono">
              {lastTelemetry ? `${lastTelemetry.ttft_ms}ms` : "—"}
            </span>
          </div>
          <div className="diag-metric">
            <span className="diag-label">Throughput</span>
            <span className="diag-value mono" style={{ color: "var(--accent-cyan)" }}>
              {lastTelemetry ? `${lastTelemetry.tokens_per_sec.toFixed(1)} tok/s` : "—"}
            </span>
          </div>
          <div className="diag-metric">
            <span className="diag-label">Turn Tokens</span>
            <span className="diag-value mono">
              {lastTelemetry
                ? `${lastTelemetry.prompt_tokens} in / ${lastTelemetry.completion_tokens} out`
                : "—"}
            </span>
          </div>
          <div className="diag-metric" style={{ minWidth: 0, flex: 1 }}>
            <span className="diag-label">Log Directory</span>
            <span
              className="diag-value mono"
              title={resolvedLogDir}
              style={{
                overflow: "hidden",
                textOverflow: "ellipsis",
                whiteSpace: "nowrap",
              }}
            >
              {resolvedLogDir || "—"}
            </span>
          </div>
        </div>

        <div style={{ display: "flex", alignItems: "center", gap: 6, flexShrink: 0 }}>
          <button type="button" className="btn" onClick={() => void handleCopyBundle()}>
            {copied ? <Check size={12} style={{ color: "var(--emerald)" }} /> : <Copy size={12} />}
            {copied ? "Copied" : "Copy Diagnostic Bundle"}
          </button>
          <button
            type="button"
            className="btn"
            disabled={!resolvedLogDir}
            onClick={() => resolvedLogDir && onOpenLogsFolder(resolvedLogDir)}
          >
            <FolderOpen size={12} />
            Open Logs Folder
          </button>
        </div>
      </div>

      {/* Filter Toolbar */}
      <div className="logs-filter-bar">
        <div className="segmented-track" role="radiogroup" aria-label="Filter log level">
          {LEVELS.map((lvl) => (
            <button
              key={lvl}
              type="button"
              role="radio"
              aria-checked={level === lvl}
              className={`segmented-btn mono ${level === lvl ? "active" : ""}`}
              style={{ padding: "3px 9px", fontSize: 11 }}
              onClick={() => setLevel(lvl)}
            >
              {lvl}
            </button>
          ))}
        </div>

        <label htmlFor="logs-component-filter" className="sr-only">
          Filter by component
        </label>
        <input
          id="logs-component-filter"
          type="text"
          className="input-field mono"
          style={{ width: 180, padding: "4px 8px", fontSize: 11.5 }}
          value={component}
          onChange={(e) => setComponent(e.target.value)}
          placeholder="Component (e.g. rpc)"
        />

        <div style={{ position: "relative", flex: 1, minWidth: 160 }}>
          <Search
            size={12}
            style={{
              position: "absolute",
              left: 8,
              top: "50%",
              transform: "translateY(-50%)",
              color: "var(--text-muted)",
              pointerEvents: "none",
            }}
          />
          <label htmlFor="logs-search-filter" className="sr-only">
            Search log messages
          </label>
          <input
            id="logs-search-filter"
            type="text"
            className="input-field"
            style={{ padding: "4px 8px 4px 26px", fontSize: 12 }}
            value={search}
            onChange={(e) => setSearch(e.target.value)}
            placeholder="Search log messages..."
          />
        </div>

        <label
          htmlFor="logs-auto-refresh"
          style={{
            display: "inline-flex",
            alignItems: "center",
            gap: 5,
            fontSize: 11.5,
            color: "var(--text-secondary)",
            cursor: "pointer",
            whiteSpace: "nowrap",
          }}
        >
          <input
            id="logs-auto-refresh"
            type="checkbox"
            checked={autoRefresh}
            onChange={(e) => setAutoRefresh(e.target.checked)}
          />
          Auto
        </label>

        <button
          type="button"
          className="btn"
          disabled={loading}
          onClick={() => void fetchLogs()}
        >
          <RefreshCw size={12} className={loading ? "spin" : undefined} />
          Refresh
        </button>
      </div>

      {error && (
        <div role="alert" className="notice-line error" style={{ margin: "0 12px" }}>
          {error}
        </div>
      )}

      {/* Structured Log Table */}
      <div className="logs-table-wrap">
        {entries.length === 0 ? (
          <div className="empty-state">
            <Activity size={16} style={{ color: "var(--text-muted)" }} />
            <strong style={{ color: "var(--text-primary)", fontSize: 13 }}>
              No log entries match the current filter
            </strong>
            <span style={{ fontSize: 12 }}>
              Try switching level to ALL or clearing the component/search filters.
            </span>
          </div>
        ) : (
          <table className="data-table logs-table">
            <thead>
              <tr>
                <th style={{ width: 96 }}>Time</th>
                <th style={{ width: 68 }}>Level</th>
                <th style={{ width: 170 }}>Component</th>
                <th>Message</th>
              </tr>
            </thead>
            <tbody>
              {entries.map((entry, idx) => {
                const lvlUpper = entry.level.toUpperCase();
                const badgeCls =
                  lvlUpper === "ERROR"
                    ? "err"
                    : lvlUpper === "WARN"
                      ? "denied"
                      : lvlUpper === "INFO"
                        ? "running"
                        : "";
                return (
                  <tr key={`${entry.timestamp}-${idx}`}>
                    <td className="mono" style={{ color: "var(--text-muted)", fontSize: 11 }}>
                      {formatShortTime(entry.timestamp)}
                    </td>
                    <td>
                      <span className={`tool-badge ${badgeCls}`}>{lvlUpper}</span>
                    </td>
                    <td
                      className="mono"
                      style={{
                        color: "var(--text-secondary)",
                        fontSize: 11,
                        maxWidth: 170,
                        overflow: "hidden",
                        textOverflow: "ellipsis",
                        whiteSpace: "nowrap",
                      }}
                      title={entry.target}
                    >
                      {entry.target}
                    </td>
                    <td style={{ fontSize: 12, wordBreak: "break-word" }}>
                      <div>{entry.message}</div>
                      {(entry.provider || entry.model || entry.duration_ms !== undefined && entry.duration_ms !== null) && (
                        <div
                          className="mono"
                          style={{
                            display: "flex",
                            gap: 8,
                            marginTop: 2,
                            fontSize: 10.5,
                            color: "var(--text-muted)",
                          }}
                        >
                          {entry.provider && <span>provider={entry.provider}</span>}
                          {entry.model && <span>model={entry.model}</span>}
                          {entry.duration_ms !== undefined && entry.duration_ms !== null && (
                            <span>{entry.duration_ms}ms</span>
                          )}
                        </div>
                      )}
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        )}
      </div>
    </div>
  );
}
