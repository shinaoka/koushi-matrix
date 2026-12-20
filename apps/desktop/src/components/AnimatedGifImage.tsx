import {
  type CSSProperties,
  forwardRef,
  useEffect,
  useRef,
  useState,
  useSyncExternalStore
} from "react";

/**
 * Memory and scroll bounds for inline animated GIF playback (#2202).
 *
 * Inline timeline cards auto-animate only when a GIF fits within these bounds
 * and is currently visible in an active foreground document. Larger GIFs show
 * their static first frame inline and play in the full-screen media viewer.
 */
export const MAX_INLINE_ANIMATED_GIF_BYTES = 10 * 1024 * 1024;
export const MAX_INLINE_ANIMATED_GIF_EDGE = 2048;
export const MAX_INLINE_ANIMATED_GIF_PIXELS = 2048 * 2048;

export type GifPlaybackMode = "animated" | "reduced-motion" | "paused" | "oversize";

export function isGifMimeType(mimeType: string | null | undefined): boolean {
  return mimeType?.split(";")[0]?.trim().toLowerCase() === "image/gif";
}

export function isOversizeInlineGif(
  byteSize: number | null | undefined,
  width: number | null | undefined,
  height: number | null | undefined
): boolean {
  if (typeof byteSize === "number" && byteSize > MAX_INLINE_ANIMATED_GIF_BYTES) {
    return true;
  }
  if (
    (typeof width === "number" && width > MAX_INLINE_ANIMATED_GIF_EDGE) ||
    (typeof height === "number" && height > MAX_INLINE_ANIMATED_GIF_EDGE)
  ) {
    return true;
  }
  if (
    typeof width === "number" &&
    typeof height === "number" &&
    width > 0 &&
    height > 0 &&
    width * height > MAX_INLINE_ANIMATED_GIF_PIXELS
  ) {
    return true;
  }
  return false;
}

const REDUCED_MOTION_QUERY = "(prefers-reduced-motion: reduce)";

function subscribeReducedMotion(onChange: () => void): () => void {
  if (typeof window === "undefined" || typeof window.matchMedia !== "function") {
    return () => {};
  }
  const mql = window.matchMedia(REDUCED_MOTION_QUERY);
  const handler = () => onChange();
  if (typeof mql.addEventListener === "function") {
    mql.addEventListener("change", handler);
    return () => mql.removeEventListener("change", handler);
  }
  // Fallback for older WebKit / test mocks.
  mql.addListener(handler);
  return () => mql.removeListener(handler);
}

function getReducedMotionSnapshot(): boolean {
  if (typeof window === "undefined" || typeof window.matchMedia !== "function") {
    return false;
  }
  return window.matchMedia(REDUCED_MOTION_QUERY).matches;
}

export function useReducedMotion(): boolean {
  return useSyncExternalStore(
    subscribeReducedMotion,
    getReducedMotionSnapshot,
    () => false
  );
}

function subscribeDocumentVisible(onChange: () => void): () => void {
  if (typeof document === "undefined") {
    return () => {};
  }
  document.addEventListener("visibilitychange", onChange);
  return () => document.removeEventListener("visibilitychange", onChange);
}

function getDocumentVisibleSnapshot(): boolean {
  if (typeof document === "undefined") {
    return true;
  }
  return document.visibilityState !== "hidden";
}

function useDocumentVisible(): boolean {
  return useSyncExternalStore(
    subscribeDocumentVisible,
    getDocumentVisibleSnapshot,
    () => true
  );
}

export interface AnimatedGifImageProps {
  src: string;
  /**
   * Rust-served static first-frame URL (`koushi-media://.../download/gif-still/...`
   * or `koushi-thumbnail://.../gif-still/...`). Used when reduced-motion is
   * active, when offscreen/hidden, or when inline size bounds are exceeded.
   */
  stillSrc?: string | null;
  alt: string;
  title?: string;
  className?: string;
  width?: number;
  height?: number;
  byteSize?: number | null;
  /**
   * Skip offscreen IntersectionObserver pausing and inline oversize capping
   * (used by the full-screen MediaViewer). Still honors `prefers-reduced-motion`
   * and hidden-tab pausing.
   */
  alwaysVisible?: boolean;
  /**
   * #2605: When true, the slot is detached from the viewport (or ungranted).
   * Drop both animated and still sources, observers and canvas probes immediately
   * while preserving the layout box.
   */
  detached?: boolean;
  draggable?: boolean;
  style?: CSSProperties;
  onError?: () => void;
  "data-testid"?: string;
}

/**
 * Renders an animated GIF while enforcing:
 * 1. `prefers-reduced-motion: reduce` -> static first frame only
 * 2. Offscreen / detached pause -> detaches animated and still sources (#2605)
 * 3. Oversize inline GIFs (> 10 MiB or > 2048x2048) -> static first frame
 *    inline (full playback in MediaViewer)
 */
export const AnimatedGifImage = forwardRef<HTMLImageElement, AnimatedGifImageProps>(
  function AnimatedGifImage(
    {
      src,
      stillSrc = null,
      alt,
      title,
      className,
      width,
      height,
      byteSize = null,
      alwaysVisible = false,
      detached = false,
      draggable,
      style,
      onError,
      "data-testid": testId
    },
    forwardedRef
  ) {
    const reducedMotion = useReducedMotion();
    const documentVisible = useDocumentVisible();
    const localImgRef = useRef<HTMLImageElement | null>(null);
    const [inViewport, setInViewport] = useState<boolean>(
      () => alwaysVisible || typeof IntersectionObserver === "undefined"
    );
    const [capturedStillDataUrl, setCapturedStillDataUrl] = useState<string | null>(null);
    const [stillFailed, setStillFailed] = useState(false);

    useEffect(() => {
      setStillFailed(false);
      setCapturedStillDataUrl(null);
    }, [src, stillSrc]);

    useEffect(() => {
      if (detached) {
        setInViewport(false);
        return;
      }
      if (alwaysVisible) {
        setInViewport(true);
        return;
      }
      if (typeof IntersectionObserver === "undefined") {
        setInViewport(true);
        return;
      }
      const element = localImgRef.current;
      if (!element) {
        return;
      }
      const observer = new IntersectionObserver(
        (entries) => {
          const entry = entries[entries.length - 1];
          if (entry) {
            setInViewport(entry.isIntersecting);
          }
        },
        { rootMargin: "120px" }
      );
      observer.observe(element);
      return () => observer.disconnect();
    }, [alwaysVisible, detached, src]);

    const oversize = !alwaysVisible && isOversizeInlineGif(byteSize, width, height);
    const playbackMode: GifPlaybackMode = reducedMotion
      ? "reduced-motion"
      : oversize
        ? "oversize"
        : !documentVisible || !inViewport
          ? "paused"
          : "animated";

    const needsStill = playbackMode !== "animated";
    const usableRustStill = !stillFailed && stillSrc ? stillSrc : null;

    // Fallback when no Rust `gif-still` URL is available (e.g. `blob:` or
    // `data:` previews): decode frame 0 into a static PNG data URL via an
    // offscreen canvas so reduced-motion / paused never animates.
    useEffect(() => {
      if (detached || !needsStill || usableRustStill !== null || !src) {
        return;
      }
      if (typeof document === "undefined" || typeof Image === "undefined") {
        return;
      }
      let cancelled = false;
      const probe = new Image();
      probe.onload = () => {
        if (cancelled) {
          return;
        }
        const naturalWidth = probe.naturalWidth || width || 1;
        const naturalHeight = probe.naturalHeight || height || 1;
        try {
          const canvas = document.createElement("canvas");
          canvas.width = naturalWidth;
          canvas.height = naturalHeight;
          const ctx = canvas.getContext("2d");
          if (!ctx) {
            return;
          }
          ctx.drawImage(probe, 0, 0, naturalWidth, naturalHeight);
          const dataUrl = canvas.toDataURL("image/png");
          if (!cancelled && dataUrl.startsWith("data:image/png")) {
            setCapturedStillDataUrl(dataUrl);
          }
        } catch {
          // Canvas tainted or unavailable in headless test env.
        }
      };
      probe.src = src;
      return () => {
        cancelled = true;
        probe.onload = null;
        probe.onerror = null;
        probe.src = "";
      };
    }, [needsStill, usableRustStill, src, width, height]);

    // #2605: When detached from the measured viewport, drop both animated and
    // still sources immediately instead of retaining a still `<img>` source.
    if (detached) {
      return (
        <div
          className={className}
          role="img"
          aria-label={alt}
          style={style}
          data-testid={testId}
          data-gif-playback="detached"
        />
      );
    }

    const activeSrc = needsStill
      ? usableRustStill ?? capturedStillDataUrl ?? src
      : src;

    const assignRef = (node: HTMLImageElement | null) => {
      localImgRef.current = node;
      if (typeof forwardedRef === "function") {
        forwardedRef(node);
      } else if (forwardedRef) {
        forwardedRef.current = node;
      }
    };

    return (
      <img
        ref={assignRef}
        className={className}
        src={activeSrc}
        alt={alt}
        title={title}
        width={width}
        height={height}
        draggable={draggable}
        style={style}
        loading={alwaysVisible ? undefined : "lazy"}
        data-gif-playback={playbackMode}
        data-testid={testId}
        onError={() => {
          if (needsStill && usableRustStill && activeSrc === usableRustStill) {
            setStillFailed(true);
            return;
          }
          onError?.();
        }}
      />
    );
  }
);
