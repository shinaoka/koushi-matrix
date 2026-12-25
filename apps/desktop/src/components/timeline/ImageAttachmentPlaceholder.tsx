import type { CSSProperties } from "react";
import { Download, ImageIcon } from "lucide-react";

import { formatDimensions } from "../../app/uiShared";
import type { OperationFailureKind, TimelineMediaDownloadState } from "../../domain/types";
import { t } from "../../i18n/messages";

export function formatMediaBytes(size: number | null): string | null {
  if (size === null || !Number.isFinite(size) || size < 0) {
    return null;
  }
  if (size < 1024) {
    return `${size} B`;
  }
  if (size < 1024 * 1024) {
    return `${Math.round(size / 1024)} KB`;
  }
  return `${(size / (1024 * 1024)).toFixed(1)} MB`;
}

/**
 * Shared placeholder card for an image attachment that has not loaded or cannot
 * be decoded by the host webview (#2357). Reused by both the timeline image
 * card and the image viewer so undecodable formats (`image/heif`, `image/avif`
 * when the runtime probe says no, or an `<img>` that fires `error`) present the
 * same filename, type, size, and Save action.
 */
export function ImageAttachmentPlaceholder({
  filename,
  mimetype,
  size,
  width = null,
  height = null,
  downloadKind,
  failureKind,
  progressPercent = null,
  onSave,
  className,
  style
}: {
  filename: string;
  mimetype: string | null;
  size: number | null;
  width?: number | null;
  height?: number | null;
  downloadKind?: TimelineMediaDownloadState["kind"];
  failureKind?: OperationFailureKind;
  progressPercent?: number | null;
  onSave?: () => void;
  className?: string;
  style?: CSSProperties;
}) {
  const metadata = [
    mimetype,
    formatMediaBytes(size),
    formatDimensions(width, height)
  ].filter((value): value is string => Boolean(value));

  return (
    <div
      className={
        className
          ? `message-media-image-placeholder ${className}`
          : "message-media-image-placeholder"
      }
      style={style}
    >
      <ImageIcon className="message-media-icon" size={28} aria-hidden="true" />
      <span className="message-media-placeholder-title" dir="auto">
        {filename}
      </span>
      {metadata.length > 0 ? (
        <span className="message-media-placeholder-meta">{metadata.join(" · ")}</span>
      ) : null}
      {downloadKind === "pending" ? (
        <span className="message-media-placeholder-meta">
          {t("timeline.mediaDownloadPending")}
        </span>
      ) : null}
      {downloadKind === "failed" ? (
        <span className="message-media-error">
          {failureKind === "tooLarge"
            ? t("timeline.mediaDownloadTooLarge")
            : t("timeline.mediaDownloadFailed")}
        </span>
      ) : null}
      {progressPercent !== null ? (
        <span className="message-media-placeholder-meta">
          {t("timeline.mediaUploadProgress", { percent: progressPercent })}
        </span>
      ) : null}
      {onSave ? (
        <button
          className="dialog-button message-media-placeholder-save"
          type="button"
          aria-label={t("timeline.downloadMedia", { filename })}
          onClick={(event) => {
            event.stopPropagation();
            onSave();
          }}
        >
          <Download size={14} aria-hidden="true" />
          <span>{t("settings.propertySave")}</span>
        </button>
      ) : null}
    </div>
  );
}
