import { ExternalLink } from "lucide-react";
import { type CSSProperties, useEffect, useRef } from "react";

import {
  openExternalHttpUrl,
  renderableThumbnailSourceUrl,
  renderableThumbnailStillSourceUrl
} from "../../backend/linkMediaRuntime";
import { useAppStore } from "../../domain/appStore";
import type { TimelineRemoteGif } from "../../domain/coreEvents";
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
}

/**
 * Renders a Rust-allowlisted provider GIF URL inside a timeline row (#2202).
 *
 * Rust only populates `item.remote_gifs` when the opt-in GIF picker is enabled
 * AND the URL host matches the configured provider's allowed media domains.
 * React never calls `fetch()`; it asks Rust to fetch into its bounded
 * `gif-remote` cache and serves bytes over `koushi-thumbnail://`.
 */
export function TimelineRemoteGifCard({
  gif,
  onFetchRemoteGifMedia
}: TimelineRemoteGifCardProps) {
  const gifPickerRuntime = useGifPickerRuntime();
  const fetchRemoteGif = onFetchRemoteGifMedia ?? gifPickerRuntime.fetchRemoteGifMedia;
  const mediaState = useAppStore(
    (store) => store.snapshot?.state.domain.gif_picker?.media_cache?.[gif.url]
  );
  const requestedUrlRef = useRef<string | null>(null);

  useEffect(() => {
    if (mediaState !== undefined) {
      return;
    }
    if (requestedUrlRef.current === gif.url) {
      return;
    }
    requestedUrlRef.current = gif.url;
    void fetchRemoteGif(gif.url);
  }, [gif.url, mediaState, fetchRemoteGif]);

  if (mediaState?.kind === "ready") {
    const animatedUrl = renderableThumbnailSourceUrl(mediaState.source_ref);
    const stillUrl = renderableThumbnailStillSourceUrl(mediaState.source_ref);
    if (animatedUrl) {
      return (
        <div
          className="timeline-remote-gif"
          data-remote-gif-provider={gif.provider}
          data-testid="timeline-remote-gif"
        >
          <div
            className="timeline-remote-gif-frame"
            style={remoteGifFrameStyle(mediaState.width, mediaState.height)}
          >
            <AnimatedGifImage
              className="timeline-remote-gif-image"
              src={animatedUrl}
              stillSrc={stillUrl}
              alt={t("timeline.gifRemoteLabel")}
              width={mediaState.width ?? undefined}
              height={mediaState.height ?? undefined}
              byteSize={mediaState.byte_count}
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

  if (mediaState?.kind === "failed") {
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
