// @vitest-environment jsdom

import { act, cleanup, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { TimelineItem } from "../domain/coreEvents";
import type { TimelineMediaDownloadState } from "../domain/types";
import { t } from "../i18n/messages";
import { MediaViewer, mediaViewerEntryFromGallery } from "./mediaViewer";
import { TimelineMediaAttachment } from "./timeline/TimelineMedia";
import { PdfViewerHost } from "./timeline/PdfViewerContext";

// #2605 review B4: a managed (`download/`) source is mounted only on a hold
// Core confirmed. A refused hold (capacity, IPC failure, missing file) leaves
// no managed URL mounted in the viewer's image or player, nor in the inline
// timeline player; a confirmed hold mounts them.

const holdDownloadedMedia = vi.fn<(sourceRef: string) => Promise<number | null | undefined>>();
const readDownloadedMediaBytes = vi.fn(async (_sourceRef: string) => new Uint8Array([1]));
vi.mock("../backend/linkMediaRuntime", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../backend/linkMediaRuntime")>()),
  // Desktop shell: managed files are protected by Core leases.
  managesMediaLeases: () => true,
  mediaSourceUrl: (sourceRef: string) => `koushi-media://localhost/${sourceRef}`,
  mediaStillSourceUrl: (sourceRef: string) => `koushi-media://localhost/still/${sourceRef}`,
  holdDownloadedMedia: (sourceRef: string) => holdDownloadedMedia(sourceRef),
  renewDownloadedMediaLease: async () => true,
  releaseDownloadedMedia: async () => undefined,
  readDownloadedMediaBytes: (sourceRef: string) => readDownloadedMediaBytes(sourceRef)
}));

const READY_REF = "download/1234567890123456/6543210987654321";

beforeEach(() => {
  Object.defineProperty(URL, "createObjectURL", {
    configurable: true,
    value: () => "blob:koushi/test-player"
  });
  Object.defineProperty(URL, "revokeObjectURL", { configurable: true, value: () => undefined });
});

afterEach(() => {
  cleanup();
  holdDownloadedMedia.mockReset();
  readDownloadedMediaBytes.mockClear();
});

async function settleHold() {
  await act(async () => {
    await Promise.resolve();
    await Promise.resolve();
  });
}

function managedUrlsMounted(): string[] {
  return Array.from(document.querySelectorAll<HTMLElement>("img, video, audio, source"))
    .map((element) => element.getAttribute("src") ?? "")
    .filter((src) => src.includes(READY_REF));
}

function viewerEntry(kind: "Image" | "Video", filename: string, mimetype: string) {
  return mediaViewerEntryFromGallery({
    event_id: "$held:example.invalid",
    room_id: "!room:example.invalid",
    sender: null,
    timestamp_ms: 1_800_000_000_000,
    media: {
      kind,
      filename,
      source: { mxc_uri: "mxc://example.invalid/held", encrypted: false, encryption_version: null },
      mimetype,
      size: 2048,
      width: 320,
      height: 200,
      thumbnail: null
    }
  });
}

function renderViewer(kind: "Image" | "Video", filename: string, mimetype: string) {
  const item = viewerEntry(kind, filename, mimetype);
  const download: TimelineMediaDownloadState = {
    kind: "ready",
    source_ref: READY_REF,
    width: 320,
    height: 200,
    mime_type: mimetype
  };
  const onRequestDownload = vi.fn();
  render(
    <MediaViewer
      index={0}
      items={[item]}
      mediaDownloads={{ [item.eventId]: download }}
      onClose={vi.fn()}
      onSelectIndex={vi.fn()}
      onRequestDownload={onRequestDownload}
    />
  );
  return { onRequestDownload };
}

function videoMedia(): NonNullable<TimelineItem["media"]> {
  return {
    kind: "Video",
    filename: "clip.mp4",
    source: { mxc_uri: "mxc://example.invalid/clip", encrypted: false, encryption_version: null },
    mimetype: "video/mp4",
    size: 100,
    width: null,
    height: null,
    thumbnail: null
  };
}

function renderInlineVideo() {
  const onDownload = vi.fn();
  render(
    <PdfViewerHost>
      <TimelineMediaAttachment
        media={videoMedia()}
        progress={null}
        downloadState={{
          kind: "ready",
          source_ref: READY_REF,
          width: null,
          height: null,
          mime_type: "video/mp4"
        }}
        canDownload
        onDownload={onDownload}
        onOpenMediaViewer={vi.fn()}
        onSaveMediaFile={vi.fn(async () => undefined)}
        saveName={null}
        viewerEntry={null}
      />
    </PdfViewerHost>
  );
  return { onDownload };
}

const playerLabel = () => t("timeline.mediaVideoPlayer", { filename: "clip.mp4" });

describe("managed media sources wait for a confirmed hold (#2605 review B4)", () => {
  it("leaves no managed image or player URL mounted in the viewer when the hold is refused", async () => {
    for (const [kind, filename, mimetype] of [
      ["Image", "held.png", "image/png"],
      ["Video", "held.mp4", "video/mp4"]
    ] as const) {
      holdDownloadedMedia.mockResolvedValueOnce(null);
      renderViewer(kind, filename, mimetype);
      // Not mounted while the hold is pending ...
      expect(managedUrlsMounted()).toEqual([]);
      await settleHold();
      // ... nor once Core refused it.
      expect(holdDownloadedMedia).toHaveBeenCalledWith(READY_REF);
      expect(managedUrlsMounted()).toEqual([]);
      expect(document.querySelector(".media-viewer-image")).toBeNull();
      expect(document.querySelector("video")).toBeNull();
      cleanup();
    }
  });

  it("mounts the viewer image once the hold is confirmed", async () => {
    holdDownloadedMedia.mockResolvedValueOnce(7);
    renderViewer("Image", "held.png", "image/png");
    expect(managedUrlsMounted()).toEqual([]);
    await settleHold();
    expect(managedUrlsMounted()).toEqual([`koushi-media://localhost/${READY_REF}`]);
  });

  it("does not read or mount the inline player when the hold is refused", async () => {
    holdDownloadedMedia.mockResolvedValueOnce(null);
    renderInlineVideo();
    await settleHold();
    await settleHold();
    expect(screen.queryByLabelText(playerLabel())).toBeNull();
    expect(readDownloadedMediaBytes).not.toHaveBeenCalled();
    expect(managedUrlsMounted()).toEqual([]);
  });

  it("mounts the inline player once the hold is confirmed", async () => {
    holdDownloadedMedia.mockResolvedValueOnce(7);
    renderInlineVideo();
    expect(await screen.findByLabelText(playerLabel())).toBeTruthy();
  });
});
