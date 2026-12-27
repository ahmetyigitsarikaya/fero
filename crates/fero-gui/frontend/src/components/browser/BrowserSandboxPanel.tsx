//! Modular BrowserSandboxPanel orchestrating toolbar, element picker bar, viewport, and inspector tabs.

import { useCallback, useEffect, useRef, useState } from "react";
import type { BrowserPickElementResult } from "../../lib/rpcClient";
import { BrowserInspectorTabs } from "./BrowserInspectorTabs";
import { BrowserToolbar } from "./BrowserToolbar";
import {
  detectViewportPreset,
  formatCombo,
  formatPickedSnippet,
  mapMouseButton,
  mapPointerToViewport,
  MODIFIER_KEYS,
  type BrowserSandboxPanelProps,
  type ViewportPreset,
} from "./browserUtils";
import { BrowserViewport } from "./BrowserViewport";
import { ElementPickerBar } from "./ElementPickerBar";

export function BrowserSandboxPanel({
  browser,
  connected,
  onOpen,
  onNavigate,
  onPause,
  onMouseInput,
  onKeyInput,
  onClose,
  onClearConsole,
  onClearNetwork,
  onViewport,
  onPickElement,
  onInsertIntoChat,
}: BrowserSandboxPanelProps) {
  const [urlInput, setUrlInput] = useState(browser.url || "https://example.com");
  const [urlFocused, setUrlFocused] = useState(false);
  const [launchHeadless, setLaunchHeadless] = useState(true);
  const [busyAction, setBusyAction] = useState<string | null>(null);
  const [consoleOpen, setConsoleOpen] = useState(false);
  const [devtoolsTab, setDevtoolsTab] = useState<"console" | "network">("console");
  const [viewportFocused, setViewportFocused] = useState(false);
  const [watchHintVisible, setWatchHintVisible] = useState(false);
  const [pickMode, setPickMode] = useState(false);
  const [picking, setPicking] = useState(false);
  const [pickedElement, setPickedElement] = useState<BrowserPickElementResult | null>(
    null,
  );
  const [insertedFeedback, setInsertedFeedback] = useState(false);

  const imgRef = useRef<HTMLImageElement | null>(null);
  const viewportRef = useRef<HTMLDivElement | null>(null);
  const lastMoveSentRef = useRef(0);
  const watchHintTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const insertedTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  useEffect(() => {
    if (!urlFocused && browser.url) {
      setUrlInput(browser.url);
    }
  }, [browser.url, urlFocused]);

  useEffect(() => {
    if (browser.pausedByUser) {
      setWatchHintVisible(false);
    }
  }, [browser.pausedByUser]);

  useEffect(() => {
    if (!browser.active) {
      setPickMode(false);
      setPickedElement(null);
      setPicking(false);
    }
  }, [browser.active]);

  useEffect(() => {
    return () => {
      if (watchHintTimerRef.current) {
        clearTimeout(watchHintTimerRef.current);
      }
      if (insertedTimerRef.current) {
        clearTimeout(insertedTimerRef.current);
      }
    };
  }, []);

  const totalErrorCount = browser.consoleErrorCount + browser.networkErrorCount;
  const viewportW = browser.frame?.width || browser.viewportWidth || 1280;
  const viewportH = browser.frame?.height || browser.viewportHeight || 800;
  const activePreset = detectViewportPreset(browser.viewportWidth || viewportW);

  const handleLaunch = async (e?: React.FormEvent) => {
    if (e) e.preventDefault();
    if (!connected || busyAction) return;
    setBusyAction("open");
    try {
      const target = urlInput.trim() || undefined;
      await onOpen(target, launchHeadless);
    } finally {
      setBusyAction(null);
    }
  };

  const handleUrlSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!connected || busyAction) return;
    const raw = urlInput.trim();
    if (!raw) return;
    const normalized =
      raw.startsWith("http://") ||
      raw.startsWith("https://") ||
      raw.startsWith("about:")
        ? raw
        : `https://${raw}`;
    setUrlInput(normalized);

    if (!browser.active) {
      setBusyAction("open");
      try {
        await onOpen(normalized, launchHeadless);
      } finally {
        setBusyAction(null);
      }
      return;
    }

    setBusyAction("navigate");
    try {
      await onNavigate(normalized);
    } finally {
      setBusyAction(null);
    }
  };

  const handleTogglePause = async () => {
    if (!connected || !browser.active || busyAction) return;
    setBusyAction("pause");
    try {
      const nextPaused = !browser.pausedByUser;
      await onPause(nextPaused);
      if (nextPaused) {
        setTimeout(() => viewportRef.current?.focus(), 0);
      }
    } finally {
      setBusyAction(null);
    }
  };

  const handleCloseBrowser = async () => {
    if (!connected || !browser.active || busyAction) return;
    setBusyAction("close");
    try {
      await onClose();
    } finally {
      setBusyAction(null);
    }
  };

  const handleSelectViewportPreset = async (preset: ViewportPreset) => {
    if (!connected || !browser.active || busyAction) return;
    setBusyAction(`viewport:${preset}`);
    try {
      await onViewport({ preset });
    } finally {
      setBusyAction(null);
    }
  };

  const handleInsertPickedElement = () => {
    if (!pickedElement || !pickedElement.found || !onInsertIntoChat) return;
    onInsertIntoChat(formatPickedSnippet(pickedElement));
    setInsertedFeedback(true);
    if (insertedTimerRef.current) {
      clearTimeout(insertedTimerRef.current);
    }
    insertedTimerRef.current = setTimeout(() => {
      setInsertedFeedback(false);
    }, 1800);
  };

  const showWatchHint = useCallback(() => {
    setWatchHintVisible(true);
    if (watchHintTimerRef.current) {
      clearTimeout(watchHintTimerRef.current);
    }
    watchHintTimerRef.current = setTimeout(() => {
      setWatchHintVisible(false);
    }, 3600);
  }, []);

  const handleViewportMouseDown = (e: React.MouseEvent<HTMLDivElement>) => {
    if (!browser.active) return;

    if (pickMode) {
      const img = imgRef.current;
      if (!img || picking) return;
      const coords = mapPointerToViewport(e.clientX, e.clientY, img, viewportW, viewportH);
      if (!coords) return;
      e.preventDefault();
      setPicking(true);
      setInsertedFeedback(false);
      void onPickElement(coords.x, coords.y)
        .then((res) => {
          setPickedElement(res);
        })
        .finally(() => {
          setPicking(false);
        });
      return;
    }

    if (!browser.pausedByUser) {
      showWatchHint();
      return;
    }
    viewportRef.current?.focus();
    const img = imgRef.current;
    if (!img) return;
    const coords = mapPointerToViewport(e.clientX, e.clientY, img, viewportW, viewportH);
    if (!coords) return;
    e.preventDefault();
    void onMouseInput({
      kind: "down",
      x: coords.x,
      y: coords.y,
      button: mapMouseButton(e.button),
    });
  };

  const handleViewportMouseUp = (e: React.MouseEvent<HTMLDivElement>) => {
    if (!browser.active || !browser.pausedByUser || pickMode) return;
    const img = imgRef.current;
    if (!img) return;
    const coords = mapPointerToViewport(e.clientX, e.clientY, img, viewportW, viewportH);
    if (!coords) return;
    e.preventDefault();
    void onMouseInput({
      kind: "up",
      x: coords.x,
      y: coords.y,
      button: mapMouseButton(e.button),
    });
  };

  const handleViewportMouseMove = (e: React.MouseEvent<HTMLDivElement>) => {
    if (!browser.active || !browser.pausedByUser || pickMode) return;
    const now = performance.now();
    if (now - lastMoveSentRef.current < 50) return;
    const img = imgRef.current;
    if (!img) return;
    const coords = mapPointerToViewport(e.clientX, e.clientY, img, viewportW, viewportH);
    if (!coords) return;
    lastMoveSentRef.current = now;
    void onMouseInput({
      kind: "move",
      x: coords.x,
      y: coords.y,
    });
  };

  const handleViewportWheel = (e: React.WheelEvent<HTMLDivElement>) => {
    if (!browser.active || !browser.pausedByUser || pickMode) return;
    const img = imgRef.current;
    if (!img) return;
    const coords = mapPointerToViewport(e.clientX, e.clientY, img, viewportW, viewportH);
    if (!coords) return;
    void onMouseInput({
      kind: "wheel",
      x: coords.x,
      y: coords.y,
      delta_y: Math.round(e.deltaY),
    });
  };

  const handleViewportKeyDown = (e: React.KeyboardEvent<HTMLDivElement>) => {
    if (!browser.active || !browser.pausedByUser) return;

    // Shift+Escape releases focus back to host UI so keyboard users are never trapped.
    if (e.key === "Escape" && e.shiftKey) {
      e.preventDefault();
      viewportRef.current?.blur();
      return;
    }

    if (MODIFIER_KEYS.has(e.key)) return;
    e.preventDefault();
    e.stopPropagation();

    if (e.ctrlKey || e.metaKey || e.altKey) {
      void onKeyInput({
        kind: "combo",
        combo: formatCombo(e),
      });
      return;
    }

    if (e.key.length === 1) {
      void onKeyInput({
        kind: "char",
        text: e.key,
      });
      return;
    }

    void onKeyInput({
      kind: "down",
      key: e.key,
    });
  };

  const handleViewportKeyUp = (e: React.KeyboardEvent<HTMLDivElement>) => {
    if (!browser.active || !browser.pausedByUser) return;
    if (MODIFIER_KEYS.has(e.key)) return;
    if (e.ctrlKey || e.metaKey || e.altKey || e.key.length === 1) return;
    e.preventDefault();
    void onKeyInput({
      kind: "up",
      key: e.key,
    });
  };

  const statusMeta = !browser.active
    ? {
        label: "Kapalı",
        dotColor: "var(--text-muted)",
        borderColor: "var(--border-hairline)",
        textColor: "var(--text-muted)",
      }
    : browser.pausedByUser
      ? {
          label: "Senin Kontrolünde",
          dotColor: "var(--amber)",
          borderColor: "rgba(245, 158, 11, 0.4)",
          textColor: "var(--amber)",
        }
      : {
          label: "AI Kontrolünde",
          dotColor: "#3b82f6",
          borderColor: "rgba(59, 130, 246, 0.4)",
          textColor: "#93c5fd",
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

      <BrowserToolbar
        browser={browser}
        connected={connected}
        statusMeta={statusMeta}
        busyAction={busyAction}
        activePreset={activePreset}
        pickMode={pickMode}
        setPickMode={setPickMode}
        consoleOpen={consoleOpen}
        setConsoleOpen={setConsoleOpen}
        totalErrorCount={totalErrorCount}
        urlInput={urlInput}
        setUrlInput={setUrlInput}
        setUrlFocused={setUrlFocused}
        onUrlSubmit={handleUrlSubmit}
        onSelectViewportPreset={handleSelectViewportPreset}
        onTogglePause={handleTogglePause}
        onCloseBrowser={handleCloseBrowser}
      />

      <ElementPickerBar
        browser={browser}
        pickMode={pickMode}
        picking={picking}
        pickedElement={pickedElement}
        setPickedElement={setPickedElement}
        insertedFeedback={insertedFeedback}
        onInsertIntoChat={onInsertIntoChat}
        onInsertPickedElement={handleInsertPickedElement}
      />

      <BrowserViewport
        browser={browser}
        connected={connected}
        busyAction={busyAction}
        pickMode={pickMode}
        viewportFocused={viewportFocused}
        setViewportFocused={setViewportFocused}
        watchHintVisible={watchHintVisible}
        viewportW={viewportW}
        viewportH={viewportH}
        urlInput={urlInput}
        setUrlInput={setUrlInput}
        launchHeadless={launchHeadless}
        setLaunchHeadless={setLaunchHeadless}
        viewportRef={viewportRef}
        imgRef={imgRef}
        onLaunch={handleLaunch}
        onTogglePause={handleTogglePause}
        onMouseDown={handleViewportMouseDown}
        onMouseUp={handleViewportMouseUp}
        onMouseMove={handleViewportMouseMove}
        onWheel={handleViewportWheel}
        onKeyDown={handleViewportKeyDown}
        onKeyUp={handleViewportKeyUp}
      />

      <BrowserInspectorTabs
        browser={browser}
        consoleOpen={consoleOpen}
        devtoolsTab={devtoolsTab}
        setDevtoolsTab={setDevtoolsTab}
        totalErrorCount={totalErrorCount}
        onClearConsole={onClearConsole}
        onClearNetwork={onClearNetwork}
      />
    </div>
  );
}
