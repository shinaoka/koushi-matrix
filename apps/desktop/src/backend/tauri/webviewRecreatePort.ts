import { invoke } from "@tauri-apps/api/core";

import {
  createWebviewRecreateBoot,
  type WebviewRecreateAvailability,
  type WebviewRecreatePort
} from "../../domain/webviewRecreate";
import { isTauriRuntime } from "../runtimeEnvironment";

const UNSUPPORTED: WebviewRecreateAvailability = {
  supported: false,
  optedIn: false,
  phase: "idle",
  completedAttempts: 0
};

/** #2626: Tauri transport for the experimental Recreate WebView diagnostic. */
export const webviewRecreatePort: WebviewRecreatePort = {
  async availability() {
    if (!isTauriRuntime()) return UNSUPPORTED;
    return invoke<WebviewRecreateAvailability>("get_webview_recreate_availability");
  },
  async setOptIn(optedIn) {
    if (!isTauriRuntime()) return UNSUPPORTED;
    return invoke<WebviewRecreateAvailability>("set_webview_recreate_opt_in", { optedIn });
  },
  async recordDeferred(reason) {
    if (!isTauriRuntime()) return;
    await invoke("record_webview_recreate_deferred", { reason });
  },
  async request(handoff) {
    if (!isTauriRuntime()) throw "unsupported";
    return invoke<number>("request_webview_recreate", { handoff });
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
