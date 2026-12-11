// @vitest-environment jsdom

import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import {
  probeAvifDecodeSupport,
  resetImageDecodeSupportForTests
} from "../../backend/imageDecodeSupport";
import { TimelineMediaAttachment } from "./TimelineMedia";
import type { TimelineItem } from "../../domain/coreEvents";
import type { TimelineMediaDownloadState } from "../../domain/types";
import { t } from "../../i18n/messages";

afterEach(() => {
  cleanup();
  resetImageDecodeSupportForTests();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

const DOWNLOAD_REF = "download/1234567890123456/6543210987654321";
const OTHER_DOWNLOAD_REF = "download/1234567890123456/9999999999999999";

function imageMedia(
  overrides: Partial<NonNullable<TimelineItem["media"]>> = {}
): NonNullable<TimelineItem["media"]> {
  return {
    kind: "Image",
    filename: "pic-labelled-avif.avif",
    source: {
      mxc_uri: "mxc://example.invalid/avif-pic",
      encrypted: false,
      encryption_version: null
    },
    mimetype: "image/avif",
    size: 12 * 1024,
    width: 320,
    height: 200,
    thumbnail: null,
    ...overrides
  };
}

function readyImage(
  mimeType: string | null,
  sourceRef = DOWNLOAD_REF
): TimelineMediaDownloadState {
  return {
    kind: "ready",
    source_ref: sourceRef,
    width: 320,
    height: 200,
    mime_type: mimeType
  };
}

describe("timeline image decode fallback (#2357)", () => {
  it("replaces a broken <img> with the attachment placeholder card and Save action", () => {
    const onSaveMediaFile = vi.fn(async () => undefined);
    const media = imageMedia({ filename: "corrupt.png", mimetype: "image/png" });

    render(
      <TimelineMediaAttachment
        media={media}
        progress={null}
        downloadState={readyImage("image/png")}
        canDownload
        onDownload={vi.fn()}
        onOpenMediaViewer={vi.fn()}
        onSaveMediaFile={onSaveMediaFile}
        saveName={{ kind: "image", timestampMs: 1_800_000_000_000 }}
        viewerEntry={null}
      />
    );

    const img = document.querySelector<HTMLImageElement>("img.message-media-image");
    expect(img).not.toBeNull();

    fireEvent.error(img!);

    expect(document.querySelector("img")).toBeNull();
    const placeholder = document.querySelector(".message-media-image-placeholder");
    expect(placeholder).not.toBeNull();
    expect(placeholder?.textContent).toContain("corrupt.png");
    expect(placeholder?.textContent).toContain("image/png");
    expect(placeholder?.textContent).toContain("12 KB");

    const saveButton = screen.getByRole("button", {
      name: t("timeline.downloadMedia", { filename: "corrupt.png" })
    });
    fireEvent.click(saveButton);
    expect(onSaveMediaFile).toHaveBeenCalledWith(
      DOWNLOAD_REF,
      "corrupt.png",
      { kind: "image", timestampMs: 1_800_000_000_000 }
    );
  });

  it("resets the image error state when the component is reused for another attachment", () => {
    const firstMedia = imageMedia({
      filename: "broken.png",
      mimetype: "image/png",
      source: { mxc_uri: "mxc://example.invalid/broken", encrypted: false, encryption_version: null }
    });
    const secondMedia = imageMedia({
      filename: "good.png",
      mimetype: "image/png",
      source: { mxc_uri: "mxc://example.invalid/good", encrypted: false, encryption_version: null }
    });

    const { rerender } = render(
      <TimelineMediaAttachment
        media={firstMedia}
        progress={null}
        downloadState={readyImage("image/png", DOWNLOAD_REF)}
        canDownload
        onDownload={vi.fn()}
        onOpenMediaViewer={vi.fn()}
        saveName={null}
        viewerEntry={null}
      />
    );

    fireEvent.error(document.querySelector("img.message-media-image")!);
    expect(document.querySelector("img")).toBeNull();

    rerender(
      <TimelineMediaAttachment
        media={secondMedia}
        progress={null}
        downloadState={readyImage("image/png", OTHER_DOWNLOAD_REF)}
        canDownload
        onDownload={vi.fn()}
        onOpenMediaViewer={vi.fn()}
        saveName={null}
        viewerEntry={null}
      />
    );

    const nextImg = document.querySelector<HTMLImageElement>("img.message-media-image");
    expect(nextImg).not.toBeNull();
    expect(nextImg?.alt).toBe("good.png");
    expect(nextImg?.src).toContain(OTHER_DOWNLOAD_REF.replace("download/", "download/png/"));
  });

  it("renders the placeholder card without an <img> when the AVIF probe reports cannot decode", async () => {
    vi.stubGlobal(
      "createImageBitmap",
      vi.fn(async () => {
        throw new DOMException("AVIF unsupported", "InvalidStateError");
      })
    );
    await probeAvifDecodeSupport();

    const onSaveMediaFile = vi.fn(async () => undefined);
    const onDownload = vi.fn();

    render(
      <TimelineMediaAttachment
        media={imageMedia()}
        progress={null}
        downloadState={readyImage("image/avif")}
        canDownload
        onDownload={onDownload}
        onOpenMediaViewer={vi.fn()}
        onSaveMediaFile={onSaveMediaFile}
        saveName={{ kind: "image", timestampMs: 1_800_000_000_000 }}
        viewerEntry={null}
      />
    );

    expect(document.querySelector("img")).toBeNull();
    const placeholder = document.querySelector(".message-media-image-placeholder");
    expect(placeholder).not.toBeNull();
    expect(placeholder?.textContent).toContain("pic-labelled-avif.avif");
    expect(placeholder?.textContent).toContain("image/avif");
    expect(placeholder?.textContent).toContain("12 KB");

    const saveButton = screen.getByRole("button", {
      name: t("timeline.downloadMedia", { filename: "pic-labelled-avif.avif" })
    });
    fireEvent.click(saveButton);
    expect(onSaveMediaFile).toHaveBeenCalledWith(
      DOWNLOAD_REF,
      "pic-labelled-avif.avif",
      { kind: "image", timestampMs: 1_800_000_000_000 }
    );
    expect(onDownload).not.toHaveBeenCalled();
  });

  it("keeps the inline <img> when the AVIF probe reports can decode, and still falls back on error", async () => {
    vi.stubGlobal(
      "createImageBitmap",
      vi.fn(async () => ({ width: 1, height: 1, close: vi.fn() }) as unknown as ImageBitmap)
    );
    await probeAvifDecodeSupport();

    render(
      <TimelineMediaAttachment
        media={imageMedia()}
        progress={null}
        downloadState={readyImage("image/avif")}
        canDownload
        onDownload={vi.fn()}
        onOpenMediaViewer={vi.fn()}
        onSaveMediaFile={vi.fn(async () => undefined)}
        saveName={null}
        viewerEntry={null}
      />
    );

    const img = document.querySelector<HTMLImageElement>("img.message-media-image");
    expect(img).not.toBeNull();
    expect(img?.src).toBe(
      `koushi-media://localhost/download/avif/1234567890123456/6543210987654321`
    );

    fireEvent.error(img!);
    expect(document.querySelector("img")).toBeNull();
    expect(document.querySelector(".message-media-image-placeholder")).not.toBeNull();
  });

  it("transitions an already-mounted AVIF card to <img> once a pending probe resolves supported", async () => {
    let resolveBitmap: ((bitmap: ImageBitmap) => void) | null = null;
    vi.stubGlobal(
      "createImageBitmap",
      vi.fn(
        () =>
          new Promise<ImageBitmap>((resolve) => {
            resolveBitmap = resolve;
          })
      )
    );
    const probe = probeAvifDecodeSupport();

    render(
      <TimelineMediaAttachment
        media={imageMedia()}
        progress={null}
        downloadState={readyImage("image/avif")}
        canDownload
        onDownload={vi.fn()}
        onOpenMediaViewer={vi.fn()}
        saveName={null}
        viewerEntry={null}
      />
    );

    expect(document.querySelector("img")).toBeNull();

    await act(async () => {
      resolveBitmap?.({ width: 1, height: 1, close: vi.fn() } as unknown as ImageBitmap);
      await probe;
    });

    const img = document.querySelector<HTMLImageElement>("img.message-media-image");
    expect(img).not.toBeNull();
    expect(img?.src).toBe(
      `koushi-media://localhost/download/avif/1234567890123456/6543210987654321`
    );
  });

  it("lets a ready image/heif card save directly without re-requesting a download", () => {
    const onSaveMediaFile = vi.fn(async () => undefined);
    const onDownload = vi.fn();

    render(
      <TimelineMediaAttachment
        media={imageMedia({ filename: "photo.heif", mimetype: "image/heif" })}
        progress={null}
        downloadState={readyImage("image/heif")}
        canDownload
        onDownload={onDownload}
        onOpenMediaViewer={vi.fn()}
        onSaveMediaFile={onSaveMediaFile}
        saveName={null}
        viewerEntry={null}
      />
    );

    expect(document.querySelector("img")).toBeNull();
    const placeholder = document.querySelector(".message-media-image-placeholder");
    expect(placeholder?.textContent).toContain("photo.heif");
    expect(placeholder?.textContent).toContain("image/heif");
    expect(placeholder?.textContent).toContain("12 KB");

    fireEvent.click(
      screen.getByRole("button", { name: t("timeline.downloadMedia", { filename: "photo.heif" }) })
    );
    expect(onSaveMediaFile).toHaveBeenCalledWith(DOWNLOAD_REF, "photo.heif", null);
    expect(onDownload).not.toHaveBeenCalled();
  });

  it("offers a retry action on failed sticker downloads", () => {
    const onDownload = vi.fn();

    render(
      <TimelineMediaAttachment
        media={imageMedia({ kind: "Sticker", filename: "Party cat", mimetype: "image/png" })}
        progress={null}
        downloadState={{ kind: "failed", failure_kind: "network" }}
        canDownload
        onDownload={onDownload}
        onOpenMediaViewer={vi.fn()}
        onSaveMediaFile={vi.fn(async () => undefined)}
        saveName={{ kind: "image", timestampMs: 1_800_000_000_000 }}
        viewerEntry={null}
      />
    );

    const retryButton = screen.getByRole("button", {
      name: t("timeline.mediaDownloadRetry")
    });
    fireEvent.click(retryButton);
    expect(onDownload).toHaveBeenCalledTimes(1);
  });
});
