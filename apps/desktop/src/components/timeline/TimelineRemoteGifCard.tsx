import { ExternalLink } from "lucide-react";
import { type CSSProperties, useEffect, useRef } from "react";

import {
  openExternalHttpUrl,
  renderableThumbnailSourceUrl,
  renderableThumbnailStillSourceUrl
} from "../../backend/linkMediaRuntime";
import { useAppStore } from "../../domain/appStore";
import type { TimelineRemoteGif } from "../../domain/coreEvents";
import type { TimelineMediaDownloadState } from "../../domain/types";
import { t } from "../../i18n/messages";
import { ICON_SIZE } from "../../app/uiShared";
import { AnimatedGifImage } from "../AnimatedGifImage";
import { useGifPickerRuntime } from "../GifPickerRuntimeContext";

const REMOTE_GIF_DEFAULT_INLINE_PX = 280;
const REMOTE_GIF_DEFAULT_BLOCK_PX = 200;
const REMOTE_GIF_MAX_INLINE_PX = 360;
const REMOTE_GIF_MAX_BLOCK_PX = 300;

function remoteGifFrameStyle(width: number | null, height: number | null): CSSProperties {
  if (width && height && width > 0 && height > 0) {
    const scale = Math.min(
      1,
      REMOTE_GIF_MAX_INLINE_PX / width,
      REMOTE_GIF_MAX_BLOCK_PX / height
    );
    const displayW = Math.max(96, Math.round(width * scale));
    const displayH = Math.max(72, Math.round(height * scale));
    return {
      "--media-frame-inline-size": `${displayW}px`,
      "--media-frame-aspect-ratio": `${displayW} / ${displayH}`
    } as CSSProperties;
  }
  return {
    "--media-frame-inline-size": `${REMOTE_GIF_DEFAULT_INLINE_PX}px`,
    "--media-frame-aspect-ratio": `${REMOTE_GIF_DEFAULT_INLINE_PX} / ${REMOTE_GIF_DEFAULT_BLOCK_PX}`
  } as CSSProperties;
}

export interface TimelineRemoteGifCardProps {
  gif: TimelineRemoteGif;
  onFetchRemoteGifMedia?: (url: string) => void | Promise<void>;
  /**
   * #2605: When true, the row's display-demand slot owns acquisition and
   * publication. The card never reads `gif_picker.media_cache` and never calls
   * `fetchRemoteGifMedia`; it renders only from `displayState` while
   * `displayActive` is true.
   */
  displayControlled?: boolean;
  /** Whether the owning row is currently in the measured visible viewport. */
  displayActive?: boolean;
  /** Current granted display publication for this slot (in display-demand mode). */
  displayState?: TimelineMediaDownloadState;
}

/**
 * Renders a Rust-allowlisted provider GIF URL inside a timeline row (#2202, #2605).
 *
 * Rust only populates `item.remote_gifs` when the opt-in GIF picker is enabled
 * AND the URL host matches the configured provider's allowed media domains.
 * In display-demand mode (`displayControlled`), React never touches the picker
 * cache and detaches both animated and still sources on the first committed
 * visible exit while preserving the frame shell.
 */
export function TimelineRemoteGifCard({
  gif,
  onFetchRemoteGifMedia,
  displayControlled = false,
  displayActive = true,
  displayState
}: TimelineRemoteGifCardProps) {
  const gifPickerRuntime = useGifPickerRuntime();
  const fetchRemoteGif = onFetchRemoteGifMedia ?? gifPickerRuntime.fetchRemoteGifMedia;
  const pickerMediaState = useAppStore((store) =>
    displayControlled
      ? undefined
      : store.snapshot?.state.domain.gif_picker?.media_cache?.[gif.url]
  );
  const requestedUrlRef = useRef<string | null>(null);

  useEffect(() => {
    if (displayControlled || !displayActive) {
      return;
    }
    if (pickerMediaState !== undefined) {
      return;
    }
    if (requestedUrlRef.current === gif.url) {
      return;
    }
    requestedUrlRef.current = gif.url;
    void fetchRemoteGif(gif.url);
  }, [displayActive, displayControlled, gif.url, pickerMediaState, fetchRemoteGif]);

  const readySource = displayControlled
    ? displayActive && displayState?.kind === "ready"
      ? {
          source_ref: displayState.source_ref,
          width: displayState.width ?? null,
          height: displayState.height ?? null,
          byte_count: null as number | null
        }
      : null
    : displayActive && pickerMediaState?.kind === "ready"
      ? {
          source_ref: pickerMediaState.source_ref,
          width: pickerMediaState.width,
          height: pickerMediaState.height,
          byte_count: pickerMediaState.byte_count
        }
      : null;

  const isFailed = displayControlled
    ? displayActive && displayState?.kind === "failed"
    : displayActive && pickerMediaState?.kind === "failed";

  if (readySource) {
    const animatedUrl = renderableThumbnailSourceUrl(readySource.source_ref);
    const stillUrl = renderableThumbnailStillSourceUrl(readySource.source_ref);
    if (animatedUrl) {
      return (
        <div
          className="timeline-remote-gif"
          data-remote-gif-provider={gif.provider}
          data-testid="timeline-remote-gif"
        >
          <div
            className="timeline-remote-gif-frame"
            style={remoteGifFrameStyle(readySource.width, readySource.height)}
          >
            <AnimatedGifImage
              className="timeline-remote-gif-image"
              src={animatedUrl}
              stillSrc={stillUrl}
              alt={t("timeline.gifRemoteLabel")}
              width={readySource.width ?? undefined}
              height={readySource.height ?? undefined}
              byteSize={readySource.byte_count ?? undefined}
              detached={!displayActive}
            />
            <span className="timeline-remote-gif-badge" aria-hidden="true">
              {t("timeline.gifPausedBadge")}
            </span>
            <button
              type="button"
              className="timeline-remote-gif-link-button"
              aria-label={t("timeline.gifRemoteOpenLink")}
              onClick={() => void openExternalHttpUrl(gif.url)}
            >
              <ExternalLink size={ICON_SIZE.compact} aria-hidden="true" />
            </button>
          </div>
        </div>
      );
    }
  }

  if (isFailed) {
    return (
      <div
        className="timeline-remote-gif timeline-remote-gif-fallback"
        data-remote-gif-provider={gif.provider}
        data-testid="timeline-remote-gif-fallback"
      >
        <button
          type="button"
          className="timeline-remote-gif-fallback-link"
          onClick={() => void openExternalHttpUrl(gif.url)}
        >
          <ExternalLink size={ICON_SIZE.compact} aria-hidden="true" />
          <span>{t("timeline.gifRemoteOpenLink")}</span>
        </button>
      </div>
    );
  }

  return (
    <div
      className="timeline-remote-gif timeline-remote-gif-loading"
      data-remote-gif-provider={gif.provider}
      data-detached={displayActive ? undefined : "true"}
      role="status"
    >
      <div
        className="timeline-remote-gif-frame"
        style={remoteGifFrameStyle(null, null)}
      >
        <span className="timeline-remote-gif-status">
          {t("timeline.gifRemoteLoading")}
        </span>
      </div>
    </div>
  );
}
