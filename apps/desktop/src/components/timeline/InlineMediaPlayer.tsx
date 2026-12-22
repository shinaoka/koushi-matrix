import { useEffect, useRef, useState, type SyntheticEvent } from "react";

import { MediaPlayerTooLargeError } from "../../backend/linkMediaPort";
import {
  createTrackedObjectURL,
  revokeTrackedObjectURL
} from "../../domain/objectUrlDiagnostics";
import { t } from "../../i18n/messages";

/** `MediaError` codes for a source the media stack cannot decode. */
const MEDIA_ERR_DECODE = 3;
const MEDIA_ERR_SRC_NOT_SUPPORTED = 4;

/** Revoke and clear a tracked object URL at most once. */
function revokeOwnedObjectUrl(ref: { current: string | null }): void {
  const url = ref.current;
  if (url !== null) {
    ref.current = null;
    revokeTrackedObjectURL(url);
  }
}

/**
 * #2315: an inline `<audio>`/`<video>` fed from a `blob:` URL.
 *
 * Linux WebKitGTK's media stack refuses custom URI schemes such as
 * `koushi-media:`, so the bytes come over IPC and are wrapped in a Blob. The
 * object URL is revoked when the source changes or the player unmounts. A file
 * above the backend's cap loads no player and says so; the card's save tile
 * stays available.
 *
 * Audio preloads the whole blob (`preload="auto"`): under `preload="metadata"`
 * WebKitGTK reads only the head of a `blob:` source, so an Ogg file (duration in
 * its last page) reports 0 and the native controls spin until playback nears the
 * end. Video keeps `preload="metadata"`: WebM and MP4 (moov first or last)
 * report their duration from it, and `auto` would buffer up to the 64 MiB cap
 * per mounted video.
 *
 * #2350: WebKitGTK plays only the codecs its GStreamer plugins provide, so an
 * H.264 MP4 can fail on Linux while the same room plays a WebM file. A decode
 * or unsupported-source failure replaces the player with a catalog message
 * instead of leaving the native controls in their silent error state; the
 * card's save/open action stays available. Other failures keep the player
 */
export function InlineMediaPlayer({
  kind,
  sourceRef,
  mimeType,
  filename,
  readBytes,
  className,
  onSettled
}: {
  kind: "audio" | "video";
  sourceRef: string;
  mimeType: string | null;
  filename: string;
  readBytes: (sourceRef: string) => Promise<Uint8Array>;
  /** Replaces the timeline card's video class when another surface hosts it. */
  className?: string;
  /** Reports the outcome of the read, for a host that shows its own content meanwhile. */
  onSettled?: (outcome: "ready" | "tooLarge" | "failed") => void;
}) {
  const [state, setState] = useState<
    | { kind: "loading" }
    | { kind: "ready"; url: string }
    | { kind: "tooLarge" }
    | { kind: "unsupportedFormat" }
    | { kind: "failed" }
  >({ kind: "loading" });
  const objectUrlRef = useRef<string | null>(null);
  const mediaRef = useRef<HTMLMediaElement | null>(null);
  /** The media stack cannot decode this source (#2350); do not guess why. */
  const onMediaError = (event: SyntheticEvent<HTMLMediaElement>) => {
    const code = event.currentTarget.error?.code;
    if (code === MEDIA_ERR_DECODE || code === MEDIA_ERR_SRC_NOT_SUPPORTED) {
      revokeOwnedObjectUrl(objectUrlRef);
      setState({ kind: "unsupportedFormat" });
    }
  };
  // A parent re-render may hand a new function identity; it must not re-read.
  const readBytesRef = useRef(readBytes);
  readBytesRef.current = readBytes;
  useEffect(() => {
    let cancelled = false;
    setState({ kind: "loading" });
    readBytesRef.current(sourceRef).then(
      (bytes) => {
        if (cancelled) {
          return;
        }
        const objectUrl = createTrackedObjectURL(
          new Blob([bytes as BlobPart], { type: mimeType ?? "" })
        );
        objectUrlRef.current = objectUrl;
        setState({ kind: "ready", url: objectUrl });
        onSettled?.("ready");
      },
      (error: unknown) => {
        if (!cancelled) {
          const kind = error instanceof MediaPlayerTooLargeError ? "tooLarge" : "failed";
          setState({ kind });
          onSettled?.(kind);
        }
      }
    );
    return () => {
      cancelled = true;
      revokeOwnedObjectUrl(objectUrlRef);
    };
  }, [sourceRef, mimeType]);

  const readyUrl = state.kind === "ready" ? state.url : null;
  // Stop the actual media element before its blob URL disappears. A detached
  // media element can keep decoding or playing in a WebView until GC.
  useEffect(() => {
    if (readyUrl === null) return;
    const media = mediaRef.current;
    if (!media) return;
    // StrictMode rehearses effects: restore the source the cleanup removed.
    if (media.getAttribute("src") !== readyUrl) media.setAttribute("src", readyUrl);
    return () => {
      media.pause();
      media.removeAttribute("src");
      media.load();
    };
  }, [readyUrl]);

  if (state.kind === "tooLarge") {
    return (
      <p className="message-media-preview-note" title={t("timeline.mediaPlayerTooLarge")}>
        {t("timeline.mediaPlayerTooLarge")}
      </p>
    );
  }
  if (state.kind === "unsupportedFormat") {
    return (
      <p className="message-media-preview-note" title={t("timeline.mediaPlayerUnsupportedFormat")}>
        {t("timeline.mediaPlayerUnsupportedFormat")}
      </p>
    );
  }
  if (state.kind !== "ready") {
    return null;
  }
  return kind === "audio" ? (
    <audio
      ref={(element) => { mediaRef.current = element; }}
      className="message-media-audio-player"
      src={state.url}
      controls
      preload="auto"
      aria-label={t("timeline.mediaAudioPlayer", { filename })}
      onError={onMediaError}
    />
  ) : (
    <video
      ref={(element) => { mediaRef.current = element; }}
      className={className ?? "message-media-video-player"}
      src={state.url}
      controls
      preload="metadata"
      aria-label={t("timeline.mediaVideoPlayer", { filename })}
      onError={onMediaError}
    />
  );
}
