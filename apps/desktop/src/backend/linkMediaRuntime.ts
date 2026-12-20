import { toExternalHttpUrl } from "../domain/externalLinks";
import { browserLinkMediaPort } from "./browser/linkMediaPort";
import { canDecodeImageMime } from "./imageDecodeSupport";
import type {
  LinkMediaPort,
  MarkdownDocumentDiffDto,
  MediaSaveNameFacts,
  TimelineFormattedBodyDto
} from "./linkMediaPort";
import { isTauriRuntime } from "./runtimeEnvironment";
import { tauriLinkMediaPort } from "./tauri/linkMediaPort";

function activePort(): LinkMediaPort {
  return isTauriRuntime() ? tauriLinkMediaPort : browserLinkMediaPort;
}

export async function openExternalHttpUrl(rawUrl: string): Promise<void> {
  const url = toExternalHttpUrl(rawUrl);
  if (!url) {
    return;
  }
  await activePort().openHttpUrl(url);
}

export function mediaSourceUrl(sourceRef: string, mimeType?: string | null): string {
  if (!canDecodeImageMime(mimeType)) {
    return "";
  }
  return activePort().mediaSourceUrl(sourceRef, mimeType);
}

export function mediaStillSourceUrl(sourceRef: string): string | null {
  return activePort().mediaStillSourceUrl(sourceRef);
}

export function renderableThumbnailSourceUrl(sourceRef: string): string | null {
  return activePort().renderableThumbnailSourceUrl(sourceRef);
}

export function renderableThumbnailStillSourceUrl(sourceRef: string): string | null {
  return activePort().renderableThumbnailStillSourceUrl(sourceRef);
}

export async function saveReadyMediaFile(
  sourceRef: string,
  filename: string,
  accountTabId?: string,
  saveName: MediaSaveNameFacts | null = null
): Promise<void> {
  const port = activePort();
  await port.saveMediaFile(sourceRef, filename, saveName, accountTabId);
}

/**
 * #2096: the bounded text of a downloaded attachment, for an inline preview.
 *
 * The backend refuses a file above its own preview limit, so the renderer never
 * holds a whole large document; a rejection is the "cannot preview" answer.
 */
export async function readDownloadedText(
  sourceRef: string,
  accountTabId?: string
): Promise<string> {
  return activePort().readDownloadedText(sourceRef, accountTabId);
}

/**
 * #2097: a downloaded Markdown attachment, rendered and sanitized by Core. The
 * backend refuses a file above the preview limit; a rejection keeps the plain
 * card.
 */
export async function readDownloadedMarkdown(
  sourceRef: string,
  accountTabId?: string
): Promise<TimelineFormattedBodyDto> {
  return activePort().readDownloadedMarkdown(sourceRef, accountTabId);
}

/**
 * #2097: line-level diff between two downloaded Markdown versions computed by
 * Core. Both files are subject to the backend preview size cap.
 */
export async function readDownloadedMarkdownDiff(
  previousSourceRef: string,
  currentSourceRef: string,
  accountTabId?: string
): Promise<MarkdownDocumentDiffDto> {
  return activePort().readDownloadedMarkdownDiff(
    previousSourceRef,
    currentSourceRef,
    accountTabId
  );
}

/**
 * #2096: the bytes of a downloaded PDF. The backend refuses a file above its
 * cap, so a rejection means "do not preview"; the bytes are handed to pdf.js as
 * data and never fetched by URL.
 */
export async function readDownloadedPdf(
  sourceRef: string,
  accountTabId?: string
): Promise<Uint8Array> {
  return activePort().readDownloadedPdf(sourceRef, accountTabId);
}

/** #2315: the bytes of a downloaded audio/video file for the inline player. */
export async function readDownloadedMediaBytes(
  sourceRef: string,
  accountTabId?: string
): Promise<Uint8Array> {
  return activePort().readDownloadedMediaBytes(sourceRef, accountTabId);
}

/**
 * #2605 review B4: whether this shell protects managed files with Core leases.
 * The browser QA shell has no managed cache, so its sources need no hold.
 */
export function managesMediaLeases(): boolean {
  return isTauriRuntime();
}

/**
 * #2509/#2605: hold a downloaded file in Core's cache; see `LinkMediaPort`.
 * Fails closed: a port rejection (`lease_capacity` or IPC error) is `null`,
 * never `undefined`, so readers do not treat an unheld file as protected.
 */
export async function holdDownloadedMedia(
  sourceRef: string,
  accountTabId?: string
): Promise<number | null | undefined> {
  try {
    return await activePort().holdDownloadedMedia(sourceRef, accountTabId);
  } catch {
    return null;
  }
}

/**
 * #2605: renew a live lease on the 10-minute heartbeat. Fails closed: a port
 * error is `false`, so the reader holds the file again instead of assuming it
 * is still protected.
 */
export async function renewDownloadedMediaLease(
  leaseId: number,
  accountTabId?: string
): Promise<boolean> {
  try {
    return await activePort().renewDownloadedMediaLease(leaseId, accountTabId);
  } catch {
    return false;
  }
}

/** #2509: release a hold from `holdDownloadedMedia` of the same account tab. */
export async function releaseDownloadedMedia(
  leaseId: number,
  accountTabId?: string
): Promise<void> {
  await activePort().releaseDownloadedMedia(leaseId, accountTabId);
}
