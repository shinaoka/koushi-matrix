import { convertFileSrc, invoke } from "@tauri-apps/api/core";
import { save as saveDialog } from "@tauri-apps/plugin-dialog";
import { openUrl } from "@tauri-apps/plugin-opener";

import { t, tInvariant } from "../../i18n/messages";
import type {
  LinkMediaPort,
  MarkdownDocumentDiffDto,
  TimelineFormattedBodyDto
} from "../linkMediaPort";
import {
  isPreviewMediaSourceRef,
  MEDIA_CACHE_LEASE_RENEW_INTERVAL_MS,
  MEDIA_PLAYER_TOO_LARGE_ERROR,
  MediaPlayerTooLargeError,
  renderableMediaDownloadSourceUrl,
  renderableMediaDownloadStillSourceUrl
} from "../linkMediaPort";
import { isRendererSelectedAccountTabId } from "../client";

function safeDownloadFilename(filename: string): string {
  const trimmed = filename.trim();
  return (trimmed || "download").replace(/[\\/:*?"<>|]+/g, "_");
}

function platformProtocolBase(protocol: string): string {
  const platform =
    typeof navigator === "undefined"
      ? ""
      : ((navigator as Navigator & { userAgentData?: { platform?: string } })
          .userAgentData?.platform ?? navigator.platform);
  return /win/i.test(platform)
    ? `http://${protocol}.localhost/`
    : `${protocol}://localhost/`;
}

function renderableThumbnailProtocolBase(): string {
  return platformProtocolBase("koushi-thumbnail");
}

function mediaDownloadProtocolBase(): string {
  return platformProtocolBase("koushi-media");
}

export const tauriLinkMediaPort: LinkMediaPort = {
  async openHttpUrl(url) {
    try {
      await openUrl(url);
    } catch {
      window.open(url, "_blank", "noopener,noreferrer");
    }
  },
  mediaSourceUrl(sourceRef, mimeType) {
    if (sourceRef.startsWith("download/")) {
      return (
        renderableMediaDownloadSourceUrl(
          sourceRef,
          mimeType,
          mediaDownloadProtocolBase()
        ) ?? ""
      );
    }
    if (
      sourceRef.startsWith("http://") ||
      sourceRef.startsWith("https://") ||
      sourceRef.startsWith("asset://") ||
      sourceRef.startsWith("data:") ||
      sourceRef.startsWith("blob:")
    ) {
      return sourceRef;
    }
    try {
      const localPath = sourceRef.startsWith("file://")
        ? decodeURIComponent(new URL(sourceRef).pathname)
        : sourceRef;
      return convertFileSrc(localPath);
    } catch {
      return sourceRef;
    }
  },
  mediaStillSourceUrl(sourceRef) {
    if (sourceRef.startsWith("download/")) {
      return renderableMediaDownloadStillSourceUrl(sourceRef, mediaDownloadProtocolBase());
    }
    return null;
  },
  renderableMediaDownloadSourceUrl(sourceRef, mimeType) {
    return renderableMediaDownloadSourceUrl(
      sourceRef,
      mimeType,
      mediaDownloadProtocolBase()
    );
  },
  renderableThumbnailSourceUrl(sourceRef) {
    if (sourceRef.startsWith("data:") || sourceRef.startsWith("blob:")) {
      return sourceRef;
    }
    if (!/^(?:avatar|link-preview|image-pack|gif-remote)\/[0-9a-f]{16}$/.test(sourceRef)) {
      return null;
    }
    return `${renderableThumbnailProtocolBase()}${sourceRef}`;
  },
  renderableThumbnailStillSourceUrl(sourceRef) {
    if (!/^(?:avatar|link-preview|image-pack|gif-remote)\/[0-9a-f]{16}$/.test(sourceRef)) {
      return null;
    }
    return `${renderableThumbnailProtocolBase()}gif-still/${sourceRef}`;
  },
  async saveMediaFile(sourceRef, filename, saveName, accountTabId) {
    if (accountTabId !== undefined && !isRendererSelectedAccountTabId(accountTabId)) {
      throw new Error("account tab is no longer selected");
    }
    // #2605 AC7: never save a thumbnail/preview ref as the original.
    if (isPreviewMediaSourceRef(sourceRef)) {
      throw new Error("cannot save a preview as the original media file");
    }
    const accountArgs = accountTabId === undefined ? {} : { accountTabId };
    // #2509/#2605: hold the cached file BEFORE opening the save dialog and
    // renew on the 10-minute heartbeat until the copy settles. Never proceed
    // with an unprotected managed file.
    const isManagedDownload = sourceRef.startsWith("download/");
    let leaseId: number | null = null;
    try {
      leaseId = await invoke<number | null>("hold_downloaded_media", {
        sourceRef,
        ...accountArgs
      });
    } catch (error) {
      if (isManagedDownload) {
        throw error instanceof Error ? error : new Error(String(error));
      }
      leaseId = null;
    }
    if (isManagedDownload && typeof leaseId !== "number") {
      throw new Error("managed media hold could not be acquired");
    }
    // #2605: a refused or failed renewal means the dialog is no longer
    // protected; hold the file again, and refuse the copy if that fails.
    let holdLost = false;
    // #2605 review B2: at most one renewal/recovery runs at a time, and the
    // copy waits for it, so a dialog accepted mid-recovery never copies
    // without a confirmed lease.
    let recovery: Promise<void> | null = null;
    const renewOrRecover = async (current: number): Promise<void> => {
      const renewed = await invoke<boolean>("renew_downloaded_media_lease", {
        leaseId: current,
        ...accountArgs
      }).catch(() => false);
      if (renewed || leaseId !== current) return;
      // #2605 review B3: an IPC error does not prove Core dropped the old
      // lease. Release it first (an expired id is a no-op) so it cannot keep
      // one of the 64 lease slots until its inactivity expiry.
      await invoke("release_downloaded_media", { leaseId: current, ...accountArgs }).catch(
        () => undefined
      );
      const replacement = await invoke<number | null>("hold_downloaded_media", {
        sourceRef,
        ...accountArgs
      }).catch(() => null);
      if (leaseId !== current) {
        // The save settled while re-holding; drop the late hold.
        if (typeof replacement === "number") {
          await invoke("release_downloaded_media", {
            leaseId: replacement,
            ...accountArgs
          }).catch(() => undefined);
        }
        return;
      }
      if (typeof replacement === "number") {
        leaseId = replacement;
      } else {
        holdLost = true;
      }
    };
    const renewTimer =
      typeof leaseId === "number"
        ? globalThis.setInterval(() => {
            const current = leaseId;
            if (typeof current !== "number" || recovery !== null) return;
            const running: Promise<void> = renewOrRecover(current).finally(() => {
              if (recovery === running) recovery = null;
            });
            recovery = running;
          }, MEDIA_CACHE_LEASE_RENEW_INTERVAL_MS)
        : null;
    try {
      const safeFilename = safeDownloadFilename(filename);
      // #1135: Core owns the naming policy, including the generic-upload allowlist,
      // so it receives the attachment's own filename. The catalog owns the generated
      // prefix, so the renderer resolves it here.
      const timestampMs = saveName?.timestampMs ?? null;
      const defaultPath = await invoke<string>("default_media_save_path", {
        filename,
        mediaKind: saveName?.kind ?? "file",
        timestampMs,
        utcOffsetMinutes:
          timestampMs === null ? 0 : -new Date(timestampMs).getTimezoneOffset(),
        localNamePrefix: tInvariant("timeline.downloadDefaultImageName")
      }).catch(() => safeFilename);
      const selected = await saveDialog({
        title: t("timeline.downloadMedia", { filename: safeFilename }),
        defaultPath
      });
      if (!selected) {
        return;
      }
      if (accountTabId !== undefined && !isRendererSelectedAccountTabId(accountTabId)) {
        throw new Error("account tab is no longer selected");
      }
      // A renewal or re-hold still in flight decides whether the copy is
      // protected: wait for it before checking.
      while (recovery !== null) {
        await recovery;
      }
      if (holdLost || (isManagedDownload && typeof leaseId !== "number")) {
        throw new Error("managed media hold was lost before the copy");
      }
      // #2605 review: the native copy resolves the explicitly supplied tab and
      // does not repeat the selection check, so a tab switch while recovery
      // was awaited must stop the copy here, immediately before dispatch.
      if (accountTabId !== undefined && !isRendererSelectedAccountTabId(accountTabId)) {
        throw new Error("account tab is no longer selected");
      }
      await invoke("save_downloaded_media", {
        sourceRef,
        destinationPath: selected,
        ...accountArgs
      });
    } finally {
      if (renewTimer !== null) {
        globalThis.clearInterval(renewTimer);
      }
      const held = leaseId;
      leaseId = null;
      if (typeof held === "number") {
        await invoke("release_downloaded_media", { leaseId: held, ...accountArgs }).catch(
          () => undefined
        );
      }
    }
  },
  async holdDownloadedMedia(sourceRef, accountTabId) {
    // #2605 F2: a refused hold (`lease_capacity`) or IPC failure cannot prove
    // the file is protected. Report it as unavailable (`null`), never as "no
    // managed cache" (`undefined`), so readers fail closed instead of keeping
    // an unheld file open.
    return invoke<number | null>("hold_downloaded_media", {
      sourceRef,
      ...(accountTabId === undefined ? {} : { accountTabId })
    }).catch(() => null);
  },
  async renewDownloadedMediaLease(leaseId, accountTabId) {
    // An IPC failure cannot prove the lease is still held: report it lost so
    // the reader holds the file again (#2605).
    return invoke<boolean>("renew_downloaded_media_lease", {
      leaseId,
      ...(accountTabId === undefined ? {} : { accountTabId })
    }).catch(() => false);
  },
  async releaseDownloadedMedia(leaseId, accountTabId) {
    await invoke("release_downloaded_media", {
      leaseId,
      ...(accountTabId === undefined ? {} : { accountTabId })
    }).catch(() => undefined);
  },
  async readDownloadedText(sourceRef, accountTabId) {
    return invoke<string>("read_downloaded_media_text", {
      sourceRef,
      ...(accountTabId === undefined ? {} : { accountTabId })
    });
  },
  async readDownloadedMarkdown(sourceRef, accountTabId) {
    return invoke<TimelineFormattedBodyDto>("read_downloaded_media_markdown", {
      sourceRef,
      ...(accountTabId === undefined ? {} : { accountTabId })
    });
  },
  async readDownloadedMarkdownDiff(previousSourceRef, currentSourceRef, accountTabId) {
    return invoke<MarkdownDocumentDiffDto>("read_downloaded_media_markdown_diff", {
      previousSourceRef,
      currentSourceRef,
      ...(accountTabId === undefined ? {} : { accountTabId })
    });
  },
  async readDownloadedPdf(sourceRef, accountTabId) {
    // A raw IPC response arrives as an ArrayBuffer, not a JSON number array.
    const bytes = await invoke<ArrayBuffer | number[]>("read_downloaded_media_pdf", {
      sourceRef,
      ...(accountTabId === undefined ? {} : { accountTabId })
    });
    return new Uint8Array(bytes);
  },
  async readDownloadedMediaBytes(sourceRef, accountTabId) {
    try {
      const bytes = await invoke<ArrayBuffer | number[]>("read_downloaded_media_bytes", {
        sourceRef,
        ...(accountTabId === undefined ? {} : { accountTabId })
      });
      return new Uint8Array(bytes);
    } catch (error) {
      if (error === MEDIA_PLAYER_TOO_LARGE_ERROR) {
        throw new MediaPlayerTooLargeError();
      }
      throw error;
    }
  }
};
