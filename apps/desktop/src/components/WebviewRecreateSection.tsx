import { useEffect, useState } from "react";
import { FlaskConical } from "lucide-react";

import type {
  WebviewRecreateAvailability,
  WebviewRecreatePort,
  WebviewRecreateRequestResult
} from "../domain/webviewRecreate";
import { type MessageId, t } from "../i18n/messages";
import { ICON_SIZE } from "../app/uiShared";

function resultMessage(result: WebviewRecreateRequestResult): MessageId {
  switch (result.kind) {
    case "accepted":
      return "diagnostics.webviewRecreate.running";
    case "busy":
      return "diagnostics.webviewRecreate.busy";
    case "rejected":
      return result.reason === "already_running"
        ? "diagnostics.webviewRecreate.busy"
        : "diagnostics.webviewRecreate.rejected";
    case "deferred":
      switch (result.reason) {
        case "draft_persistence_pending":
          return "diagnostics.webviewRecreate.deferredDraft";
        case "send_in_flight":
          return "diagnostics.webviewRecreate.deferredSend";
        case "attachment_staging":
          return "diagnostics.webviewRecreate.deferredAttachment";
        case "not_ready":
          return "diagnostics.webviewRecreate.deferredNotReady";
      }
  }
}

/**
 * #2626: experimental, opt-in Recreate WebView control inside the diagnostics
 * dialog. Renders nothing unless this build and platform support it.
 */
export function WebviewRecreateSection({
  port,
  onRecreate
}: {
  port: WebviewRecreatePort;
  onRecreate: () => Promise<WebviewRecreateRequestResult>;
}) {
  const [availability, setAvailability] = useState<WebviewRecreateAvailability | null>(null);
  const [status, setStatus] = useState<MessageId | null>(null);
  const [running, setRunning] = useState(false);

  useEffect(() => {
    let cancelled = false;
    port
      .availability()
      .then((next) => {
        if (!cancelled) setAvailability(next);
      })
      .catch(() => undefined);
    return () => {
      cancelled = true;
    };
  }, [port]);

  if (!availability?.supported) return null;

  async function toggle(optedIn: boolean) {
    try {
      setAvailability(await port.setOptIn(optedIn));
    } catch {
      // The checkbox keeps showing the last confirmed state.
    }
  }

  async function recreate() {
    if (running) return;
    setRunning(true);
    const result = await onRecreate();
    setStatus(resultMessage(result));
    // An accepted request retires this renderer; keep the control disabled.
    if (result.kind !== "accepted") setRunning(false);
  }

  const idle = availability.phase === "idle";
  return (
    <section className="diagnostics-experimental" aria-label={t("diagnostics.webviewRecreate.title")}>
      <div className="diagnostics-experimental-title">
        <FlaskConical size={ICON_SIZE.small} aria-hidden="true" />
        <span>{t("diagnostics.webviewRecreate.title")}</span>
      </div>
      <p className="diagnostics-experimental-description">
        {t("diagnostics.webviewRecreate.description")}
      </p>
      <div className="diagnostics-experimental-controls">
        <label className="diagnostics-experimental-opt-in">
          <input
            type="checkbox"
            checked={availability.optedIn}
            disabled={running}
            onChange={(event) => {
              void toggle(event.currentTarget.checked);
            }}
          />
          <span>{t("diagnostics.webviewRecreate.optIn")}</span>
        </label>
        <button
          className="dialog-button"
          type="button"
          disabled={!availability.optedIn || running || !idle}
          onClick={() => {
            void recreate();
          }}
        >
          {t("diagnostics.webviewRecreate.action")}
        </button>
      </div>
      <p className="diagnostics-status" role="status">
        {status ? t(status) : null}
      </p>
    </section>
  );
}
