import { useCallback, useEffect, useState } from "react";
import {
  AlertCircle,
  CheckCircle2,
  ChevronDown,
  ChevronUp,
  Clock,
  FileDiff,
  Files,
  History,
  Loader2,
  RefreshCw,
  RotateCcw,
  X,
} from "lucide-react";
import type {
  CheckpointDiffEntry,
  CheckpointRestoreResult,
  TurnCheckpointSummary,
} from "../lib/rpcClient";

interface TimeMachinePanelProps {
  sessionId: string | null;
  connected: boolean;
  onListCheckpoints: (sessionId: string) => Promise<TurnCheckpointSummary[]>;
  onLoadDiff: (
    sessionId: string,
    checkpointId: string,
  ) => Promise<CheckpointDiffEntry[]>;
  onRestoreCheckpoint: (
    sessionId: string,
    checkpointId: string,
  ) => Promise<CheckpointRestoreResult>;
}

function formatCheckpointTime(iso: string): string {
  const ts = Date.parse(iso);
  if (Number.isNaN(ts)) return iso;
  const d = new Date(ts);
  return d.toLocaleString([], {
    month: "short",
    day: "2-digit",
    hour: "2-digit",
    minute: "2-digit",
    second: "2-digit",
    hour12: false,
  });
}

function diffStatusBadge(status: CheckpointDiffEntry["status"]): {
  label: string;
  color: string;
  bg: string;
  border: string;
} {
  switch (status) {
    case "added":
      return {
        label: "Eklendi",
        color: "var(--emerald)",
        bg: "var(--emerald-bg)",
        border: "var(--emerald-border)",
      };
    case "deleted":
      return {
        label: "Silindi",
        color: "var(--crimson-text)",
        bg: "var(--crimson-bg)",
        border: "rgba(239, 68, 68, 0.35)",
      };
    default:
      return {
        label: "Değişti",
        color: "var(--amber)",
        bg: "var(--amber-bg)",
        border: "rgba(245, 158, 11, 0.35)",
      };
  }
}

export function TimeMachinePanel({
  sessionId,
  connected,
  onListCheckpoints,
  onLoadDiff,
  onRestoreCheckpoint,
}: TimeMachinePanelProps) {
  const [checkpoints, setCheckpoints] = useState<TurnCheckpointSummary[]>([]);
  const [loadingList, setLoadingList] = useState(false);
  const [errorMsg, setErrorMsg] = useState<string | null>(null);

  const [expandedDiffId, setExpandedDiffId] = useState<string | null>(null);
  const [diffLoadingId, setDiffLoadingId] = useState<string | null>(null);
  const [diffsById, setDiffsById] = useState<Record<string, CheckpointDiffEntry[]>>(
    {},
  );

  const [confirmRestoreId, setConfirmRestoreId] = useState<string | null>(null);
  const [restoringId, setRestoringId] = useState<string | null>(null);
  const [restoreBanner, setRestoreBanner] = useState<{
    turnIndex: number;
    restoredCount: number;
    deletedCount: number;
  } | null>(null);

  const loadCheckpoints = useCallback(async () => {
    if (!connected || !sessionId) {
      setCheckpoints([]);
      return;
    }
    setLoadingList(true);
    setErrorMsg(null);
    try {
      const items = await onListCheckpoints(sessionId);
      setCheckpoints(items);
    } catch (err) {
      setErrorMsg(err instanceof Error ? err.message : String(err));
    } finally {
      setLoadingList(false);
    }
  }, [connected, onListCheckpoints, sessionId]);

  useEffect(() => {
    setExpandedDiffId(null);
    setConfirmRestoreId(null);
    setDiffsById({});
    setRestoreBanner(null);
    void loadCheckpoints();
  }, [loadCheckpoints]);

  const handleToggleDiff = async (checkpointId: string) => {
    if (!sessionId) return;
    if (expandedDiffId === checkpointId) {
      setExpandedDiffId(null);
      return;
    }
    setExpandedDiffId(checkpointId);
    setDiffLoadingId(checkpointId);
    setErrorMsg(null);
    try {
      const diffs = await onLoadDiff(sessionId, checkpointId);
      setDiffsById((prev) => ({ ...prev, [checkpointId]: diffs }));
    } catch (err) {
      setErrorMsg(err instanceof Error ? err.message : String(err));
    } finally {
      setDiffLoadingId(null);
    }
  };

  const handleConfirmRestore = async (cp: TurnCheckpointSummary) => {
    if (!sessionId || restoringId) return;
    setRestoringId(cp.id);
    setErrorMsg(null);
    try {
      const res = await onRestoreCheckpoint(sessionId, cp.id);
      setConfirmRestoreId(null);
      setRestoreBanner({
        turnIndex: cp.turn_index,
        restoredCount: res.restored_files.length,
        deletedCount: res.deleted_files.length,
      });
      await loadCheckpoints();
    } catch (err) {
      setErrorMsg(err instanceof Error ? err.message : String(err));
    } finally {
      setRestoringId(null);
    }
  };

  return (
    <div
      style={{
        display: "flex",
        flexDirection: "column",
        height: "100%",
        width: "100%",
        minHeight: 0,
        backgroundColor: "var(--bg-canvas)",
      }}
    >
      {/* Header Toolbar */}
      <div
        style={{
          display: "flex",
          alignItems: "center",
          justifyContent: "space-between",
          gap: 8,
          padding: "10px 12px",
          backgroundColor: "var(--bg-panel)",
          borderBottom: "1px solid var(--border-hairline)",
          flexShrink: 0,
        }}
      >
        <div style={{ display: "flex", alignItems: "center", gap: 8, minWidth: 0 }}>
          <History size={14} style={{ color: "var(--accent-cyan)", flexShrink: 0 }} />
          <span style={{ fontSize: 13, fontWeight: 600, color: "var(--text-primary)" }}>
            Zaman Makinesi
          </span>
          {checkpoints.length > 0 && (
            <span
              className="mono"
              style={{
                fontSize: 11,
                padding: "1px 6px",
                borderRadius: 4,
                backgroundColor: "var(--bg-canvas)",
                border: "1px solid var(--border-hairline)",
                color: "var(--text-secondary)",
              }}
            >
              {checkpoints.length} kayıt
            </span>
          )}
        </div>

        <button
          type="button"
          disabled={!connected || !sessionId || loadingList}
          onClick={() => void loadCheckpoints()}
          aria-label="Kayıt noktalarını yenile"
          style={{
            display: "inline-flex",
            alignItems: "center",
            gap: 5,
            height: 28,
            padding: "0 10px",
            borderRadius: "var(--radius-sm)",
            border: "1px solid var(--border-hairline)",
            backgroundColor: "var(--bg-canvas)",
            color: "var(--text-secondary)",
            fontSize: 11.5,
          }}
        >
          <RefreshCw size={12} className={loadingList ? "spin" : undefined} />
          <span>Yenile</span>
        </button>
      </div>

      {/* Restore Status Toast Banner */}
      {restoreBanner && (
        <div
          role="status"
          aria-live="polite"
          style={{
            display: "flex",
            alignItems: "center",
            justifyContent: "space-between",
            gap: 10,
            padding: "8px 12px",
            backgroundColor: "var(--emerald-bg)",
            borderBottom: "1px solid var(--emerald-border)",
            color: "var(--emerald-text)",
            fontSize: 12,
            flexShrink: 0,
          }}
        >
          <div style={{ display: "flex", alignItems: "center", gap: 7 }}>
            <CheckCircle2 size={14} style={{ color: "var(--emerald)", flexShrink: 0 }} />
            <span>
              Tur #{restoreBanner.turnIndex} geri yüklendi —{" "}
              <strong>{restoreBanner.restoredCount}</strong> dosya geri alındı,{" "}
              <strong>{restoreBanner.deletedCount}</strong> dosya silindi.
            </span>
          </div>
          <button
            type="button"
            aria-label="Bildirimi kapat"
            onClick={() => setRestoreBanner(null)}
            style={{ color: "var(--emerald-text)", padding: 2 }}
          >
            <X size={13} />
          </button>
        </div>
      )}

      {/* Error Banner */}
      {errorMsg && (
        <div
          role="alert"
          style={{
            display: "flex",
            alignItems: "center",
            justifyContent: "space-between",
            gap: 8,
            padding: "8px 12px",
            backgroundColor: "var(--crimson-bg)",
            borderBottom: "1px solid rgba(239, 68, 68, 0.35)",
            color: "var(--crimson-text)",
            fontSize: 12,
            flexShrink: 0,
          }}
        >
          <div style={{ display: "flex", alignItems: "center", gap: 7, minWidth: 0 }}>
            <AlertCircle size={13} style={{ flexShrink: 0 }} />
            <span style={{ overflow: "hidden", textOverflow: "ellipsis" }}>
              {errorMsg}
            </span>
          </div>
          <button
            type="button"
            aria-label="Hatayı kapat"
            onClick={() => setErrorMsg(null)}
            style={{ color: "var(--crimson-text)", padding: 2 }}
          >
            <X size={13} />
          </button>
        </div>
      )}

      {/* Main Scrollable List */}
      <div
        style={{
          flex: 1,
          minHeight: 0,
          overflowY: "auto",
          padding: 12,
          display: "flex",
          flexDirection: "column",
          gap: 10,
        }}
      >
        {!connected || !sessionId ? (
          <div
            style={{
              padding: "28px 16px",
              textAlign: "center",
              color: "var(--text-muted)",
              fontSize: 12.5,
            }}
          >
            Kayıt noktalarını görmek için bir projeye ve aktif oturuma bağlan.
          </div>
        ) : loadingList && checkpoints.length === 0 ? (
          <div
            style={{
              display: "flex",
              alignItems: "center",
              justifyContent: "center",
              gap: 8,
              padding: "28px 16px",
              color: "var(--text-secondary)",
              fontSize: 12.5,
            }}
          >
            <Loader2 size={15} className="spin" />
            <span>Kayıt noktaları yükleniyor...</span>
          </div>
        ) : checkpoints.length === 0 ? (
          <div
            style={{
              padding: "28px 16px",
              textAlign: "center",
              color: "var(--text-muted)",
              fontSize: 12.5,
              borderRadius: "var(--radius-md)",
              border: "1px dashed var(--border-hairline)",
              backgroundColor: "var(--bg-panel)",
            }}
          >
            Bu oturum için henüz tur kayıt noktası oluşmadı.
          </div>
        ) : (
          checkpoints.map((cp) => {
            const isExpanded = expandedDiffId === cp.id;
            const isDiffLoading = diffLoadingId === cp.id;
            const diffs = diffsById[cp.id];
            const isConfirming = confirmRestoreId === cp.id;
            const isRestoring = restoringId === cp.id;

            return (
              <article
                key={cp.id}
                style={{
                  display: "flex",
                  flexDirection: "column",
                  borderRadius: "var(--radius-md)",
                  backgroundColor: "var(--bg-panel)",
                  border: isExpanded
                    ? "1px solid var(--border-accent)"
                    : "1px solid var(--border-hairline)",
                  overflow: "hidden",
                }}
              >
                {/* Checkpoint Summary Row */}
                <div
                  style={{
                    display: "flex",
                    flexDirection: "column",
                    gap: 8,
                    padding: "10px 12px",
                  }}
                >
                  <div
                    style={{
                      display: "flex",
                      alignItems: "center",
                      justifyContent: "space-between",
                      gap: 8,
                    }}
                  >
                    <div
                      style={{
                        display: "flex",
                        alignItems: "center",
                        gap: 8,
                        minWidth: 0,
                        flex: 1,
                      }}
                    >
                      <span
                        className="mono"
                        style={{
                          padding: "2px 6px",
                          borderRadius: 4,
                          backgroundColor: "var(--bg-active)",
                          border: "1px solid var(--border-accent)",
                          color: "var(--accent-cyan)",
                          fontSize: 11,
                          fontWeight: 600,
                          flexShrink: 0,
                        }}
                      >
                        #{cp.turn_index}
                      </span>
                      <span
                        title={cp.label}
                        style={{
                          fontSize: 12.5,
                          fontWeight: 500,
                          color: "var(--text-primary)",
                          overflow: "hidden",
                          textOverflow: "ellipsis",
                          whiteSpace: "nowrap",
                        }}
                      >
                        {cp.label || `Tur ${cp.turn_index}`}
                      </span>
                    </div>

                    <div
                      className="mono"
                      style={{
                        display: "flex",
                        alignItems: "center",
                        gap: 10,
                        fontSize: 11,
                        color: "var(--text-muted)",
                        flexShrink: 0,
                      }}
                    >
                      <span
                        style={{ display: "inline-flex", alignItems: "center", gap: 4 }}
                        title="Kayıtlı dosya sayısı"
                      >
                        <Files size={11} />
                        {cp.file_count} dosya
                      </span>
                      <span
                        style={{ display: "inline-flex", alignItems: "center", gap: 4 }}
                      >
                        <Clock size={11} />
                        {formatCheckpointTime(cp.created_at)}
                      </span>
                    </div>
                  </div>

                  {/* Action Buttons Row */}
                  <div
                    style={{
                      display: "flex",
                      alignItems: "center",
                      justifyContent: "space-between",
                      gap: 8,
                      flexWrap: "wrap",
                    }}
                  >
                    <button
                      type="button"
                      disabled={isDiffLoading}
                      onClick={() => void handleToggleDiff(cp.id)}
                      style={{
                        display: "inline-flex",
                        alignItems: "center",
                        gap: 5,
                        height: 26,
                        padding: "0 9px",
                        borderRadius: "var(--radius-sm)",
                        border: isExpanded
                          ? "1px solid var(--border-accent)"
                          : "1px solid var(--border-hairline)",
                        backgroundColor: isExpanded
                          ? "var(--bg-active)"
                          : "var(--bg-canvas)",
                        color: isExpanded
                          ? "var(--accent-cyan)"
                          : "var(--text-secondary)",
                        fontSize: 11.5,
                        fontWeight: 500,
                      }}
                    >
                      {isDiffLoading ? (
                        <Loader2 size={12} className="spin" />
                      ) : (
                        <FileDiff size={12} />
                      )}
                      <span>Diff Gör</span>
                      {isExpanded ? <ChevronUp size={11} /> : <ChevronDown size={11} />}
                    </button>

                    {isConfirming ? (
                      <div
                        style={{
                          display: "inline-flex",
                          alignItems: "center",
                          gap: 6,
                          padding: "2px 6px",
                          borderRadius: "var(--radius-sm)",
                          backgroundColor: "var(--amber-bg)",
                          border: "1px solid rgba(245, 158, 11, 0.35)",
                        }}
                      >
                        <span
                          style={{
                            fontSize: 11.5,
                            fontWeight: 500,
                            color: "#fde68a",
                          }}
                        >
                          Emin misin?
                        </span>
                        <button
                          type="button"
                          disabled={isRestoring}
                          onClick={() => void handleConfirmRestore(cp)}
                          style={{
                            display: "inline-flex",
                            alignItems: "center",
                            gap: 4,
                            height: 22,
                            padding: "0 8px",
                            borderRadius: 4,
                            backgroundColor: "var(--amber)",
                            color: "#0c0d10",
                            fontSize: 11,
                            fontWeight: 600,
                          }}
                        >
                          {isRestoring && <Loader2 size={11} className="spin" />}
                          <span>Onayla</span>
                        </button>
                        <button
                          type="button"
                          disabled={isRestoring}
                          onClick={() => setConfirmRestoreId(null)}
                          style={{
                            height: 22,
                            padding: "0 7px",
                            borderRadius: 4,
                            border: "1px solid var(--border-hairline)",
                            backgroundColor: "var(--bg-canvas)",
                            color: "var(--text-secondary)",
                            fontSize: 11,
                          }}
                        >
                          İptal
                        </button>
                      </div>
                    ) : (
                      <button
                        type="button"
                        disabled={restoringId !== null}
                        onClick={() => setConfirmRestoreId(cp.id)}
                        style={{
                          display: "inline-flex",
                          alignItems: "center",
                          gap: 5,
                          height: 26,
                          padding: "0 9px",
                          borderRadius: "var(--radius-sm)",
                          border: "1px solid rgba(245, 158, 11, 0.35)",
                          backgroundColor: "var(--amber-bg)",
                          color: "var(--amber)",
                          fontSize: 11.5,
                          fontWeight: 500,
                        }}
                      >
                        <RotateCcw size={12} />
                        <span>Bu Tura Dön</span>
                      </button>
                    )}
                  </div>
                </div>

                {/* Inline Unified Diff Viewer */}
                {isExpanded && (
                  <div
                    style={{
                      borderTop: "1px solid var(--border-hairline)",
                      backgroundColor: "var(--bg-canvas)",
                      padding: 10,
                      display: "flex",
                      flexDirection: "column",
                      gap: 10,
                    }}
                  >
                    {isDiffLoading ? (
                      <div
                        style={{
                          display: "flex",
                          alignItems: "center",
                          gap: 6,
                          color: "var(--text-secondary)",
                          fontSize: 12,
                          padding: "6px 2px",
                        }}
                      >
                        <Loader2 size={13} className="spin" />
                        <span>Değişiklikler hesaplanıyor...</span>
                      </div>
                    ) : !diffs || diffs.length === 0 ? (
                      <div
                        style={{
                          color: "var(--text-muted)",
                          fontSize: 12,
                          padding: "4px 2px",
                        }}
                      >
                        Mevcut çalışma alanı ile bu kayıt noktası arasında fark yok.
                      </div>
                    ) : (
                      diffs.map((entry) => {
                        const badge = diffStatusBadge(entry.status);
                        const lines = entry.unified_diff
                          ? entry.unified_diff.split("\n")
                          : [];

                        return (
                          <div
                            key={`${cp.id}:${entry.path}`}
                            style={{
                              borderRadius: "var(--radius-sm)",
                              border: "1px solid var(--border-hairline)",
                              overflow: "hidden",
                            }}
                          >
                            <div
                              style={{
                                display: "flex",
                                alignItems: "center",
                                justifyContent: "space-between",
                                gap: 8,
                                padding: "6px 9px",
                                backgroundColor: "var(--bg-panel)",
                                borderBottom: "1px solid var(--border-hairline)",
                              }}
                            >
                              <div
                                style={{
                                  display: "flex",
                                  alignItems: "center",
                                  gap: 7,
                                  minWidth: 0,
                                  flex: 1,
                                }}
                              >
                                <span
                                  style={{
                                    padding: "1px 6px",
                                    borderRadius: 4,
                                    fontSize: 10.5,
                                    fontWeight: 600,
                                    color: badge.color,
                                    backgroundColor: badge.bg,
                                    border: `1px solid ${badge.border}`,
                                    flexShrink: 0,
                                  }}
                                >
                                  {badge.label}
                                </span>
                                <span
                                  className="mono"
                                  title={entry.path}
                                  style={{
                                    fontSize: 11.5,
                                    color: "var(--text-primary)",
                                    overflow: "hidden",
                                    textOverflow: "ellipsis",
                                    whiteSpace: "nowrap",
                                  }}
                                >
                                  {entry.path}
                                </span>
                              </div>

                              <div
                                className="mono"
                                style={{
                                  display: "flex",
                                  alignItems: "center",
                                  gap: 6,
                                  fontSize: 11,
                                  flexShrink: 0,
                                }}
                              >
                                <span style={{ color: "var(--emerald)" }}>
                                  +{entry.added_lines}
                                </span>
                                <span style={{ color: "var(--crimson-text)" }}>
                                  -{entry.removed_lines}
                                </span>
                              </div>
                            </div>

                            {lines.length > 0 && (
                              <pre
                                className="mono"
                                style={{
                                  margin: 0,
                                  padding: "6px 0",
                                  fontSize: 11,
                                  lineHeight: 1.45,
                                  overflowX: "auto",
                                  maxHeight: 240,
                                  overflowY: "auto",
                                  backgroundColor: "#08090c",
                                }}
                              >
                                {lines.map((line, idx) => {
                                  const isAdd =
                                    line.startsWith("+") && !line.startsWith("+++");
                                  const isDel =
                                    line.startsWith("-") && !line.startsWith("---");
                                  const isHunk = line.startsWith("@@");

                                  return (
                                    <div
                                      key={idx}
                                      style={{
                                        padding: "0 10px",
                                        whiteSpace: "pre",
                                        backgroundColor: isAdd
                                          ? "rgba(34, 197, 94, 0.12)"
                                          : isDel
                                            ? "rgba(239, 68, 68, 0.14)"
                                            : isHunk
                                              ? "rgba(14, 165, 233, 0.08)"
                                              : "transparent",
                                        color: isAdd
                                          ? "var(--emerald-text)"
                                          : isDel
                                            ? "var(--crimson-text)"
                                            : isHunk
                                              ? "var(--accent-cyan)"
                                              : "var(--text-secondary)",
                                      }}
                                    >
                                      {line || " "}
                                    </div>
                                  );
                                })}
                              </pre>
                            )}
                          </div>
                        );
                      })
                    )}
                  </div>
                )}
              </article>
            );
          })
        )}
      </div>
    </div>
  );
}
