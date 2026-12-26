import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { App } from "./App";
import { InteractionAppWindow } from "./components/InteractionAppWindow";
import { InteractionHudWindow } from "./components/InteractionHudWindow";
import { InteractionOverlayWindow } from "./components/InteractionOverlayWindow";
import "./styles/theme.css";

function resolveRootView() {
  if (typeof window !== "undefined") {
    const windowMode = new URLSearchParams(window.location.search).get("window");
    if (windowMode === "overlay") {
      return <InteractionOverlayWindow />;
    }
    if (windowMode === "hud") {
      return <InteractionHudWindow />;
    }
    if (windowMode === "interaction-app") {
      return <InteractionAppWindow />;
    }
  }
  return <App />;
}

createRoot(document.getElementById("root")!).render(
  <StrictMode>{resolveRootView()}</StrictMode>,
);
