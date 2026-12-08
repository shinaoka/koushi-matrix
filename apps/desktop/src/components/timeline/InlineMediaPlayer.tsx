import { useEffect, useRef, useState } from "react";

import { MediaPlayerTooLargeError } from "../../backend/linkMediaPort";
import { t } from "../../i18n/messages";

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
 */
export function InlineMediaPlayer({
  kind,
  sourceRef,
  mimeType,
  filename,
  readBytes
}: {
  kind: "audio" | "video";
  sourceRef: string;
  mimeType: string | null;
  filename: string;
  readBytes: (sourceRef: string) => Promise<Uint8Array>;
}) {
  const [state, setState] = useState<
    { kind: "loading" } | { kind: "ready"; url: string } | { kind: "tooLarge" } | { kind: "failed" }
  >({ kind: "loading" });
  // A parent re-render may hand a new function identity; it must not re-read.
  const readBytesRef = useRef(readBytes);
  readBytesRef.current = readBytes;
  useEffect(() => {
    let cancelled = false;
    let objectUrl: string | null = null;
    setState({ kind: "loading" });
    readBytesRef.current(sourceRef).then(
      (bytes) => {
        if (cancelled) {
          return;
        }
        objectUrl = URL.createObjectURL(new Blob([bytes as BlobPart], { type: mimeType ?? "" }));
        setState({ kind: "ready", url: objectUrl });
      },
      (error: unknown) => {
        if (!cancelled) {
          setState({ kind: error instanceof MediaPlayerTooLargeError ? "tooLarge" : "failed" });
        }
      }
    );
    return () => {
      cancelled = true;
      if (objectUrl !== null) {
        URL.revokeObjectURL(objectUrl);
      }
    };
  }, [sourceRef, mimeType]);

  if (state.kind === "tooLarge") {
    return (
      <p className="message-media-preview-note" title={t("timeline.mediaPlayerTooLarge")}>
        {t("timeline.mediaPlayerTooLarge")}
      </p>
    );
  }
  if (state.kind !== "ready") {
    return null;
  }
  return kind === "audio" ? (
    <audio
      className="message-media-audio-player"
      src={state.url}
      controls
      preload="auto"
      aria-label={t("timeline.mediaAudioPlayer", { filename })}
    />
  ) : (
    <video
      className="message-media-video-player"
      src={state.url}
      controls
      preload="metadata"
      aria-label={t("timeline.mediaVideoPlayer", { filename })}
    />
  );
}
