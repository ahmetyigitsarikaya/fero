import { useEffect, useMemo, useRef, useState } from "react";
import {
  Braces,
  ExternalLink,
  Laptop,
  RefreshCw,
  Save,
  Smartphone,
  Tablet,
} from "lucide-react";
import type {
  AstSymbolEntry,
  FileTreeNode,
  SnapshotDiffResponse,
  SnapshotItem,
} from "../lib/protocol";
import type {
  CenterMode,
  LiveCodeStreamState,
  OpenFileState,
} from "../store/useFeroStore";
import { DiffRollbackView } from "./DiffRollbackView";

interface CenterCanvasProps {
  centerMode: CenterMode;
  projectName: string | null;
  fileTree: FileTreeNode[];
  openFile: OpenFileState | null;
  liveCodeStream: LiveCodeStreamState | null;
  followAiEdits: boolean;
  snapshots: SnapshotItem[];
  previewRevision: number;
  onToggleFollowAiEdits: () => void;
  onChangeFileContent: (content: string) => void;
  onSaveFile: () => Promise<void>;
  onSelectFile: (relativePath: string) => void;
  onLoadAstSymbols: (path?: string) => Promise<AstSymbolEntry[]>;
  onBuildHtmlPreview: (relativeHtmlPath: string) => Promise<string>;
  onOpenExternal: (pathOrUrl: string) => void;
  onCreateSnapshot?: (label: string) => Promise<void>;
  onLoadSnapshotDiff: (snapshotId: string) => Promise<SnapshotDiffResponse | null>;
  onRollbackSnapshot: (snapshotId: string) => Promise<void>;
}

type ViewportSize = "desktop" | "tablet" | "mobile";

function collectHtmlFiles(nodes: FileTreeNode[]): string[] {
  const out: string[] = [];
  const walk = (list: FileTreeNode[]) => {
    for (const n of list) {
      if (n.is_dir) {
        walk(n.children);
      } else if ((n.extension ?? "").toLowerCase() === "html") {
        out.push(n.path);
      }
    }
  };
  walk(nodes);
  return out;
}

export function CenterCanvas({
  centerMode,
  projectName,
  fileTree,
  openFile,
  liveCodeStream,
  followAiEdits,
  snapshots,
  previewRevision,
  onToggleFollowAiEdits,
  onChangeFileContent,
  onSaveFile,
  onSelectFile,
  onLoadAstSymbols,
  onBuildHtmlPreview,
  onOpenExternal,
  onCreateSnapshot,
  onLoadSnapshotDiff,
  onRollbackSnapshot,
}: CenterCanvasProps) {
  const htmlFiles = useMemo(() => collectHtmlFiles(fileTree), [fileTree]);
  const [selectedHtml, setSelectedHtml] = useState<string>("");
  const [customUrl, setCustomUrl] = useState<string>("");
  const [srcDoc, setSrcDoc] = useState<string>("");
  const [previewError, setPreviewError] = useState<string | null>(null);
  const [viewport, setViewport] = useState<ViewportSize>("desktop");
  const [saving, setSaving] = useState(false);
  const [symbols, setSymbols] = useState<AstSymbolEntry[]>([]);
  const [symbolsOpen, setSymbolsOpen] = useState(false);
  const editorRef = useRef<HTMLTextAreaElement | null>(null);

  const effectiveHtml = useMemo(() => {
    if (selectedHtml && htmlFiles.includes(selectedHtml)) return selectedHtml;
    const preferred =
      htmlFiles.find((p) => p.toLowerCase() === "index.html") ??
      htmlFiles.find((p) => p.toLowerCase().endsWith("/index.html")) ??
      htmlFiles[0] ??
      "";
    return preferred;
  }, [htmlFiles, selectedHtml]);

  const reloadPreview = async (targetPath: string) => {
    if (!targetPath) {
      setSrcDoc("");
      return;
    }
    try {
      setPreviewError(null);
      const html = await onBuildHtmlPreview(targetPath);
      setSrcDoc(html);
    } catch (err) {
      setPreviewError(err instanceof Error ? err.message : String(err));
    }
  };

  useEffect(() => {
    if (centerMode === "preview" && !customUrl.trim() && effectiveHtml) {
      void reloadPreview(effectiveHtml);
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [centerMode, effectiveHtml, previewRevision, customUrl]);

  const isDirty = openFile ? openFile.content !== openFile.savedContent : false;
  const lineCount = openFile ? Math.max(1, openFile.content.split("\n").length) : 0;

  const handleSave = async () => {
    if (!openFile || !isDirty) return;
    setSaving(true);
    try {
      await onSaveFile();
    } finally {
      setSaving(false);
    }
  };

  const handleToggleSymbols = async () => {
    if (symbolsOpen) {
      setSymbolsOpen(false);
      return;
    }
    const list = await onLoadAstSymbols(openFile?.path);
    setSymbols(list);
    setSymbolsOpen(true);
  };

  const jumpToLine = (line: number) => {
    setSymbolsOpen(false);
    if (!editorRef.current || !openFile) return;
    const lines = openFile.content.split("\n");
    let offset = 0;
    for (let i = 0; i < Math.min(line - 1, lines.length); i++) {
      offset += lines[i].length + 1;
    }
    editorRef.current.focus();
    editorRef.current.setSelectionRange(offset, offset);
  };

  const iframeWidth =
    viewport === "mobile" ? "390px" : viewport === "tablet" ? "820px" : "100%";

  return (
    <div className="canvas-frame">
      {/* Slim 38px Canvas Mini-Toolbar */}
      <div className="canvas-toolbar">
        {centerMode === "code" && (
          <>
            <div style={{ display: "flex", alignItems: "center", gap: 8, minWidth: 0 }}>
              <span className="mono" style={{ color: "var(--text-primary)", fontSize: 12 }}>
                {openFile ? openFile.path : projectName ?? "Workspace"}
              </span>
              {openFile && (
                <span className="pill mono" style={{ fontSize: 10.5 }}>
                  {openFile.language}
                </span>
              )}
              {isDirty && (
                <span style={{ color: "var(--amber)", fontSize: 11.5 }}>Unsaved</span>
              )}
            </div>

            <div style={{ display: "flex", alignItems: "center", gap: 6, position: "relative" }}>
              <button
                type="button"
                className="btn"
                style={{
                  borderColor: followAiEdits ? "var(--border-accent)" : undefined,
                  color: followAiEdits ? "var(--accent-cyan)" : "var(--text-muted)",
                }}
                onClick={onToggleFollowAiEdits}
                title="Automatically follow live AI file writes in the Code pane"
              >
                {followAiEdits ? "Follow AI: ON" : "Follow AI: OFF"}
              </button>
              {openFile && (
                <>
                  <button
                    type="button"
                    className="btn"
                    onClick={() => void handleToggleSymbols()}
                  >
                    <Braces size={12} strokeWidth={1.7} />
                    AST Symbols
                  </button>
                  <button
                    type="button"
                    className="btn btn-primary"
                    disabled={!isDirty || saving}
                    onClick={() => void handleSave()}
                  >
                    <Save size={12} strokeWidth={1.7} />
                    {saving ? "Saving..." : "Save"}
                  </button>
                </>
              )}

              {symbolsOpen && (
                <div
                  className="project-popover"
                  style={{ left: "auto", right: 0, top: 34, width: 300, maxHeight: 280, overflowY: "auto" }}
                >
                  {symbols.length === 0 ? (
                    <div style={{ padding: 8, fontSize: 12, color: "var(--text-muted)" }}>
                      No AST symbols found for this file.
                    </div>
                  ) : (
                    symbols.map((sym, idx) => (
                      <button
                        key={`${sym.name}-${idx}`}
                        type="button"
                        className="tree-row"
                        onClick={() => jumpToLine(sym.start_line)}
                      >
                        <span className="tool-badge ok">{sym.kind}</span>
                        <span className="mono" style={{ flex: 1, overflow: "hidden", textOverflow: "ellipsis" }}>
                          {sym.name}
                        </span>
                        <span className="mono" style={{ fontSize: 10.5, color: "var(--text-muted)" }}>
                          L{sym.start_line}
                        </span>
                      </button>
                    ))
                  )}
                </div>
              )}
            </div>
          </>
        )}

        {centerMode === "preview" && (
          <>
            <div style={{ display: "flex", alignItems: "center", gap: 6, flex: 1, minWidth: 0 }}>
              <button
                type="button"
                className="icon-btn"
                title="Reload preview"
                aria-label="Reload preview"
                onClick={() => {
                  if (!customUrl.trim() && effectiveHtml) {
                    void reloadPreview(effectiveHtml);
                  }
                }}
              >
                <RefreshCw size={13} strokeWidth={1.7} />
              </button>

              {htmlFiles.length > 0 && (
                <select
                  className="input-field mono"
                  style={{ width: 200, padding: "3px 6px", fontSize: 11.5 }}
                  value={effectiveHtml}
                  onChange={(e) => {
                    setCustomUrl("");
                    setSelectedHtml(e.target.value);
                  }}
                  aria-label="Select HTML file to preview"
                >
                  {htmlFiles.map((f) => (
                    <option key={f} value={f}>
                      {f}
                    </option>
                  ))}
                </select>
              )}

              <input
                type="text"
                className="input-field mono"
                style={{ flex: 1, maxWidth: 280, padding: "3px 8px", fontSize: 11.5 }}
                value={customUrl}
                onChange={(e) => setCustomUrl(e.target.value)}
                placeholder="Or localhost URL (e.g. http://localhost:5173)"
                aria-label="Preview localhost URL"
              />
            </div>

            <div style={{ display: "flex", alignItems: "center", gap: 4 }}>
              <div className="segmented-track">
                <button
                  type="button"
                  className={`icon-btn ${viewport === "desktop" ? "active" : ""}`}
                  title="Desktop viewport"
                  aria-label="Desktop viewport"
                  onClick={() => setViewport("desktop")}
                >
                  <Laptop size={13} strokeWidth={1.7} />
                </button>
                <button
                  type="button"
                  className={`icon-btn ${viewport === "tablet" ? "active" : ""}`}
                  title="Tablet viewport"
                  aria-label="Tablet viewport"
                  onClick={() => setViewport("tablet")}
                >
                  <Tablet size={13} strokeWidth={1.7} />
                </button>
                <button
                  type="button"
                  className={`icon-btn ${viewport === "mobile" ? "active" : ""}`}
                  title="Mobile viewport"
                  aria-label="Mobile viewport"
                  onClick={() => setViewport("mobile")}
                >
                  <Smartphone size={13} strokeWidth={1.7} />
                </button>
              </div>
              {customUrl.trim() && (
                <button
                  type="button"
                  className="icon-btn"
                  title="Open externally"
                  aria-label="Open preview externally"
                  onClick={() => onOpenExternal(customUrl.trim())}
                >
                  <ExternalLink size={13} strokeWidth={1.7} />
                </button>
              )}
            </div>
          </>
        )}

        {centerMode === "diff" && (
          <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
            <span style={{ fontWeight: 600 }}>Session Diff & Rollback</span>
            <span className="pill mono">{snapshots.length} snapshots</span>
          </div>
        )}
      </div>

      {/* Main Canvas Body */}
      {centerMode === "code" && (
        <>
          {liveCodeStream?.active && liveCodeStream.filePath && followAiEdits ? (
            <div style={{ flex: 1, minHeight: 0, display: "flex", flexDirection: "column" }}>
              <div className="ai-writing-banner">
                <span className="mono" style={{ display: "inline-flex", alignItems: "center", gap: 8 }}>
                  <span className="status-dot online" />
                  AI Writing {liveCodeStream.filePath}...
                </span>
                <span className="mono" style={{ fontSize: 11 }}>
                  {liveCodeStream.toolName} · {liveCodeStream.content.split("\n").length} lines
                </span>
              </div>
              <div className="code-editor-wrap">
                <div className="line-gutter" aria-hidden="true">
                  {Array.from(
                    { length: Math.max(1, liveCodeStream.content.split("\n").length) },
                    (_, i) => (
                      <div key={i}>{i + 1}</div>
                    ),
                  )}
                </div>
                <pre
                  className="code-textarea"
                  style={{
                    margin: 0,
                    color:
                      liveCodeStream.toolName === "edit_file"
                        ? "#86efac"
                        : "var(--text-primary)",
                  }}
                >
                  {liveCodeStream.content}
                  <span style={{ color: "var(--accent-cyan)" }}>▍</span>
                </pre>
              </div>
            </div>
          ) : openFile ? (
            <div className="code-editor-wrap">
              <div className="line-gutter" aria-hidden="true">
                {Array.from({ length: lineCount }, (_, i) => (
                  <div key={i}>{i + 1}</div>
                ))}
              </div>
              <textarea
                ref={editorRef}
                className="code-textarea"
                value={openFile.content}
                spellCheck={false}
                onChange={(e) => onChangeFileContent(e.target.value)}
                onKeyDown={(e) => {
                  if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "s") {
                    e.preventDefault();
                    void handleSave();
                  }
                }}
                aria-label={`Code editor for ${openFile.path}`}
              />
            </div>
          ) : (
            <div className="empty-state">
              <strong style={{ color: "var(--text-primary)", fontSize: 14 }}>
                {projectName ? `Workspace: ${projectName}` : "No project selected"}
              </strong>
              <span>
                Select a file from the Explorer to inspect or edit it, or switch to Preview to render local HTML files.
              </span>
              {htmlFiles.length > 0 && (
                <div style={{ display: "flex", gap: 6, flexWrap: "wrap", marginTop: 6 }}>
                  {htmlFiles.slice(0, 4).map((f) => (
                    <button
                      key={f}
                      type="button"
                      className="btn mono"
                      onClick={() => onSelectFile(f)}
                    >
                      {f}
                    </button>
                  ))}
                </div>
              )}
            </div>
          )}
        </>
      )}

      {centerMode === "preview" && (
        <div className="preview-frame-host">
          {previewError ? (
            <div className="empty-state">
              <strong style={{ color: "var(--crimson-text)" }}>Preview error</strong>
              <span className="mono">{previewError}</span>
            </div>
          ) : customUrl.trim() ? (
            <iframe
              title="Live Localhost Preview"
              className="preview-iframe"
              style={{ width: iframeWidth }}
              src={customUrl.trim()}
              sandbox="allow-scripts allow-same-origin allow-forms"
            />
          ) : srcDoc ? (
            <iframe
              title={`Preview: ${effectiveHtml}`}
              className="preview-iframe"
              style={{ width: iframeWidth }}
              srcDoc={srcDoc}
              sandbox="allow-scripts allow-forms"
            />
          ) : (
            <div className="empty-state">
              <strong style={{ color: "var(--text-primary)" }}>No HTML file detected</strong>
              <span>
                Create an HTML file in this project (e.g. index.html) or enter a localhost dev server URL above.
              </span>
            </div>
          )}
        </div>
      )}

      {centerMode === "diff" && (
        <div style={{ flex: 1, minHeight: 0, overflow: "hidden" }}>
          <DiffRollbackView
            snapshots={snapshots}
            onCreateSnapshot={onCreateSnapshot}
            onLoadDiff={onLoadSnapshotDiff}
            onRollback={onRollbackSnapshot}
          />
        </div>
      )}
    </div>
  );
}
