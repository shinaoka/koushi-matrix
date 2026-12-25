// @vitest-environment jsdom

import { StrictMode } from "react";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import * as linkMediaRuntime from "../backend/linkMediaRuntime";

import {
  MediaViewer,
  imageViewerEntriesFromGallery,
  mediaViewerEntryFromGallery
} from "./mediaViewer";
import {
  probeAvifDecodeSupport,
  resetImageDecodeSupportForTests
} from "../backend/imageDecodeSupport";
import type {
  TimelineMediaDownloadState,
  TimelineMediaGalleryItem,
  TimelineMediaKind
} from "../domain/types";
import { t } from "../i18n/messages";

afterEach(() => {
  cleanup();
  resetImageDecodeSupportForTests();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

/** Three images in the room sequence, each with a ready download. */
const IMAGES = [
  { eventId: "$nav-1:example.invalid", filename: "nav-1.png", width: 320 },
  { eventId: "$nav-2:example.invalid", filename: "nav-2.png", width: 480 },
  { eventId: "$nav-3:example.invalid", filename: "nav-3.png", width: 640 }
];

function galleryItem(
  eventId: string,
  filename: string,
  width: number,
  kind: TimelineMediaKind = "Image"
): TimelineMediaGalleryItem {
  return {
    event_id: eventId,
    room_id: "!room:example.invalid",
    sender: null,
    timestamp_ms: 1_800_000_000_000,
    media: {
      kind,
      filename,
      source: {
        mxc_uri: `mxc://example.invalid/${width}`,
        encrypted: false,
        encryption_version: null
      },
      mimetype: "image/png",
      size: 2048,
      width,
      height: 200,
      thumbnail: null
    }
  };
}

const items = IMAGES.map((image) =>
  mediaViewerEntryFromGallery(galleryItem(image.eventId, image.filename, image.width))
);

const mediaDownloads: Record<string, TimelineMediaDownloadState> = Object.fromEntries(
  IMAGES.map((image) => [
    image.eventId,
    {
      kind: "ready" as const,
      source_ref: `data:image/png;base64,${image.width}`,
      width: image.width,
      height: 200,
      mime_type: "image/png"
    }
  ])
);

function renderViewer(index: number, overrides: Partial<Parameters<typeof MediaViewer>[0]> = {}) {
  const onSelectIndex = vi.fn();
  const view = render(
    <MediaViewer
      index={index}
      items={items}
      mediaDownloads={mediaDownloads}
      onClose={vi.fn()}
      onSelectIndex={onSelectIndex}
      {...overrides}
    />
  );
  return { ...view, onSelectIndex };
}

const stage = () => document.querySelector<HTMLElement>(".media-viewer-stage")!;
const shownSource = () =>
  document.querySelector<HTMLImageElement>(".media-viewer-image")?.src ?? null;

describe("media viewer image surface", () => {
  // #1140/#1133: the viewer owns no custom context menu, so the platform
  // webview's own image menu (WebKitGTK "Copy Image") must stay reachable.
  it("never cancels contextmenu on the full-size image", () => {
    renderViewer(0);

    const image = screen.getByRole("img", { name: "nav-1.png" });
    const notCancelled = fireEvent.contextMenu(image);

    expect(notCancelled).toBe(true);
  });

  // #2357: an image the webview cannot decode must not remain a broken <img>.
  it("falls back to the shared image placeholder with Save when <img> fires error", () => {
    const onSaveMediaFile = vi.fn(async () => undefined);
    renderViewer(0, { onSaveMediaFile });

    const image = screen.getByRole("img", { name: "nav-1.png" });
    fireEvent.error(image);

    expect(document.querySelector("img")).toBeNull();
    const placeholder = document.querySelector(".message-media-image-placeholder");
    expect(placeholder).not.toBeNull();
    expect(placeholder?.textContent).toContain("nav-1.png");
    expect(placeholder?.textContent).toContain("image/png");
    expect(placeholder?.textContent).toContain("2 KB");

    const saveButton = screen.getByRole("button", { name: "Download nav-1.png" });
    fireEvent.click(saveButton);
    expect(onSaveMediaFile).toHaveBeenCalledWith(
      "data:image/png;base64,320",
      "nav-1.png",
      items[0].saveName
    );
  });

  it("resets the image error state when switching to another attachment", () => {
    const { rerender } = renderViewer(0);

    fireEvent.error(screen.getByRole("img", { name: "nav-1.png" }));
    expect(document.querySelector("img")).toBeNull();

    rerender(
      <MediaViewer
        index={1}
        items={items}
        mediaDownloads={mediaDownloads}
        onClose={vi.fn()}
        onSelectIndex={vi.fn()}
      />
    );

    const nextImage = screen.getByRole("img", { name: "nav-2.png" });
    expect(nextImage.getAttribute("src")).toContain("480");
  });

  it("shows the placeholder card and Save when the AVIF probe says cannot decode", async () => {
    vi.stubGlobal(
      "createImageBitmap",
      vi.fn(async () => {
        throw new DOMException("AVIF unsupported", "InvalidStateError");
      })
    );
    await probeAvifDecodeSupport();

    const downloadRef = "download/1234567890123456/6543210987654321";
    const avifItem = {
      ...items[0],
      eventId: "$avif-1:example.invalid",
      filename: "pic-labelled-avif.avif",
      mimetype: "image/avif",
      size: 12 * 1024
    };
    const onSaveMediaFile = vi.fn(async () => undefined);

    renderViewer(0, {
      items: [avifItem],
      mediaDownloads: {
        [avifItem.eventId]: {
          kind: "ready",
          source_ref: downloadRef,
          width: 320,
          height: 200,
          mime_type: "image/avif"
        }
      },
      actionsFor: () => null,
      onSaveMediaFile
    });

    expect(document.querySelector("img")).toBeNull();
    const placeholder = document.querySelector(".message-media-image-placeholder");
    expect(placeholder).not.toBeNull();
    expect(placeholder?.textContent).toContain("pic-labelled-avif.avif");
    expect(placeholder?.textContent).toContain("image/avif");
    expect(placeholder?.textContent).toContain("12 KB");
    expect(placeholder?.textContent).not.toContain("Downloading");

    const saveButton = screen.getByRole("button", { name: "Download pic-labelled-avif.avif" });
    fireEvent.click(saveButton);
    expect(onSaveMediaFile).toHaveBeenCalledWith(
      downloadRef,
      "pic-labelled-avif.avif",
      avifItem.saveName
    );
  });

  it("keeps the <img> in the viewer when the AVIF probe says can decode", async () => {
    vi.stubGlobal(
      "createImageBitmap",
      vi.fn(async () => ({ width: 1, height: 1, close: vi.fn() }) as unknown as ImageBitmap)
    );
    await probeAvifDecodeSupport();

    const downloadRef = "download/1234567890123456/6543210987654321";
    const avifItem = {
      ...items[0],
      eventId: "$avif-ok:example.invalid",
      filename: "pic-labelled-avif.avif",
      mimetype: "image/avif"
    };

    renderViewer(0, {
      items: [avifItem],
      mediaDownloads: {
        [avifItem.eventId]: {
          kind: "ready",
          source_ref: downloadRef,
          width: 320,
          height: 200,
          mime_type: "image/avif"
        }
      }
    });

    const image = screen.getByRole("img", { name: "pic-labelled-avif.avif" });
    expect(image.getAttribute("src")).toBe(
      "koushi-media://localhost/download/avif/1234567890123456/6543210987654321"
    );
  });
});

describe("media viewer media kinds (#1810)", () => {
  it("keeps a video source through StrictMode's effect replay", () => {
    const videoItems = [{ ...items[0], kind: "Video" as const, mimetype: "video/mp4" }];
    render(
      <StrictMode>
        <MediaViewer
          index={0}
          items={videoItems}
          mediaDownloads={mediaDownloads}
          onClose={vi.fn()}
          onSelectIndex={vi.fn()}
        />
      </StrictMode>
    );
    const video = document.querySelector<HTMLVideoElement>(".media-viewer-video");
    expect(video).not.toBeNull();
    expect(video?.getAttribute("src")).toContain("data:image/png;base64,320");
  });

  it("stops and clears the video element when the viewer switches or unmounts", () => {
    const twoVideos = [
      { ...items[0], kind: "Video" as const, mimetype: "video/mp4" },
      { ...items[1], kind: "Video" as const, mimetype: "video/mp4" }
    ];
    const pause = vi.spyOn(HTMLMediaElement.prototype, "pause");
    const view = renderViewer(0, { items: twoVideos });
    const first = document.querySelector<HTMLVideoElement>(".media-viewer-video");
    expect(first).not.toBeNull();
    view.rerender(
      <MediaViewer
        index={1}
        items={twoVideos}
        mediaDownloads={mediaDownloads}
        onClose={vi.fn()}
        onSelectIndex={vi.fn()}
      />
    );
    expect(pause).toHaveBeenCalled();
    expect(first?.hasAttribute("src")).toBe(false);
    const second = document.querySelector<HTMLVideoElement>(".media-viewer-video");
    expect(second).not.toBe(first);
    view.unmount();
    expect(second?.hasAttribute("src")).toBe(false);
  });

  it("plays a ready video in the stage the retired timeline viewer used", () => {
    renderViewer(0, {
      items: [{ ...items[0], kind: "Video", mimetype: "video/mp4" }]
    });

    const video = document.querySelector<HTMLVideoElement>(".media-viewer-video");
    expect(video?.src).toContain("data:image/png;base64,320");
  });

  // #2633: WebKitGTK refuses `koushi-media:` in <video> (MEDIA_ERR_SRC_NOT_SUPPORTED).
  const videoRef = "download/1234567890123456/6543210987654321";
  const protocolVideo: Partial<Parameters<typeof MediaViewer>[0]> = {
    items: [{ ...items[0], kind: "Video", mimetype: "video/mp4" }],
    mediaDownloads: {
      [items[0].eventId]: {
        kind: "ready",
        source_ref: videoRef,
        width: 320,
        height: 200,
        mime_type: "video/mp4"
      }
    }
  };
  const viewerVideo = () => document.querySelector<HTMLVideoElement>(".media-viewer-video");
  const refuse = (video: HTMLVideoElement) => {
    Object.defineProperty(video, "error", { value: { code: 4 } });
    fireEvent.error(video);
  };

  it("replays a video the media stack refuses from a blob built over IPC", async () => {
    const readBytes = vi
      .spyOn(linkMediaRuntime, "readDownloadedMediaBytes")
      .mockResolvedValue(new Uint8Array([1, 2, 3]));
    const revokeObjectURL = vi.fn();
    class StubURL extends URL {
      static override createObjectURL = vi.fn(() => "blob:viewer-video");
      static override revokeObjectURL = revokeObjectURL;
    }
    vi.stubGlobal("URL", StubURL);
    const view = renderViewer(0, protocolVideo);

    const refused = viewerVideo()!;
    expect(refused.getAttribute("src")).toMatch(/^koushi-media:/);
    refuse(refused);

    await waitFor(() => {
      expect(viewerVideo()?.getAttribute("src")).toBe("blob:viewer-video");
      expect(document.querySelectorAll("video")).toHaveLength(1);
      expect(refused.hasAttribute("src")).toBe(false);
    });
    expect(readBytes).toHaveBeenCalledWith(videoRef);
    expect(revokeObjectURL).not.toHaveBeenCalled();
    view.unmount();
    expect(revokeObjectURL).toHaveBeenCalledExactlyOnceWith("blob:viewer-video");
  });

  it("keeps the refused video and says so when the blob read fails", async () => {
    vi.spyOn(linkMediaRuntime, "readDownloadedMediaBytes").mockRejectedValue(new Error("no"));
    renderViewer(0, protocolVideo);

    const refused = viewerVideo()!;
    refuse(refused);

    await screen.findByText("This format cannot be played here. Save the file to open it.");
    expect(viewerVideo()).toBe(refused);
    expect(refused.getAttribute("src")).toMatch(/^koushi-media:/);
  });

  it("does not fetch bytes for a failing source outside koushi-media", () => {
    const readBytes = vi.spyOn(linkMediaRuntime, "readDownloadedMediaBytes");
    renderViewer(0, { items: [{ ...items[0], kind: "Video", mimetype: "video/mp4" }] });

    const video = viewerVideo()!;
    refuse(video);

    expect(readBytes).not.toHaveBeenCalled();
    expect(viewerVideo()).toBe(video);
  });

  it("keeps a not-ready video on the file placeholder instead of downloading it", () => {
    const onRequestDownload = vi.fn();
    renderViewer(0, {
      items: [{ ...items[0], kind: "Video", mimetype: "video/mp4" }],
      mediaDownloads: {},
      onRequestDownload
    });

    expect(document.querySelector(".media-viewer-video")).toBeNull();
    expect(document.querySelector(".media-viewer-file-placeholder")).not.toBeNull();
    // #1810 asked for the image sequence's downloads only, never for files.
    expect(onRequestDownload).not.toHaveBeenCalled();
  });
});

describe("media viewer timeline footer (#1810)", () => {
  it("offers Save even when no actions resolve for the shown image", () => {
    renderViewer(0, { actionsFor: () => null });

    expect(screen.getByRole("button", { name: "Download nav-1.png" })).toBeTruthy();
  });

  it("keeps an action-less footer where the mount supplies no resolver", () => {
    renderViewer(0);

    expect(screen.queryByRole("button", { name: /Download/ })).toBeNull();
    expect(screen.queryByRole("button", { name: "Message actions" })).toBeNull();
  });

  it("retries a failed download once instead of on every state update", () => {
    const onRequestDownload = vi.fn();
    const { rerender } = renderViewer(0, {
      mediaDownloads: {
        [IMAGES[0].eventId]: { kind: "failed", failure_kind: "network" }
      },
      onRequestDownload
    });

    rerender(
      <MediaViewer
        index={0}
        items={items}
        mediaDownloads={{
          ...mediaDownloads,
          [IMAGES[0].eventId]: { kind: "failed", failure_kind: "network" }
        }}
        onClose={vi.fn()}
        onSelectIndex={vi.fn()}
        onRequestDownload={onRequestDownload}
      />
    );

    expect(onRequestDownload).toHaveBeenCalledTimes(1);
  });

  it("shows the too-large label without retrying when a download failed as tooLarge", () => {
    const onRequestDownload = vi.fn();
    const { rerender } = renderViewer(0, {
      mediaDownloads: {
        [IMAGES[0].eventId]: { kind: "failed", failure_kind: "tooLarge" }
      },
      onRequestDownload
    });

    expect(screen.getByText(t("timeline.mediaDownloadTooLarge"))).toBeTruthy();
    expect(screen.queryByText(t("timeline.mediaDownloadFailed"))).toBeNull();
    expect(onRequestDownload).not.toHaveBeenCalled();

    rerender(
      <MediaViewer
        index={0}
        items={items}
        mediaDownloads={{
          ...mediaDownloads,
          [IMAGES[0].eventId]: { kind: "failed", failure_kind: "tooLarge" }
        }}
        onClose={vi.fn()}
        onSelectIndex={vi.fn()}
        onRequestDownload={onRequestDownload}
      />
    );

    expect(screen.getByText(t("timeline.mediaDownloadTooLarge"))).toBeTruthy();
    expect(onRequestDownload).not.toHaveBeenCalled();
  });
});

describe("media viewer position (#1810)", () => {
  it("shows the position in the room sequence", () => {
    renderViewer(1);

    expect(document.querySelector(".media-viewer-counter")?.textContent).toBe("2/3");
  });

  it("hides navigation and the counter for a single image (#163)", () => {
    renderViewer(0, { items: [items[0]] });

    expect(screen.queryByRole("button", { name: "Next media" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Previous media" })).toBeNull();
    expect(document.querySelector(".media-viewer-counter")).toBeNull();
  });

  it("stops at the first image instead of wrapping to the last", () => {
    const { onSelectIndex } = renderViewer(0);

    const previous = screen.getByRole("button", { name: "Previous media" });
    expect(previous.hasAttribute("disabled")).toBe(true);
    fireEvent.click(previous);
    expect(onSelectIndex).not.toHaveBeenCalled();
  });

  it("stops at the last image instead of wrapping to the first", () => {
    const { onSelectIndex } = renderViewer(IMAGES.length - 1);

    const next = screen.getByRole("button", { name: "Next media" });
    expect(next.hasAttribute("disabled")).toBe(true);
    fireEvent.click(next);
    expect(onSelectIndex).not.toHaveBeenCalled();
  });
});

describe("media viewer keyboard navigation (#1810)", () => {
  it("navigates with ArrowRight when the image cannot pan", () => {
    const { onSelectIndex } = renderViewer(0);

    fireEvent.keyDown(stage(), { key: "ArrowRight" });

    expect(onSelectIndex).toHaveBeenCalledWith(1);
  });

  it("navigates with ArrowLeft when the image cannot pan", () => {
    const { onSelectIndex } = renderViewer(1);

    fireEvent.keyDown(stage(), { key: "ArrowLeft" });

    expect(onSelectIndex).toHaveBeenCalledWith(0);
  });

  it("jumps to the first and last image with Home and End", () => {
    const { onSelectIndex } = renderViewer(1);

    fireEvent.keyDown(stage(), { key: "End" });
    expect(onSelectIndex).toHaveBeenCalledWith(IMAGES.length - 1);

    fireEvent.keyDown(stage(), { key: "Home" });
    expect(onSelectIndex).toHaveBeenCalledWith(0);
  });

  it("leaves the arrows inert when there is nothing to navigate to", () => {
    const { onSelectIndex } = renderViewer(0, { items: [items[0]] });

    fireEvent.keyDown(stage(), { key: "ArrowRight" });

    expect(onSelectIndex).not.toHaveBeenCalled();
  });
});

describe("media viewer image switching (#1810)", () => {
  it("shows the switched image from its own download", () => {
    const { rerender } = renderViewer(0);
    expect(shownSource()).toContain(IMAGES[0].width.toString());

    rerender(
      <MediaViewer
        index={1}
        items={items}
        mediaDownloads={mediaDownloads}
        onClose={vi.fn()}
        onSelectIndex={vi.fn()}
      />
    );

    expect(shownSource()).toContain(IMAGES[1].width.toString());
  });

  it("resets zoom and pan when the image changes", () => {
    const { rerender } = renderViewer(0);
    fireEvent.click(screen.getByRole("button", { name: "Zoom in" }));
    fireEvent.click(screen.getByRole("button", { name: "Zoom in" }));
    expect(document.querySelector<HTMLElement>(".media-viewer-image")!.style.transform).toContain(
      "scale(1.5)"
    );

    rerender(
      <MediaViewer
        index={1}
        items={items}
        mediaDownloads={mediaDownloads}
        onClose={vi.fn()}
        onSelectIndex={vi.fn()}
      />
    );

    expect(document.querySelector<HTMLElement>(".media-viewer-image")!.style.transform).toContain(
      "scale(1)"
    );
  });
});

describe("media viewer older media (#1969)", () => {
  it("asks for older media at the oldest loaded image and its neighbour", () => {
    const onNearOldest = vi.fn();
    renderViewer(2, { onNearOldest });
    expect(onNearOldest).toHaveBeenCalledTimes(1);
    cleanup();

    const nearOldest = vi.fn();
    renderViewer(1, { onNearOldest: nearOldest });
    expect(nearOldest).toHaveBeenCalledTimes(1);
  });

  it("does not page while far from the oldest loaded image", () => {
    const onNearOldest = vi.fn();
    renderViewer(0, {
      onNearOldest,
      items: [...items, ...items.map((item) => ({ ...item, eventId: `${item.eventId}-older` }))]
    });
    expect(onNearOldest).not.toHaveBeenCalled();
  });

  it("asks again when the caller's pagination settles while still at the end", () => {
    const first = vi.fn();
    const { rerender } = renderViewer(2, { onNearOldest: first });
    const second = vi.fn();
    rerender(
      <MediaViewer
        index={2}
        items={items}
        mediaDownloads={mediaDownloads}
        onClose={vi.fn()}
        onSelectIndex={vi.fn()}
        onNearOldest={second}
      />
    );
    expect(first).toHaveBeenCalledTimes(1);
    expect(second).toHaveBeenCalledTimes(1);
  });

  it("enables Next once older images extend the sequence", () => {
    const { rerender } = renderViewer(2);
    const next = () => screen.getByRole("button", { name: "Next media" }) as HTMLButtonElement;
    expect(next().disabled).toBe(true);
    const older = mediaViewerEntryFromGallery(
      galleryItem("$nav-0:example.invalid", "nav-0.png", 160)
    );
    rerender(
      <MediaViewer
        index={2}
        items={[...items, older]}
        mediaDownloads={mediaDownloads}
        onClose={vi.fn()}
        onSelectIndex={vi.fn()}
      />
    );
    expect(next().disabled).toBe(false);
  });
});

describe("media viewer stickers (#2482)", () => {
  it("keeps stickers in the image viewer sequence with image save names", () => {
    const entries = imageViewerEntriesFromGallery([
      galleryItem("$image:example.invalid", "photo.png", 320),
      galleryItem("$sticker:example.invalid", "party.png", 128, "Sticker")
    ]);

    expect(entries.map((entry) => entry.eventId)).toEqual([
      "$image:example.invalid",
      "$sticker:example.invalid"
    ]);
    expect(entries[1].saveName).toEqual({
      kind: "image",
      timestampMs: 1_800_000_000_000
    });
  });

  it("requests and renders a sticker through the image branch", () => {
    const sticker = galleryItem(
      "$sticker:example.invalid",
      "party.png",
      128,
      "Sticker"
    );
    const entry = mediaViewerEntryFromGallery(sticker);
    const onRequestDownload = vi.fn();
    const { rerender } = render(
      <MediaViewer
        index={0}
        items={[entry]}
        mediaDownloads={{}}
        onClose={vi.fn()}
        onSelectIndex={vi.fn()}
        onRequestDownload={onRequestDownload}
      />
    );

    expect(onRequestDownload).toHaveBeenCalledWith("$sticker:example.invalid");
    expect(document.querySelector(".media-viewer-file-placeholder")).toBeNull();
    expect(document.querySelector(".media-viewer-image-placeholder")).not.toBeNull();

    rerender(
      <MediaViewer
        index={0}
        items={[entry]}
        mediaDownloads={{
          "$sticker:example.invalid": {
            kind: "ready",
            source_ref: "data:image/png;base64,128",
            width: 128,
            height: 128,
            mime_type: "image/png"
          }
        }}
        onClose={vi.fn()}
        onSelectIndex={vi.fn()}
        onRequestDownload={onRequestDownload}
      />
    );

    expect(screen.getByRole("img", { name: "party.png" }).getAttribute("src")).toBe(
      "data:image/png;base64,128"
    );
    expect(document.querySelector(".media-viewer-header p")?.textContent).toBe(
      "2 KB · 128x200"
    );
  });
});
