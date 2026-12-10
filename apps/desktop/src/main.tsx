import React from "react";
import { createRoot } from "react-dom/client";

import "./bootErrorCapture";
import { App } from "./App";
import { probeAvifDecodeSupport } from "./backend/imageDecodeSupport";
import { installJsErrorCapture } from "./domain/jsErrorLog";
import "katex/dist/katex.min.css";
import "./styles.css";

installJsErrorCapture(window);
void probeAvifDecodeSupport();

createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    <App />
  </React.StrictMode>
);
