import { useSyncExternalStore } from "react";

export type AvifDecodeSupport = "pending" | "supported" | "unsupported";

/**
 * Minimal 1x1 white AVIF (347 bytes, ISO BMFF `ftypavif`, AV1 Main 8-bit 1x1
 * keyframe) used to probe once per app start whether the host webview has an
 * AVIF decoder (#2357).
 */
const AVIF_PROBE_BASE64 =
  "AAAAIGZ0eXBhdmlmAAAAAGF2aWZtaWYxbWlhZk1BMUIAAAEcbWV0YQAAAAAAAABIaGRscgAAAAAAAAAAcGljdAAAAAAAAAAAAAAAAGNhdmlmIC0gaHR0cHM6Ly9naXRodWIuY29tL2xpbmstdS9jYXZpZgAAAAAeaWxvYwAAAAAEQAABAAEAAAAAAUQAAQAAABcAAAAqaWluZgEAAAAAAAABAAAAGmluZmUCAAAAAAEAAGF2MDFJbWFnZQAAAAAOcGl0bQAAAAAAAQAAAHJpcHJwAAAAUmlwY28AAAAQcGFzcAAAAAEAAAABAAAAFGlzcGUAAAAAAAAAAQAAAAEAAAAQcGl4aQAAAAADCAgIAAAAFmF2MUOBAAwACggYAAYICGgIIAAAABhpcG1hAAAAAAAAAAEAAQUBAoMDhAAAAB9tZGF0CggYAAYICGgIIBoFHiAAAEQiBACwDoA=";

const AVIF_PROBE_DATA_URI = `data:image/avif;base64,${AVIF_PROBE_BASE64}`;

let avifSupport: AvifDecodeSupport = "pending";
let probePromise: Promise<boolean> | null = null;
const listeners = new Set<() => void>();

function notifyListeners(): void {
  for (const listener of listeners) {
    listener();
  }
}

function setAvifSupport(next: AvifDecodeSupport): void {
  if (avifSupport === next) {
    return;
  }
  avifSupport = next;
  notifyListeners();
}

function decodeBase64Bytes(base64: string): Uint8Array {
  const binary = atob(base64);
  const bytes = new Uint8Array(binary.length);
  for (let index = 0; index < binary.length; index += 1) {
    bytes[index] = binary.charCodeAt(index);
  }
  return bytes;
}

async function runAvifProbe(): Promise<boolean> {
  if (
    typeof globalThis.createImageBitmap === "function" &&
    typeof Blob === "function" &&
    typeof atob === "function"
  ) {
    try {
      const blob = new Blob([decodeBase64Bytes(AVIF_PROBE_BASE64) as BlobPart], {
        type: "image/avif"
      });
      const bitmap = await globalThis.createImageBitmap(blob);
      const decoded = bitmap.width > 0 && bitmap.height > 0;
      bitmap.close?.();
      return decoded;
    } catch {
      return false;
    }
  }

  if (typeof Image === "function" && typeof Image.prototype?.decode === "function") {
    try {
      const image = new Image();
      image.src = AVIF_PROBE_DATA_URI;
      await image.decode();
      return image.naturalWidth > 0 && image.naturalHeight > 0;
    } catch {
      return false;
    }
  }

  // Neither createImageBitmap nor Image.prototype.decode is usable in this
  // runtime (for example jsdom); treat AVIF as unsupported rather than hanging.
  return false;
}

/**
 * Probe once per app start whether the webview can decode `image/avif` (#2357).
 * Concurrent or repeated callers share the same in-flight/settled promise.
 */
export function probeAvifDecodeSupport(): Promise<boolean> {
  if (probePromise !== null) {
    return probePromise;
  }
  const current = runAvifProbe().then(
    (supported) => {
      if (probePromise === current) {
        setAvifSupport(supported ? "supported" : "unsupported");
      }
      return supported;
    },
    () => {
      if (probePromise === current) {
        setAvifSupport("unsupported");
      }
      return false;
    }
  );
  probePromise = current;
  return current;
}

export function getAvifDecodeSupport(): AvifDecodeSupport {
  return avifSupport;
}

/**
 * Single-module fact for whether the host webview can render an image MIME
 * type inline (#2357). Non-AVIF types remain governed by `MEDIA_DOWNLOAD_MIME_TOKENS`;
 * `image/avif` is renderable only once the startup probe confirms decode support.
 */
export function canDecodeImageMime(mimeType: string | null | undefined): boolean {
  const mime = mimeType?.split(";")[0]?.trim().toLowerCase() ?? "";
  if (mime !== "image/avif") {
    return true;
  }
  return avifSupport === "supported";
}

export function subscribeImageDecodeSupport(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

/** Re-render a media view when the one-shot startup AVIF probe settles. */
export function useImageDecodeSupport(): AvifDecodeSupport {
  return useSyncExternalStore(
    subscribeImageDecodeSupport,
    getAvifDecodeSupport,
    getAvifDecodeSupport
  );
}

/** Reset cached probe state between tests. */
export function resetImageDecodeSupportForTests(): void {
  probePromise = null;
  setAvifSupport("pending");
}
