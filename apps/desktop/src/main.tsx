import React from "react";
import { createRoot } from "react-dom/client";

import "./bootErrorCapture";
import { App } from "./App";
import { probeAvifDecodeSupport } from "./backend/imageDecodeSupport";
import { webviewRecreateBoot } from "./backend/tauri/webviewRecreatePort";
import { timelineViewportSessionMemory } from "./components/timeline/TimelineViewportAnchors";
import { installJsErrorCapture } from "./domain/jsErrorLog";
import "katex/dist/katex.min.css";
import "./styles.css";

installJsErrorCapture(window);
void probeAvifDecodeSupport();

function renderApp(): void {
  createRoot(document.getElementById("root") as HTMLElement).render(
    <React.StrictMode>
      <App />
    </React.StrictMode>
  );
}

// #2626: a renderer that replaced a recreated WebView seeds its viewport memory
// before the first render; every other boot finds no handoff and renders.
void webviewRecreateBoot
  .load(timelineViewportSessionMemory)
  .catch(() => false)
  .finally(renderApp);
