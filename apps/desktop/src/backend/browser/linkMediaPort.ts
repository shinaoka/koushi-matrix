import type { LinkMediaPort } from "../linkMediaPort";
import {
  renderableMediaDownloadSourceUrl,
  renderableMediaDownloadStillSourceUrl
} from "../linkMediaPort";

const BROWSER_MEDIA_PROTOCOL_BASE = "koushi-media://localhost/";
const BROWSER_THUMBNAIL_PROTOCOL_BASE = "koushi-thumbnail://localhost/";

export const browserLinkMediaPort: LinkMediaPort = {
  async openHttpUrl(url) {
    window.open(url, "_blank", "noopener,noreferrer");
  },
  mediaSourceUrl(sourceRef, mimeType) {
    if (sourceRef.startsWith("download/")) {
      return (
        renderableMediaDownloadSourceUrl(
          sourceRef,
          mimeType,
          BROWSER_MEDIA_PROTOCOL_BASE
        ) ?? ""
      );
    }
    return sourceRef;
  },
  mediaStillSourceUrl(sourceRef) {
    if (sourceRef.startsWith("download/")) {
      return renderableMediaDownloadStillSourceUrl(sourceRef, BROWSER_MEDIA_PROTOCOL_BASE);
    }
    return null;
  },
  renderableThumbnailSourceUrl(sourceRef) {
    if (/^gif-remote\/[0-9a-f]{16}$/.test(sourceRef)) {
      return `${BROWSER_THUMBNAIL_PROTOCOL_BASE}${sourceRef}`;
    }
    return /^(?:data:|blob:|asset:|https?:\/\/)/.test(sourceRef) ? sourceRef : null;
  },
  renderableThumbnailStillSourceUrl(sourceRef) {
    if (/^(?:avatar|link-preview|image-pack|gif-remote)\/[0-9a-f]{16}$/.test(sourceRef)) {
      return `${BROWSER_THUMBNAIL_PROTOCOL_BASE}gif-still/${sourceRef}`;
    }
    return null;
  },
  renderableMediaDownloadSourceUrl(sourceRef, mimeType) {
    return renderableMediaDownloadSourceUrl(
      sourceRef,
      mimeType,
      BROWSER_MEDIA_PROTOCOL_BASE
    );
  },
  async saveMediaFile() {},
  // The browser QA shell has no managed cache to hold (#2509).
  async holdDownloadedMedia() {
    return undefined;
  },
  async renewDownloadedMediaLease() {
    // The browser shell never grants a lease, so there is none to renew.
    return false;
  },
  async releaseDownloadedMedia() {},
  async readDownloadedText() {
    // The browser QA shell has no media cache to read; the card falls back to
    // the plain download card (#2096).
    throw new Error("text preview is unavailable in the browser shell");
  },
  async readDownloadedMarkdown() {
    throw new Error("document preview is unavailable in the browser shell");
  },
  async readDownloadedMarkdownDiff() {
    throw new Error("document diff is unavailable in the browser shell");
  },
  async readDownloadedPdf() {
    throw new Error("PDF preview is unavailable in the browser shell");
  },
  async readDownloadedMediaBytes() {
    throw new Error("media playback is unavailable in the browser shell");
  }
};
