import { invoke } from "@tauri-apps/api/core";

import {
  createWebviewRecreateBoot,
  type WebviewRecreatePort
} from "../../domain/webviewRecreate";
import { isTauriRuntime } from "../runtimeEnvironment";

/** #2626: Tauri transport for the experimental Recreate WebView action. */
export const webviewRecreatePort: WebviewRecreatePort = {
  async recordDeferred(attempt, reason, notice) {
    if (!isTauriRuntime()) return;
    await invoke("record_webview_recreate_deferred", { attempt, reason, notice });
  },
  async request(attempt, handoff, recovery) {
    if (!isTauriRuntime()) throw "unsupported";
    return invoke<number>("request_webview_recreate", { attempt, handoff, recovery });
  },
  async takeHandoff() {
    if (!isTauriRuntime()) return null;
    return invoke("take_webview_recreate_handoff");
  },
  async complete(completion) {
    if (!isTauriRuntime()) return false;
    return invoke<boolean>("complete_webview_recreate", { completion });
  }
};

/** The process-wide boot of this renderer (a no-op unless it replaced one). */
export const webviewRecreateBoot = createWebviewRecreateBoot({
  port: webviewRecreatePort,
  root: typeof document === "undefined" ? { classList: { add() {}, remove() {} } } : document.documentElement
});
