//! Global keyboard shortcuts, approval shortcut, outside-click, and drawer resize drag.

import { useEffect, type Dispatch, type MutableRefObject, type SetStateAction } from "react";
import type { InputRequest } from "../lib/protocol";
import type { FeroWorkbenchState } from "../store/useFeroStore";
import type { ApprovalResponseOptions } from "../components/ChatPanel";

export interface UseKeyboardShortcutsParams {
  projectPopRef: MutableRefObject<HTMLDivElement | null>;
  resizingRef: MutableRefObject<boolean>;
  firstPending: InputRequest | null;
  projectMenuOpen: boolean;
  activeModalView: FeroWorkbenchState["activeModalView"];
  setProjectMenuOpen: Dispatch<SetStateAction<boolean>>;
  setState: Dispatch<SetStateAction<FeroWorkbenchState>>;
  handleToggleBrowserDrawer: () => void;
  handleToggleHistoryDrawer: () => void;
  handleRespondApproval: (requestId: string, options: ApprovalResponseOptions) => Promise<void>;
}

export function useKeyboardShortcuts({
  projectPopRef,
  resizingRef,
  firstPending,
  projectMenuOpen,
  activeModalView,
  setProjectMenuOpen,
  setState,
  handleRespondApproval,
}: UseKeyboardShortcutsParams) {
  useEffect(() => {
    if (!projectMenuOpen) return;
    const onDocClick = (e: MouseEvent) => {
      if (projectPopRef.current && !projectPopRef.current.contains(e.target as Node)) {
        setProjectMenuOpen(false);
      }
    };
    document.addEventListener("mousedown", onDocClick);
    return () => document.removeEventListener("mousedown", onDocClick);
  }, [projectMenuOpen]);

  // Close modal overlay on Escape
  useEffect(() => {
    if (!activeModalView) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        setState((prev) => ({ ...prev, activeModalView: null }));
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [activeModalView, setState]);

  // Resizable right drawer left-edge drag handle
  const handleStartResize = (e: React.MouseEvent) => {
    e.preventDefault();
    resizingRef.current = true;
    const onMove = (ev: MouseEvent) => {
      if (!resizingRef.current) return;
      const nextWidth = Math.max(
        360,
        Math.min(Math.floor(window.innerWidth * 0.78), window.innerWidth - ev.clientX),
      );
      setState((prev) => ({
        ...prev,
        rightDrawerMaximized: false,
        rightDrawerWidth: nextWidth,
      }));
    };
    const onUp = () => {
      resizingRef.current = false;
      window.removeEventListener("mousemove", onMove);
      window.removeEventListener("mouseup", onUp);
    };
    window.addEventListener("mousemove", onMove);
    window.addEventListener("mouseup", onUp);
  };



  useEffect(() => {
    if (!firstPending || firstPending.kind.kind !== "permission_approval") return;
    const onKeyDown = (e: KeyboardEvent) => {
      const tag = (e.target as HTMLElement | null)?.tagName;
      if (tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT") return;
      const key = e.key.toLowerCase();
      if (key === "y") {
        e.preventDefault();
        void handleRespondApproval(firstPending.request_id, { approved: true });
      } else if (key === "a") {
        e.preventDefault();
        void handleRespondApproval(firstPending.request_id, {
          approved: true,
          rememberForSession: true,
        });
      } else if (key === "n") {
        e.preventDefault();
        void handleRespondApproval(firstPending.request_id, { approved: false });
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [firstPending, handleRespondApproval]);

  // Safety-net pending-input sync while an agent turn is active


  return { handleStartResize };
}
