// @vitest-environment jsdom

import { afterEach, describe, expect, it, vi } from "vitest";

import {
  canDecodeImageMime,
  getAvifDecodeSupport,
  probeAvifDecodeSupport,
  resetImageDecodeSupportForTests
} from "./imageDecodeSupport";
import {
  mediaDownloadMimeToken,
  renderableMediaDownloadSourceUrl
} from "./linkMediaPort";

const DOWNLOAD_REF = "download/1234567890123456/6543210987654321";
const PROTOCOL_BASE = "koushi-media://localhost/";

afterEach(() => {
  resetImageDecodeSupportForTests();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

describe("imageDecodeSupport (#2357)", () => {
  it("treats AVIF as unsupported when no browser image decode API is available", async () => {
    vi.stubGlobal("createImageBitmap", undefined);
    expect(getAvifDecodeSupport()).toBe("pending");
    expect(canDecodeImageMime("image/avif")).toBe(false);
    expect(canDecodeImageMime("image/png")).toBe(true);

    const supported = await probeAvifDecodeSupport();

    expect(supported).toBe(false);
    expect(getAvifDecodeSupport()).toBe("unsupported");
    expect(canDecodeImageMime("image/avif")).toBe(false);
    // Protocol token remains intact so macOS / AVIF-capable runtimes and Save stay unaffected.
    expect(mediaDownloadMimeToken("image/avif")).toBe("avif");
    expect(renderableMediaDownloadSourceUrl(DOWNLOAD_REF, "image/avif", PROTOCOL_BASE)).toBeNull();
  });

  it("caches the startup probe and exposes AVIF URLs when createImageBitmap decodes it", async () => {
    const close = vi.fn();
    const createImageBitmap = vi.fn(async (source: Blob) => {
      expect(source.type).toBe("image/avif");
      expect(source.size).toBeGreaterThan(0);
      return { width: 1, height: 1, close } as unknown as ImageBitmap;
    });
    vi.stubGlobal("createImageBitmap", createImageBitmap);

    const [first, second] = await Promise.all([
      probeAvifDecodeSupport(),
      probeAvifDecodeSupport()
    ]);

    expect(first).toBe(true);
    expect(second).toBe(true);
    expect(createImageBitmap).toHaveBeenCalledTimes(1);
    expect(close).toHaveBeenCalledTimes(1);
    expect(getAvifDecodeSupport()).toBe("supported");
    expect(canDecodeImageMime("image/avif")).toBe(true);
    expect(canDecodeImageMime("IMAGE/AVIF; charset=binary")).toBe(true);
    expect(
      renderableMediaDownloadSourceUrl(DOWNLOAD_REF, "image/avif", PROTOCOL_BASE)
    ).toBe("koushi-media://localhost/download/avif/1234567890123456/6543210987654321");
  });

  it("marks AVIF unsupported when createImageBitmap rejects or decodes to zero dimensions", async () => {
    const createImageBitmap = vi.fn(async () => {
      throw new DOMException("unsupported", "InvalidStateError");
    });
    vi.stubGlobal("createImageBitmap", createImageBitmap);

    expect(await probeAvifDecodeSupport()).toBe(false);
    expect(getAvifDecodeSupport()).toBe("unsupported");
    expect(canDecodeImageMime("image/avif")).toBe(false);
    expect(canDecodeImageMime("image/webp")).toBe(true);
    expect(renderableMediaDownloadSourceUrl(DOWNLOAD_REF, "image/avif", PROTOCOL_BASE)).toBeNull();
    expect(mediaDownloadMimeToken("image/avif")).toBe("avif");

    resetImageDecodeSupportForTests();
    const close = vi.fn();
    vi.stubGlobal(
      "createImageBitmap",
      vi.fn(async () => ({ width: 0, height: 0, close }) as unknown as ImageBitmap)
    );
    expect(await probeAvifDecodeSupport()).toBe(false);
    expect(close).toHaveBeenCalledTimes(1);
    expect(getAvifDecodeSupport()).toBe("unsupported");
  });

  it("falls back to Image.prototype.decode when createImageBitmap is unavailable", async () => {
    vi.stubGlobal("createImageBitmap", undefined);
    const originalImage = globalThis.Image;

    class DecodingImage {
      src = "";
      naturalWidth = 1;
      naturalHeight = 1;
      async decode(): Promise<void> {
        expect(this.src.startsWith("data:image/avif;base64,")).toBe(true);
      }
    }
    vi.stubGlobal("Image", DecodingImage);

    expect(await probeAvifDecodeSupport()).toBe(true);
    expect(getAvifDecodeSupport()).toBe("supported");

    resetImageDecodeSupportForTests();

    class FailingImage {
      src = "";
      naturalWidth = 0;
      naturalHeight = 0;
      async decode(): Promise<void> {
        throw new DOMException("cannot decode", "EncodingError");
      }
    }
    vi.stubGlobal("Image", FailingImage);

    expect(await probeAvifDecodeSupport()).toBe(false);
    expect(getAvifDecodeSupport()).toBe("unsupported");

    vi.stubGlobal("Image", originalImage);
  });
});
