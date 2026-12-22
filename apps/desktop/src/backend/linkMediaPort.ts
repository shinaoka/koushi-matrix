import type { TimelineItem } from "../domain/coreEvents";
import { canDecodeImageMime } from "./imageDecodeSupport";

/**
 * Facts the save-name policy needs beyond the attachment's own filename (#1135).
 * The renderer resolves them where the platform facts live: the media kind from
 * the item, and the event's local offset from `Date`.
 */
export type MediaSaveNameFacts = {
  kind: "image" | "file";
  timestampMs: number | null;
};

const DOWNLOAD_SOURCE_REF =
  /^download\/(\d{1,16})\/(\d{1,16})(?:\/(\d{1,16}x\d{1,16}))?$/;

/** The protocol maps a fixed token to a response Content-Type, never a path. */
const MEDIA_DOWNLOAD_MIME_TOKENS: Readonly<Record<string, string>> = {
  "image/png": "png",
  "image/jpeg": "jpg",
  "image/jpg": "jpg",
  "image/gif": "gif",
  "image/webp": "webp",
  "image/avif": "avif",
  "video/mp4": "mp4",
  "video/webm": "webm",
  "video/x-m4v": "m4v",
  "video/quicktime": "mov",
  // #2096: the inline player's audio types. The list mirrors the protocol's
  // `MIME_TOKENS`; a type without a token keeps the plain download card.
  "audio/mpeg": "mp3",
  "audio/mp4": "m4a",
  "audio/x-m4a": "m4a",
  "audio/aac": "aac",
  "audio/wav": "wav",
  "audio/x-wav": "wav",
  "audio/vnd.wave": "wav",
  "audio/wave": "wav",
  "audio/x-pn-wav": "wav",
  "audio/flac": "flac",
  "audio/ogg": "ogg",
  "audio/opus": "opus"
};

/**
 * Look up the `koushi-media` protocol token for a MIME type (#2316).
 * Shared with the timeline card so inline playback and `mediaSourceUrl`
 * agree on which types the protocol can serve.
 */
export function mediaDownloadMimeToken(
  mimeType: string | null | undefined
): string | null {
  const mime = mimeType?.split(";")[0]?.trim().toLowerCase() ?? "";
  return MEDIA_DOWNLOAD_MIME_TOKENS[mime] ?? null;
}

/** Whether `url` is served by `koushi-media`, in either platform spelling. */
export function isMediaProtocolUrl(url: string): boolean {
  return /^(?:koushi-media:|http:\/\/koushi-media\.localhost\/)/.test(url);
}

/**
 * Build a `koushi-media` URL for a downloaded image (#1619).
 *
 * Core names the cache entry with an opaque `download/<room-hash>/<event-hash>`
 * ref; only this adapter turns it into a URL the webview can load. The cache
 * path itself never leaves Rust.
 */
export function renderableMediaDownloadSourceUrl(
  sourceRef: string,
  mimeType: string | null | undefined,
  protocolBase: string
): string | null {
  const match = DOWNLOAD_SOURCE_REF.exec(sourceRef);
  if (!match) {
    return null;
  }
  if (!canDecodeImageMime(mimeType)) {
    return null;
  }
  const token = mediaDownloadMimeToken(mimeType);
  if (!token) {
    return null;
  }
  const size = match[3] ? `/${match[3]}` : "";
  return `${protocolBase}download/${token}/${match[1]}/${match[2]}${size}`;
}

/**
 * Build a `koushi-media` URL that asks Rust to serve only the static first
 * frame of a cached GIF for reduced-motion or offscreen pausing (#2202).
 */
export function renderableMediaDownloadStillSourceUrl(
  sourceRef: string,
  protocolBase: string
): string | null {
  const match = DOWNLOAD_SOURCE_REF.exec(sourceRef);
  if (!match) {
    return null;
  }
  const size = match[3] ? `/${match[3]}` : "";
  return `${protocolBase}download/gif-still/${match[1]}/${match[2]}${size}`;
}

export interface LinkMediaPort {
  openHttpUrl(url: string): Promise<void>;
  mediaSourceUrl(sourceRef: string, mimeType?: string | null): string;
  mediaStillSourceUrl(sourceRef: string): string | null;
  renderableThumbnailSourceUrl(sourceRef: string): string | null;
  renderableThumbnailStillSourceUrl(sourceRef: string): string | null;
  renderableMediaDownloadSourceUrl(
    sourceRef: string,
    mimeType: string | null | undefined
  ): string | null;
  saveMediaFile(
    sourceRef: string,
    filename: string,
    saveName: MediaSaveNameFacts | null,
    accountTabId?: string
  ): Promise<void>;
  /**
   * #2096: the text of an already downloaded attachment, for an inline preview.
   * It reads Core's media cache and never touches the user's Downloads folder;
   * the backend refuses anything above its own preview limit.
   */
  readDownloadedText(sourceRef: string, accountTabId?: string): Promise<string>;
  /**
   * #2097: a downloaded Markdown attachment rendered by Core to the sanitized
   * formatted body a message carries. React never parses Markdown; the backend
   * enforces the same preview limit as `readDownloadedText`.
   */
  readDownloadedMarkdown(
    sourceRef: string,
    accountTabId?: string
  ): Promise<TimelineFormattedBodyDto>;
  /**
   * #2097: line-level diff between two downloaded Markdown attachment versions,
   * computed by Core from both managed cache refs under the same size cap.
   */
  readDownloadedMarkdownDiff(
    previousSourceRef: string,
    currentSourceRef: string,
    accountTabId?: string
  ): Promise<MarkdownDocumentDiffDto>;
  /**
   * #2096: the bytes of an already downloaded PDF, for the in-app viewer. Same
   * routing as `readDownloadedText`; the backend refuses a file above its cap
   * instead of truncating it, and no path crosses this boundary.
   */
  readDownloadedPdf(sourceRef: string, accountTabId?: string): Promise<Uint8Array>;
  /**
   * #2315: the bytes of a downloaded audio/video file, for a `blob:` player URL.
   * Rejects with `MediaPlayerTooLargeError` above the backend's cap.
   */
  readDownloadedMediaBytes(sourceRef: string, accountTabId?: string): Promise<Uint8Array>;
  /**
   * #2509/#2605: keep a downloaded file in Core's byte-budgeted cache while a
   * consumer that outlives its timeline row reads it (the media viewer's
   * player issues range requests for as long as it is open). Resolves to a
   * lease id, `null` for a cache miss or refused/failed hold (`lease_capacity`
   * or IPC error), or `undefined` only when the runtime has no managed cache.
   */
  holdDownloadedMedia(sourceRef: string, accountTabId?: string): Promise<number | null | undefined>;
  /**
   * #2605: renew a live external reader's lease on the 10-minute heartbeat
   * before its 30-minute inactivity expiry. `false` when the lease is no
   * longer held (expired, released, an earlier session's, or the renewal
   * could not reach Core): the caller holds the file again or reports it
   * unavailable, never keeps reading as if it were protected.
   */
  renewDownloadedMediaLease(leaseId: number, accountTabId?: string): Promise<boolean>;
  /** #2509: release a lease from `holdDownloadedMedia` of the same account tab. */
  releaseDownloadedMedia(leaseId: number, accountTabId?: string): Promise<void>;
}

/** #2605: heartbeat interval matching `MEDIA_CACHE_LEASE_RENEW_INTERVAL` (10 min). */
export const MEDIA_CACHE_LEASE_RENEW_INTERVAL_MS = 10 * 60 * 1000;

/** #2605: typed refusal when all 64 platform leases are live. */
export const MEDIA_LEASE_CAPACITY_ERROR = "lease_capacity";

/** True when `sourceRef` names a thumbnail/preview rather than an original download (#2605). */
export function isPreviewMediaSourceRef(sourceRef: string): boolean {
  if (/^(?:avatar|link-preview|image-pack|gif-remote)\//.test(sourceRef)) {
    return true;
  }
  const match = DOWNLOAD_SOURCE_REF.exec(sourceRef);
  return Boolean(match && match[3]);
}

/** One quotable rendered block extracted by Core from a Markdown document (#2097). */
export interface MarkdownDocumentBlockDto {
  index: number;
  heading_path: string[];
  quote_text: string;
}

/** The formatted body Core renders for a Markdown document (#2097). */
export type TimelineFormattedBodyDto = NonNullable<TimelineItem["formatted"]> & {
  blocks?: MarkdownDocumentBlockDto[];
};

export type MarkdownDiffLineKind = "context" | "added" | "removed";

export interface MarkdownDiffLineDto {
  kind: MarkdownDiffLineKind;
  old_line?: number | null;
  new_line?: number | null;
  text: string;
}

export interface MarkdownDiffHunkDto {
  old_start: number;
  old_count: number;
  new_start: number;
  new_count: number;
  lines: MarkdownDiffLineDto[];
}

/** Grouped line-level diff DTO computed by Core for two `.md` versions (#2097). */
export interface MarkdownDocumentDiffDto {
  added_lines: number;
  removed_lines: number;
  hunks: MarkdownDiffHunkDto[];
}

/** The backend's stable error strings for the inline-player read (#2315). */
export const MEDIA_PLAYER_TOO_LARGE_ERROR = "media-player:too-large";

/** The file is above the inline-player cap: offer save instead of a player. */
export class MediaPlayerTooLargeError extends Error {
  constructor() {
    super("media file is too large for inline playback");
    this.name = "MediaPlayerTooLargeError";
  }
}
