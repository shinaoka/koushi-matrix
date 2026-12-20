import { fakePort } from "./timeline/fakeDisplayDemandPort.testSupport";
// @vitest-environment jsdom

import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { EntityAvatar } from "./Shell";
import { openExternalHttpUrl } from "../backend/linkMediaRuntime";

vi.mock("../backend/linkMediaRuntime", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../backend/linkMediaRuntime")>()),
  openExternalHttpUrl: vi.fn(async () => undefined)
}));

import type { TimelineMediaGalleryItem } from "../domain/types";
import { type CoreEventPayload, type TimelineItem } from "../domain/coreEvents";
import { setActiveLocaleProfile } from "../i18n/messages";
import {
  KEY,
  baseTransport,
  fileMessage,
  imageMessage,
  message,
  mockMeasuredViewport,
  mockTimelineRects
} from "./timelineViewTestSupport";
import {
  TimelineView,
  clearTimelineViewportSessionMemoryForTests,
  timelineMediaDisplayBoxForTests
} from "./TimelineView";

const AVATAR_DATA_URL_B = "data:image/gif;base64,R0lGODlhAQABAIAAAAD/AP///ywAAAAAAQABAAACAUwAOw==";

class MockIntersectionObserver {
  static instances: MockIntersectionObserver[] = [];
  private readonly callback: IntersectionObserverCallback;
  private readonly observed: Element[] = [];

  constructor(callback: IntersectionObserverCallback) {
    this.callback = callback;
    MockIntersectionObserver.instances.push(this);
  }

  observe(target: Element) {
    this.observed.push(target);
  }

  disconnect() {}
  unobserve() {}
  takeRecords(): IntersectionObserverEntry[] { return []; }

  trigger(target = this.observed[0]) {
    if (!target) return;
    this.callback(
      [{ isIntersecting: true, target } as IntersectionObserverEntry],
      this as unknown as IntersectionObserver
    );
  }
}

beforeEach(() => {
  // Give the small fixtures real row heights. Scroll tests override the geometry.
  mockMeasuredViewport({}, 600, 72);
  MockIntersectionObserver.instances = [];
  vi.stubGlobal("IntersectionObserver", MockIntersectionObserver);
});

async function triggerFirstAvatarObserver() {
  await waitFor(() => expect(MockIntersectionObserver.instances.length).toBeGreaterThan(0));
  MockIntersectionObserver.instances[0]?.trigger();
}

afterEach(() => {
  cleanup();
  clearTimelineViewportSessionMemoryForTests();
  setActiveLocaleProfile("en", "none");
  vi.useRealTimers();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

describe("TimelineView", () => {

  it("computes a stable clamped media box for known image dimensions", () => {
    expect(timelineMediaDisplayBoxForTests(2048, 1188)).toEqual({
      inlineSize: 420,
      blockSize: 244
    });
    expect(timelineMediaDisplayBoxForTests(800, 1600)).toEqual({
      inlineSize: 130,
      blockSize: 260
    });
    expect(timelineMediaDisplayBoxForTests(null, 1600)).toEqual({
      inlineSize: 347,
      blockSize: 260
    });
    expect(timelineMediaDisplayBoxForTests(800, null)).toEqual({
      inlineSize: 347,
      blockSize: 260
    });
  });

  it("automatically requests previews for encrypted image attachments", async () => {
    let emit: (payload: CoreEventPayload) => void = () => undefined;
    const downloadMedia = vi.fn(async () => undefined);
    const transport = baseTransport({
      downloadMedia,
      listenCoreEvents(nextListener) {
        emit = nextListener;
        return () => undefined;
      }
    });

    const view = render(
      <TimelineView
        timelineKey={KEY}
        roomId="!room:example.invalid"
        transport={transport}
        onReply={vi.fn()}
      />
    );

    act(() => {
      emit({
        kind: "Timeline",
        event: {
          InitialItems: {
            request_id: null,
            key: KEY,
            generation: 1,
            items: [imageMessage("$encrypted-image", true)]
          }
        }
      });
    });

    await waitFor(() => {
      expect(downloadMedia).toHaveBeenCalledWith(
        "!room:example.invalid",
        "$encrypted-image"
      );
    });
    // A Core failure ends this attempt. A pending update must not clear
    // the dispatch latch and create an automatic retry loop.
    for (const state of [
      { kind: "pending", progress: null },
      { kind: "failed", failure_kind: "network" }
    ] as const) {
      view.rerender(
        <TimelineView
          timelineKey={KEY}
          roomId="!room:example.invalid"
          transport={transport}
          onReply={vi.fn()}
          mediaDownloads={{ "$encrypted-image": state }}
        />
      );
    }
    expect(downloadMedia).toHaveBeenCalledTimes(1);
  });

  // #2096: the timeline owns the one auto-fetch policy, so a text file small
  // enough to preview fetches itself, a large one never does, and an audio file
  // is left for the reader's click.
  it("routes a gallery-launched audio attachment through the timeline transport (#2315)", async () => {
    Object.defineProperty(URL, "createObjectURL", { configurable: true, value: () => "blob:koushi/gallery" });
    Object.defineProperty(URL, "revokeObjectURL", { configurable: true, value: () => undefined });
    const readMediaBytes = vi.fn(async (_sourceRef: string) => new Uint8Array([1, 2, 3]));
    const transport = baseTransport({ readMediaBytes });
    let open: ((item: TimelineMediaGalleryItem) => void) | null = null;
    const sourceRef = "download/1111111111111111/2222222222222222";

    render(
      <TimelineView
        timelineKey={KEY}
        roomId="!room:example.invalid"
        transport={transport}
        mediaDownloads={{
          "$gallery-audio": {
            kind: "ready",
            source_ref: sourceRef,
            width: null,
            height: null,
            mime_type: "audio/mpeg"
          }
        }}
        onRegisterOpenGalleryItem={(handler) => {
          open = handler;
        }}
        onReply={vi.fn()}
      />
    );

    await waitFor(() => expect(open).not.toBeNull());
    act(() => {
      open!({
        event_id: "$gallery-audio",
        room_id: "!room:example.invalid",
        sender: null,
        timestamp_ms: 1,
        media: {
          kind: "Audio",
          filename: "voice.mp3",
          source: { mxc_uri: "mxc://example.invalid/a", encrypted: false, encryption_version: null },
          mimetype: "audio/mpeg",
          size: 3,
          width: null,
          height: null,
          thumbnail: null
        }
      } as TimelineMediaGalleryItem);
    });

    await waitFor(() => expect(readMediaBytes).toHaveBeenCalledWith(sourceRef));
  });

  it("routes automatic previews through the pane demand set", async () => {
    let emit: (payload: CoreEventPayload) => void = () => undefined;
    const downloadMedia = vi.fn(async (_roomId: string, _eventId: string) => undefined);
    const { port, calls } = fakePort();
    const transport = baseTransport({
      displayDemand: port,
      downloadMedia,
      listenCoreEvents(nextListener) {
        emit = nextListener;
        return () => undefined;
      }
    });

    render(
      <TimelineView
        timelineKey={KEY}
        roomId="!room:example.invalid"
        transport={transport}
        onReply={vi.fn()}
      />
    );

    act(() => {
      emit({
        kind: "Timeline",
        event: {
          InitialItems: {
            request_id: null,
            key: KEY,
            generation: 1,
            items: [
              { ...fileMessage("$small-log"), media: { ...fileMessage("$small-log").media!, filename: "server.log", mimetype: "text/plain", size: 2048 } },
              { ...fileMessage("$large-log"), media: { ...fileMessage("$large-log").media!, filename: "dump.log", mimetype: "text/plain", size: 256 * 1024 + 1 } },
              { ...fileMessage("$voice"), media: { ...fileMessage("$voice").media!, filename: "voice.mp3", mimetype: "audio/mpeg", size: 64_000 } }
            ]
          }
        }
      });
    });

    await waitFor(() => expect(calls.replaces.at(-1)?.entries).toContainEqual(
      expect.objectContaining({ purpose: "filePreview", source_event_id: "$small-log" })
    ));
    expect(downloadMedia).not.toHaveBeenCalled();
  });

  it("auto-fetches only the text attachment a card can preview", async () => {
    let emit: (payload: CoreEventPayload) => void = () => undefined;
    const downloadMedia = vi.fn(async (_roomId: string, _eventId: string) => undefined);
    const transport = baseTransport({
      downloadMedia,
      listenCoreEvents(nextListener) {
        emit = nextListener;
        return () => undefined;
      }
    });

    render(
      <TimelineView
        timelineKey={KEY}
        roomId="!room:example.invalid"
        transport={transport}
        onReply={vi.fn()}
      />
    );

    act(() => {
      emit({
        kind: "Timeline",
        event: {
          InitialItems: {
            request_id: null,
            key: KEY,
            generation: 1,
            items: [
              { ...fileMessage("$small-log"), media: { ...fileMessage("$small-log").media!, filename: "server.log", mimetype: "text/plain", size: 2048 } },
              { ...fileMessage("$large-log"), media: { ...fileMessage("$large-log").media!, filename: "dump.log", mimetype: "text/plain", size: 256 * 1024 + 1 } },
              { ...fileMessage("$voice"), media: { ...fileMessage("$voice").media!, filename: "voice.mp3", mimetype: "audio/mpeg", size: 64_000 } }
            ]
          }
        }
      });
    });

    await waitFor(() => {
      expect(downloadMedia).toHaveBeenCalledWith("!room:example.invalid", "$small-log");
    });
    const requested = downloadMedia.mock.calls.map((call) => call[1]);
    expect(requested).toEqual(["$small-log"]);
  });

  it("renders ready image with image-first layout and hover download overlay", async () => {
    let emit: (payload: CoreEventPayload) => void = () => undefined;
    const transport = baseTransport({
      listenCoreEvents(nextListener) {
        emit = nextListener;
        return () => undefined;
      }
    });

    render(
      <TimelineView
        timelineKey={KEY}
        roomId="!room:example.invalid"
        transport={transport}
        mediaDownloads={{
          "$ready-image": {
            kind: "ready",
            source_ref: "download/1111111111111111/2222222222222222",
            width: 2048,
            height: 1188,
            mime_type: "image/png"
          }
        }}
        onReply={vi.fn()}
      />
    );

    act(() => {
      emit({
        kind: "Timeline",
        event: {
          InitialItems: {
            request_id: null,
            key: KEY,
            generation: 1,
            items: [imageMessage("$ready-image", false)]
          }
        }
      });
    });

    await waitFor(() => {
      const media = document.querySelector('[data-event-id="$ready-image"] .message-media');
      expect(media).not.toBeNull();
      expect(media?.getAttribute("data-download-state")).toBe("ready");
      // #163: image-first layout — the preview is the primary block. The
      // filename lives on the image (alt), not as text laid over the preview,
      // and download appears in the hover/focus action overlay.
      const image = media?.querySelector<HTMLImageElement>(".message-media-image");
      expect(image).not.toBeNull();
      expect(image?.getAttribute("alt")).toBe("photo.png");
      const actionButtons = Array.from(
        media?.querySelectorAll<HTMLButtonElement>(
          ".message-media-hover-actions .message-media-hover-action"
        ) ?? []
      );
      const actionLabels = actionButtons.map((button) => button.getAttribute("aria-label"));
      expect(actionLabels).toEqual(["Show media details for photo.png", "Download photo.png"]);
      const downloadButton = actionButtons.find(
        (button) => button.getAttribute("aria-label") === "Download photo.png"
      );
      expect(downloadButton).not.toBeNull();
      expect(downloadButton?.tagName).toBe("BUTTON");
      expect(media?.textContent).not.toContain("image/png");
      expect(media?.textContent).not.toContain("407 KB");
    });
  });

  it("renders ready file downloads as navigation-safe buttons", async () => {
    let emit: (payload: CoreEventPayload) => void = () => undefined;
    const transport = baseTransport({
      listenCoreEvents(nextListener) {
        emit = nextListener;
        return () => undefined;
      }
    });

    render(
      <TimelineView
        timelineKey={KEY}
        roomId="!room:example.invalid"
        transport={transport}
        mediaDownloads={{
          "$ready-file": {
            kind: "ready",
            source_ref: "download/3333333333333333/4444444444444444",
            width: null,
            height: null,
            mime_type: "application/pdf"
          }
        }}
        onReply={vi.fn()}
      />
    );

    act(() => {
      emit({
        kind: "Timeline",
        event: {
          InitialItems: {
            request_id: null,
            key: KEY,
            generation: 1,
            items: [fileMessage("$ready-file")]
          }
        }
      });
    });

    await waitFor(() => {
      const downloadButton = document.querySelector<HTMLButtonElement>(
        '[data-event-id="$ready-file"] button.message-media-download'
      );
      expect(downloadButton).not.toBeNull();
      expect(downloadButton?.getAttribute("aria-label")).toBe("Download notes.pdf");
    });
  });

  it("saves an initially idle file after its first download becomes ready", async () => {
    let emit: (payload: CoreEventPayload) => void = () => undefined;
    const downloadMedia = vi.fn(async () => undefined);
    const saveMediaFile = vi.fn(async () => undefined);
    const transport = baseTransport({
      downloadMedia,
      saveMediaFile,
      listenCoreEvents(nextListener) {
        emit = nextListener;
        return () => undefined;
      }
    });
    const props = {
      timelineKey: KEY,
      roomId: "!room:example.invalid",
      transport,
      onReply: vi.fn()
    };

    const { rerender } = render(<TimelineView {...props} onReply={vi.fn()} />);
    act(() => {
      emit({
        kind: "Timeline",
        event: {
          InitialItems: {
            request_id: null,
            key: KEY,
            generation: 1,
            items: [fileMessage("$idle-file")]
          }
        }
      });
    });

    fireEvent.click(await screen.findByRole("button", { name: "Download notes.pdf" }));
    await waitFor(() =>
      expect(downloadMedia).toHaveBeenCalledWith("!room:example.invalid", "$idle-file")
    );

    rerender(
      <TimelineView
        {...props}
        onReply={vi.fn()}
        mediaDownloads={{
          "$idle-file": {
            kind: "ready",
            source_ref: "download/3333333333333333/4444444444444444",
            width: null,
            height: null,
            mime_type: "application/pdf"
          }
        }}
      />
    );

    await waitFor(() =>
      expect(saveMediaFile).toHaveBeenCalledWith("download/3333333333333333/4444444444444444", "notes.pdf", {
        kind: "file",
        timestampMs: 1_800_000_000_000
      })
    );
    expect(saveMediaFile).toHaveBeenCalledTimes(1);
  });

  it("does not save a file that becomes ready without a download click", async () => {
    let emit: (payload: CoreEventPayload) => void = () => undefined;
    const saveMediaFile = vi.fn(async () => undefined);
    const transport = baseTransport({
      saveMediaFile,
      listenCoreEvents(nextListener) {
        emit = nextListener;
        return () => undefined;
      }
    });
    const { rerender } = render(
      <TimelineView
        timelineKey={KEY}
        roomId="!room:example.invalid"
        transport={transport}
        onReply={vi.fn()}
      />
    );

    act(() => {
      emit({
        kind: "Timeline",
        event: {
          InitialItems: {
            request_id: null,
            key: KEY,
            generation: 1,
            items: [fileMessage("$ready-without-click")]
          }
        }
      });
    });
    rerender(
      <TimelineView
        timelineKey={KEY}
        roomId="!room:example.invalid"
        transport={transport}
        mediaDownloads={{
          "$ready-without-click": {
            kind: "ready",
            source_ref: "download/3333333333333333/4444444444444444",
            width: null,
            height: null,
            mime_type: "application/pdf"
          }
        }}
        onReply={vi.fn()}
      />
    );

    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(saveMediaFile).not.toHaveBeenCalled();
  });

  it("clears save intent on failure and rearms it for a retry", async () => {
    let emit: (payload: CoreEventPayload) => void = () => undefined;
    const downloadMedia = vi.fn(async () => undefined);
    const saveMediaFile = vi.fn(async () => undefined);
    const transport = baseTransport({
      downloadMedia,
      saveMediaFile,
      listenCoreEvents(nextListener) {
        emit = nextListener;
        return () => undefined;
      }
    });
    const props = {
      timelineKey: KEY,
      roomId: "!room:example.invalid",
      transport,
      onReply: vi.fn()
    };
    const { rerender } = render(<TimelineView {...props} onReply={vi.fn()} />);
    act(() => {
      emit({
        kind: "Timeline",
        event: {
          InitialItems: {
            request_id: null,
            key: KEY,
            generation: 1,
            // A PDF inside the preview cap now fetches itself (#2096); this test is
            // about the explicit Download click, so keep the file above the cap.
            items: [
              {
                ...fileMessage("$retry-file"),
                media: { ...fileMessage("$retry-file").media!, size: 32 * 1024 * 1024 + 1 }
              }
            ]
          }
        }
      });
    });

    fireEvent.click(await screen.findByRole("button", { name: "Download notes.pdf" }));
    await waitFor(() => expect(downloadMedia).toHaveBeenCalledTimes(1));
    rerender(
      <TimelineView
        {...props}
        onReply={vi.fn()}
        mediaDownloads={{
          "$retry-file": { kind: "failed", failure_kind: "network" }
        }}
      />
    );
    expect(saveMediaFile).not.toHaveBeenCalled();

    fireEvent.click(await screen.findByRole("button", { name: "Retry" }));
    expect(downloadMedia).toHaveBeenCalledTimes(2);
    rerender(
      <TimelineView
        {...props}
        onReply={vi.fn()}
        mediaDownloads={{
          "$retry-file": {
            kind: "ready",
            source_ref: "download/3333333333333333/4444444444444444",
            width: null,
            height: null,
            mime_type: "application/pdf"
          }
        }}
      />
    );

    await waitFor(() =>
      expect(saveMediaFile).toHaveBeenCalledWith("download/3333333333333333/4444444444444444", "notes.pdf", {
        kind: "file",
        timestampMs: 1_800_000_000_000
      })
    );
    expect(saveMediaFile).toHaveBeenCalledTimes(1);
  });

  it("routes ready image preview downloads through the transport when available", async () => {
    let emit: (payload: CoreEventPayload) => void = () => undefined;
    const fetchMock = vi.fn(async () => new Response(new Blob(["image"], { type: "image/png" })));
    const createObjectURL = vi.fn(() => "blob:downloaded-image");
    const revokeObjectURL = vi.fn();
    const OriginalURL = URL;
    class MockURL extends OriginalURL {
      static override createObjectURL = createObjectURL;
      static override revokeObjectURL = revokeObjectURL;
    }
    const clickedAnchors: HTMLAnchorElement[] = [];
    vi.stubGlobal("fetch", fetchMock);
    vi.stubGlobal("URL", MockURL);
    vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(function (
      this: HTMLAnchorElement
    ) {
      clickedAnchors.push(this);
    });
    const saveMediaFile = vi.fn(async () => undefined);
    const transport = baseTransport({
      listenCoreEvents(nextListener) {
        emit = nextListener;
        return () => undefined;
      },
      saveMediaFile
    });

    render(
      <TimelineView
        timelineKey={KEY}
        roomId="!room:example.invalid"
        transport={transport}
        mediaDownloads={{
          "$ready-image": {
            kind: "ready",
            source_ref: "download/1234567890123456/6543210987654321",
            width: 2048,
            height: 1188,
            mime_type: "image/png"
          }
        }}
        onReply={vi.fn()}
      />
    );

    act(() => {
      emit({
        kind: "Timeline",
        event: {
          InitialItems: {
            request_id: null,
            key: KEY,
            generation: 1,
            items: [imageMessage("$ready-image", false)]
          }
        }
      });
    });

    const downloadButton = await screen.findByRole("button", { name: "Download photo.png" });
    fireEvent.click(downloadButton);

    await waitFor(() => {
      expect(saveMediaFile).toHaveBeenCalledWith(
        "download/1234567890123456/6543210987654321",
        "photo.png",
        { kind: "image", timestampMs: 1_800_000_000_000 }
      );
    });
    expect(fetchMock).not.toHaveBeenCalled();
    expect(createObjectURL).not.toHaveBeenCalled();
    expect(clickedAnchors).toHaveLength(0);
    expect(screen.queryByRole("dialog", { name: "Media viewer" })).toBeNull();
  });

  it("does not request encrypted image previews for off-window initial virtualized items", async () => {
    let emit: (payload: CoreEventPayload) => void = () => undefined;
    const downloadMedia = vi.fn(async () => undefined);
    const transport = baseTransport({
      downloadMedia,
      listenCoreEvents(nextListener) {
        emit = nextListener;
        return () => undefined;
      }
    });
    const items = Array.from({ length: 147 }, (_, index) =>
      index === 70
        ? imageMessage("$offscreen-image", true)
        : message(`$plain-${index}`, `Plain ${index}`)
    );

    render(
      <TimelineView
        timelineKey={KEY}
        roomId="!room:example.invalid"
        transport={transport}
        onReply={vi.fn()}
      />
    );

    act(() => {
      emit({
        kind: "Timeline",
        event: {
          InitialItems: {
            request_id: null,
            key: KEY,
            generation: 1,
            items
          }
        }
      });
    });

    await waitFor(() => {
      const renderedItems = Number(
        screen.getByTestId("timeline-view").getAttribute("data-rendered-items")
      );
      expect(renderedItems).toBeGreaterThan(0);
      expect(renderedItems).toBeLessThan(items.length);
    });
    expect(downloadMedia).not.toHaveBeenCalledWith(
      "!room:example.invalid",
      "$offscreen-image"
    );
    expect(downloadMedia).not.toHaveBeenCalled();
  });

  it("opens ready image previews in an in-app media viewer", async () => {
    let emit: (payload: CoreEventPayload) => void = () => undefined;
    const transport = baseTransport({
      listenCoreEvents(nextListener) {
        emit = nextListener;
        return () => undefined;
      }
    });

    render(
      <TimelineView
        timelineKey={KEY}
        roomId="!room:example.invalid"
        transport={transport}
        mediaDownloads={{
          "$ready-image": {
            kind: "ready",
            source_ref: "download/1234567890123456/6543210987654321",
            width: 2048,
            height: 1188,
            mime_type: "image/png"
          }
        }}
        onReply={vi.fn()}
      />
    );

    act(() => {
      emit({
        kind: "Timeline",
        event: {
          InitialItems: {
            request_id: null,
            key: KEY,
            generation: 1,
            items: [imageMessage("$ready-image", true)]
          }
        }
      });
    });

    await waitFor(() => {
      const image = screen.getByRole("img", { name: "photo.png" });
      const previewButton = image.closest("button");
      expect(previewButton?.getAttribute("aria-label")).toBe("Open file");
      const media = document.querySelector(".message-media");
      // #163: image-first layout. The encrypted badge stays visible as a
      // security signal and the download sits in the hover overlay, but
      // filename/mimetype/size no longer occupy layout over the preview.
      expect(media?.querySelector(".message-media-image-badge")?.textContent).toContain(
        "Encrypted"
      );
      expect(media?.querySelector(".message-media-hover-actions")).not.toBeNull();
      expect(media?.textContent).not.toContain("image/png");
      expect(media?.textContent).not.toContain("407 KB");
    });

    fireEvent.click(screen.getByRole("button", { name: "Open file" }));

    const viewer = await screen.findByRole("dialog", { name: "Media viewer" });
    expect(viewer.textContent).toContain("photo.png");
    expect(viewer.textContent).toContain("407 KB");
    expect(viewer.querySelector<HTMLImageElement>(".media-viewer-image")?.src).toContain(
      "koushi-media://localhost/download/png/1234567890123456/6543210987654321"
    );

    fireEvent.click(screen.getByRole("button", { name: "Close media viewer" }));
    await waitFor(() => {
      expect(screen.queryByRole("dialog", { name: "Media viewer" })).toBeNull();
    });
  });

  it("keeps ready image metadata behind an inline details action", async () => {
    let emit: (payload: CoreEventPayload) => void = () => undefined;
    const transport = baseTransport({
      listenCoreEvents(nextListener) {
        emit = nextListener;
        return () => undefined;
      }
    });

    render(
      <TimelineView
        timelineKey={KEY}
        roomId="!room:example.invalid"
        transport={transport}
        mediaDownloads={{
          "$ready-image": {
            kind: "ready",
            source_ref: "download/1234567890123456/6543210987654321",
            width: 2048,
            height: 1188,
            mime_type: "image/png"
          }
        }}
        onReply={vi.fn()}
      />
    );

    act(() => {
      emit({
        kind: "Timeline",
        event: {
          InitialItems: {
            request_id: null,
            key: KEY,
            generation: 1,
            items: [imageMessage("$ready-image", true)]
          }
        }
      });
    });

    const detailsButton = await screen.findByRole("button", {
      name: "Show media details for photo.png"
    });
    const media = document.querySelector(".message-media");
    expect(media?.textContent).not.toContain("image/png");
    expect(media?.textContent).not.toContain("407 KB");

    fireEvent.click(detailsButton);

    const details = await screen.findByRole("dialog", { name: "Media details" });
    expect(details.textContent).toContain("photo.png");
    expect(details.textContent).toContain("image/png");
    expect(details.textContent).toContain("407 KB");
    expect(details.textContent).toContain("2048x1188");
    expect(details.textContent).toContain("Encrypted");
  });

  it("focuses the media viewer close control and returns focus to the clicked image", async () => {
    let emit: (payload: CoreEventPayload) => void = () => undefined;
    const transport = baseTransport({
      listenCoreEvents(nextListener) {
        emit = nextListener;
        return () => undefined;
      }
    });

    render(
      <TimelineView
        timelineKey={KEY}
        roomId="!room:example.invalid"
        transport={transport}
        mediaDownloads={{
          "$ready-image": {
            kind: "ready",
            source_ref: "download/1234567890123456/6543210987654321",
            width: 2048,
            height: 1188,
            mime_type: "image/png"
          }
        }}
        onReply={vi.fn()}
      />
    );

    act(() => {
      emit({
        kind: "Timeline",
        event: {
          InitialItems: {
            request_id: null,
            key: KEY,
            generation: 1,
            items: [imageMessage("$ready-image", false)]
          }
        }
      });
    });

    const openButton = await screen.findByRole("button", { name: "Open file" });
    openButton.focus();
    fireEvent.click(openButton);

    const viewer = await screen.findByRole("dialog", { name: "Media viewer" });
    const closeButton = within(viewer).getByRole("button", { name: "Close media viewer" });
    await waitFor(() => {
      expect(document.activeElement).toBe(closeButton);
    });

    const tabEvent = new KeyboardEvent("keydown", {
      key: "Tab",
      bubbles: true,
      cancelable: true
    });
    // Keyboard events originate at the focused control. jsdom has no layout;
    // expose the mounted controls' rects for the shared visibility filter.
    for (const control of viewer.querySelectorAll<HTMLElement>("button")) {
      vi.spyOn(control, "getClientRects").mockReturnValue([{}] as unknown as DOMRectList);
    }
    closeButton.dispatchEvent(tabEvent);
    expect(tabEvent.defaultPrevented).toBe(true);
    expect(viewer.contains(document.activeElement)).toBe(true);

    fireEvent.keyDown(document.activeElement!, { key: "Escape" });
    await waitFor(() => {
      expect(screen.queryByRole("dialog", { name: "Media viewer" })).toBeNull();
    });
    expect(document.activeElement).toBe(openButton);
  });

  it("routes media viewer message actions through the event transport", async () => {
    let emit: (payload: CoreEventPayload) => void = () => undefined;
    const loadMessageSource = vi.fn(async () => undefined);
    const redactMessage = vi.fn(async () => undefined);
    const forwardMessage = vi.fn(async () => undefined);
    const transport = baseTransport({
      listenCoreEvents(nextListener) {
        emit = nextListener;
        return () => undefined;
      },
      loadMessageSource,
      redactMessage,
      forwardMessage
    });

    render(
      <TimelineView
        timelineKey={KEY}
        roomId="!room:example.invalid"
        transport={transport}
        mediaDownloads={{
          "$ready-image": {
            kind: "ready",
            source_ref: "download/1234567890123456/6543210987654321",
            width: 2048,
            height: 1188,
            mime_type: "image/png"
          }
        }}
        forwardDestinations={[
          {
            room_id: "!destination:example.invalid",
            display_name: "Destination room"
          }
        ]}
        onReply={vi.fn()}
      />
    );

    act(() => {
      emit({
        kind: "Timeline",
        event: {
          InitialItems: {
            request_id: null,
            key: KEY,
            generation: 1,
            items: [
              {
                ...imageMessage("$ready-image", false),
                can_redact: true,
                actions: {
                  can_copy: false,
                  can_forward: true,
                  can_reply: true,
                  can_permalink: false,
                  can_view_source: true,
                  can_pin: true
                }
              }
            ]
          }
        }
      });
    });

    fireEvent.click(await screen.findByRole("button", { name: "Open file" }));
    let viewer = await screen.findByRole("dialog", { name: "Media viewer" });
    fireEvent.click(within(viewer).getByRole("button", { name: "Message actions" }));
    expect(within(viewer).getByRole("menu", { name: "Message actions" })).not.toBeNull();
    fireEvent.click(within(viewer).getByRole("menuitem", { name: "Forward" }));
    fireEvent.click(within(viewer).getByRole("menuitem", { name: "Destination room" }));
    await waitFor(() => {
      expect(forwardMessage).toHaveBeenCalledWith(
        "!room:example.invalid",
        "$ready-image",
        "!destination:example.invalid"
      );
      expect(screen.queryByRole("dialog", { name: "Media viewer" })).toBeNull();
    });

    fireEvent.click(screen.getByRole("button", { name: "Open file" }));
    viewer = await screen.findByRole("dialog", { name: "Media viewer" });
    fireEvent.click(within(viewer).getByRole("button", { name: "Message actions" }));
    fireEvent.click(within(viewer).getByRole("menuitem", { name: "View source" }));
    await waitFor(() => {
      expect(loadMessageSource).toHaveBeenCalledWith("!room:example.invalid", "$ready-image");
      expect(screen.queryByRole("dialog", { name: "Media viewer" })).toBeNull();
    });

    fireEvent.click(screen.getByRole("button", { name: "Open file" }));
    viewer = await screen.findByRole("dialog", { name: "Media viewer" });
    fireEvent.click(within(viewer).getByRole("button", { name: "Message actions" }));
    fireEvent.click(within(viewer).getByRole("menuitem", { name: "Remove" }));

    await waitFor(() => {
      expect(redactMessage).toHaveBeenCalledWith("!room:example.invalid", "$ready-image");
      expect(screen.queryByRole("dialog", { name: "Media viewer" })).toBeNull();
    });
  });

  it("requests visible sender avatar thumbnails that are not yet downloaded", async () => {
    let emit: (payload: CoreEventPayload) => void = () => undefined;
    const releaseAvatarDemand = vi.fn();
    const requestAvatarThumbnail = vi.fn(async () => releaseAvatarDemand);
    const transport = baseTransport({
      listenCoreEvents(nextListener) {
        emit = nextListener;
        return () => undefined;
      },
      downloadAvatarThumbnail: vi.fn(async () => undefined)
    });

    const view = render(
      <TimelineView
        timelineKey={KEY}
        roomId="!room:example.invalid"
        transport={transport}
        onReply={vi.fn()}
        enableAvatarThumbnailDownloads={true}
        onRequestAvatarThumbnail={requestAvatarThumbnail}
      />
    );

    emit({
      kind: "Timeline",
      event: {
        InitialItems: {
          request_id: null,
          key: KEY,
          generation: 1,
          items: [
            {
              ...message("$avatar", "Avatar row"),
              sender_avatar: {
                mxc_uri: "mxc://matrix.org/avatar",
                thumbnail: { kind: "notRequested" }
              }
            }
          ]
        }
      }
    });

    await triggerFirstAvatarObserver();
    await waitFor(() => {
      expect(requestAvatarThumbnail).toHaveBeenCalledWith("mxc://matrix.org/avatar");
    });
    expect(requestAvatarThumbnail).toHaveBeenCalledTimes(1);
    view.unmount();
    await waitFor(() => expect(releaseAvatarDemand).toHaveBeenCalledTimes(1));
  });

  it("requests only avatars whose rows intersect the viewport", async () => {
    let emit: (payload: CoreEventPayload) => void = () => undefined;
    const mountedWhenRequested: string[] = [];
    const downloadAvatarThumbnail = vi.fn(async (mxcUri: string) => {
      void mxcUri;
      for (const node of document.querySelectorAll<HTMLElement>("[data-event-id]")) {
        mountedWhenRequested.push(node.dataset["eventId"] ?? "");
      }
    });
    const transport = baseTransport({
      listenCoreEvents(nextListener) {
        emit = nextListener;
        return () => undefined;
      },
      downloadAvatarThumbnail
    });
    const items = Array.from({ length: 40 }, (_, index) => ({
      ...message(`$avatar-window-${index}`, `Avatar row ${index}`),
      sender_avatar: {
        mxc_uri: `mxc://matrix.org/avatar-window-${index}`,
        thumbnail: { kind: "notRequested" as const }
      }
    }));
    // Real row geometry, so the mounted window covers the rows whose avatars
    // can be requested; jsdom reports zero heights otherwise.
    const rects: Record<string, { top: number; height: number }> = {};
    for (let index = 0; index < items.length; index += 1) {
      rects[`$avatar-window-${index}`] = { top: index * 72, height: 72 };
    }
    const scrollContainerRef: { current: HTMLElement | null } = { current: null };
    mockTimelineRects(rects, { top: 0, height: 600 }, scrollContainerRef);

    render(
      <TimelineView
        timelineKey={KEY}
        roomId="!room:example.invalid"
        transport={transport}
        onReply={vi.fn()}
        enableAvatarThumbnailDownloads={true}
        onRequestAvatarThumbnail={downloadAvatarThumbnail}
      />
    );

    emit({
      kind: "Timeline",
      event: {
        InitialItems: {
          request_id: null,
          key: KEY,
          generation: 1,
          items
        }
      }
    });

    const timeline = await screen.findByTestId("timeline-view");
    scrollContainerRef.current = timeline;
    Object.defineProperty(timeline, "clientHeight", { value: 600, configurable: true });
    Object.defineProperty(timeline, "scrollHeight", {
      value: items.length * 72,
      configurable: true
    });
    await triggerFirstAvatarObserver();
    await waitFor(() => {
      expect(downloadAvatarThumbnail).toHaveBeenCalledTimes(1);
    });
    // Only mounted rows are asked for: the room opens at the live edge, so the
    // first row of 40 is a screen or more above the mounted window.
    const requested = String(downloadAvatarThumbnail.mock.calls[0]?.[0] ?? "");
    expect(mountedWhenRequested).toContain(`$avatar-window-${requested.split("-").at(-1)}`);
    expect(mountedWhenRequested).not.toContain("$avatar-window-0");
  });

  it("ignores a late intersection after a row releases its avatar", () => {
    const request = vi.fn();
    const props = { className: "avatar", fallback: "A", onRequestAvatarThumbnail: request };
    const avatar = { mxc_uri: "mxc://example.invalid/a", thumbnail: { kind: "notRequested" as const } };
    const view = render(<EntityAvatar {...props} avatar={avatar} />);
    const observer = MockIntersectionObserver.instances[0]!;
    view.rerender(<EntityAvatar {...props} avatar={null} />);
    observer.trigger();
    expect(request).not.toHaveBeenCalled();
  });

  it("requests profile avatar thumbnails when the timeline item has no sender avatar", async () => {
    let emit: (payload: CoreEventPayload) => void = () => undefined;
    const downloadAvatarThumbnail = vi.fn(async () => undefined);
    const transport = baseTransport({
      listenCoreEvents(nextListener) {
        emit = nextListener;
        return () => undefined;
      },
      downloadAvatarThumbnail
    });

    render(
      <TimelineView
        timelineKey={KEY}
        roomId="!room:example.invalid"
        transport={transport}
        profileUsers={{
          "@bob:example.invalid": {
            user_id: "@bob:example.invalid",
            display_name: "Bob",
            display_label: "Bob",
            original_display_label: "Bob",
            mention_search_terms: ["bob"],
            avatar: {
              mxc_uri: "mxc://matrix.org/profile-avatar",
              thumbnail: { kind: "notRequested" }
            }
          }
        }}
        onReply={vi.fn()}
        enableAvatarThumbnailDownloads={true}
        onRequestAvatarThumbnail={downloadAvatarThumbnail}
      />
    );

    emit({
      kind: "Timeline",
      event: {
        InitialItems: {
          request_id: null,
          key: KEY,
          generation: 1,
          items: [message("$profile-avatar", "Profile avatar row")]
        }
      }
    });

    await triggerFirstAvatarObserver();
    await waitFor(() => {
      expect(downloadAvatarThumbnail).toHaveBeenCalledWith("mxc://matrix.org/profile-avatar");
    });
    expect(downloadAvatarThumbnail).toHaveBeenCalledTimes(1);
  });

  it("does NOT call downloadAvatarThumbnail when enableAvatarThumbnailDownloads is explicitly false (kill-switch)", async () => {
    let emit: (payload: CoreEventPayload) => void = () => undefined;
    const downloadAvatarThumbnail = vi.fn(async () => undefined);
    const transport = baseTransport({
      listenCoreEvents(nextListener) {
        emit = nextListener;
        return () => undefined;
      },
      downloadAvatarThumbnail
    });

    // Explicitly disable via the kill-switch prop (#116 Stage F1a: default is now ON).
    render(
      <TimelineView
        timelineKey={KEY}
        roomId="!room:example.invalid"
        transport={transport}
        onReply={vi.fn()}
        enableAvatarThumbnailDownloads={false}
        onRequestAvatarThumbnail={downloadAvatarThumbnail}
      />
    );

    emit({
      kind: "Timeline",
      event: {
        InitialItems: {
          request_id: null,
          key: KEY,
          generation: 1,
          items: [
            {
              ...message("$avatar-gated", "Avatar row (kill-switch off)"),
              sender_avatar: {
                mxc_uri: "mxc://matrix.org/avatar-gated",
                thumbnail: { kind: "notRequested" }
              }
            }
          ]
        }
      }
    });

    // Give React time to flush any effects that might fire.
    await new Promise((resolve) => setTimeout(resolve, 50));
    expect(downloadAvatarThumbnail).not.toHaveBeenCalled();
  });

  it("ignores avatar thumbnail events that are not relevant to the mounted timeline", async () => {
    let emit: (payload: CoreEventPayload) => void = () => undefined;
    const onDiagnosticLogEntry = vi.fn();
    const onDiagnosticsChange = vi.fn();
    const transport = baseTransport({
      listenCoreEvents(nextListener) {
        emit = nextListener;
        return () => undefined;
      }
    });

    render(
      <TimelineView
        timelineKey={KEY}
        roomId="!room:example.invalid"
        transport={transport}
        onDiagnosticsChange={onDiagnosticsChange}
        onDiagnosticLogEntry={onDiagnosticLogEntry}
        onReply={vi.fn()}
      />
    );

    emit({
      kind: "Timeline",
      event: {
        InitialItems: {
          request_id: null,
          key: KEY,
          generation: 1,
          items: [
            {
              ...message("$avatar-relevant", "Avatar row"),
              sender_avatar: {
                mxc_uri: "mxc://matrix.org/relevant-avatar",
                thumbnail: { kind: "notRequested" }
              }
            }
          ]
        }
      }
    });
    await waitFor(() =>
      expect(onDiagnosticsChange).toHaveBeenCalledWith(
        expect.objectContaining({
          avatarMxcItems: 1,
          avatarPendingItems: 1,
          visibleItems: 1
        })
      )
    );
    onDiagnosticLogEntry.mockClear();
    onDiagnosticsChange.mockClear();

    emit({
      kind: "Account",
      event: {
        AvatarThumbnailDownloaded: {
          request_id: { connection_id: 1, sequence: 2 },
          mxc_uri: "mxc://matrix.org/unrelated-avatar",
          thumbnail: {
            kind: "ready",
            source_ref: AVATAR_DATA_URL_B,
            width: null,
            height: null,
            mime_type: null
          }
        }
      }
    });

    await new Promise((resolve) => window.setTimeout(resolve, 0));
    expect(onDiagnosticLogEntry).not.toHaveBeenCalledWith(
      expect.objectContaining({
        source: "timeline.avatar",
        message: "avatar thumbnail ready"
      })
    );
    expect(onDiagnosticsChange).not.toHaveBeenCalled();
    expect(document.querySelector(".message .avatar img")).toBeNull();
  });

  it("falls back to sender initials when a downloaded sender avatar image is broken", async () => {
    let emit: (payload: CoreEventPayload) => void = () => undefined;
    const transport = baseTransport({
      listenCoreEvents(nextListener) {
        emit = nextListener;
        return () => undefined;
      }
    });

    render(
      <TimelineView
        timelineKey={KEY}
        roomId="!room:example.invalid"
        transport={transport}
        onReply={vi.fn()}
      />
    );

    emit({
      kind: "Timeline",
      event: {
        InitialItems: {
          request_id: null,
          key: KEY,
          generation: 1,
          items: [
            {
              ...message("$avatar-broken", "Avatar row"),
              sender_label: "Ken Inayoshi",
              sender_avatar: {
                mxc_uri: "mxc://matrix.org/avatar-broken",
                thumbnail: {
                  kind: "ready",
                  source_ref: "asset://missing-avatar.bin",
                  width: null,
                  height: null,
                  mime_type: null
                }
              }
            }
          ]
        }
      }
    });

    const image = await waitFor(() => {
      const element = document.querySelector<HTMLImageElement>(".message .avatar img");
      expect(element?.getAttribute("src")).toBe("asset://missing-avatar.bin");
      return element!;
    });
    fireEvent.error(image);

    expect(document.querySelector(".message .avatar img")).toBeNull();
    expect(document.querySelector(".message .avatar")?.textContent).toBe("K");
  });

  it("retries a transiently broken sender avatar image URL", async () => {
    vi.useFakeTimers();
    let emit: (payload: CoreEventPayload) => void = () => undefined;
    const transport = baseTransport({
      listenCoreEvents(nextListener) {
        emit = nextListener;
        return () => undefined;
      }
    });

    render(
      <TimelineView
        timelineKey={KEY}
        roomId="!room:example.invalid"
        transport={transport}
        onReply={vi.fn()}
      />
    );

    act(() => {
      emit({
        kind: "Timeline",
        event: {
          InitialItems: {
            request_id: null,
            key: KEY,
            generation: 1,
            items: [
              {
                ...message("$avatar-retry-render", "Avatar row"),
                sender_label: "Ken Inayoshi",
                sender_avatar: {
                  mxc_uri: "mxc://matrix.org/avatar-retry-render",
                  thumbnail: {
                    kind: "ready",
                    source_ref: "asset://transient-avatar.bin",
                    width: null,
                    height: null,
                    mime_type: null
                  }
                }
              }
            ]
          }
        }
      });
    });

    const image = document.querySelector<HTMLImageElement>(".message .avatar img");
    expect(image).not.toBeNull();
    expect(image?.getAttribute("src")).toBe("asset://transient-avatar.bin");
    fireEvent.error(image!);
    expect(document.querySelector(".message .avatar img")).toBeNull();

    act(() => {
      vi.advanceTimersByTime(10_000);
    });

    expect(document.querySelector<HTMLImageElement>(".message .avatar img")?.getAttribute("src")).toBe(
      "asset://transient-avatar.bin"
    );
  });

  it("renders link preview cards as clickable anchors", async () => {
    let emit: (payload: CoreEventPayload) => void = () => undefined;
    const hideLinkPreview = vi.fn(async () => undefined);
    const transport = baseTransport({
      listenCoreEvents(nextListener) {
        emit = nextListener;
        return () => undefined;
      },
      hideLinkPreview
    });
    const item: TimelineItem = {
      ...message("$preview:example.invalid", "look at this"),
      link_previews: [
        {
          url: "https://example.com/article",
          title: "An article",
          state: "ready"
        }
      ]
    };

    render(
      <TimelineView
        timelineKey={KEY}
        roomId="!room:example.invalid"
        transport={transport}
        onReply={vi.fn()}
      />
    );

    emit({
      kind: "Timeline",
      event: {
        InitialItems: {
          request_id: null,
          key: KEY,
          generation: 1,
          items: [item]
        }
      }
    });

    const card = await screen.findByRole("link", { name: /An article/ });
    expect(card.getAttribute("href")).toBe("https://example.com/article");
    fireEvent.click(card);
    await waitFor(() => {
      expect(openExternalHttpUrl).toHaveBeenCalledWith("https://example.com/article");
    });

    const hide = screen.getByRole("button", { name: "Hide preview" });
    fireEvent.click(hide);
    await waitFor(() => {
      expect(hideLinkPreview).toHaveBeenCalledWith("!room:example.invalid", "$preview:example.invalid");
    });
  });

  it("emits private-data-free diagnostics when viewport pending link previews load", async () => {
    let emit: (payload: CoreEventPayload) => void = () => undefined;
    const loadLinkPreviews = vi.fn(async (_roomId: string, _eventId: string) => undefined);
    const onDiagnosticLogEntry = vi.fn();
    const transport = baseTransport({
      listenCoreEvents(nextListener) {
        emit = nextListener;
        return () => undefined;
      },
      loadLinkPreviews
    });
    const item: TimelineItem = {
      ...message("$pending-preview:example.invalid", "look at https://secret.example/article"),
      link_previews: [
        {
          url: "https://secret.example/article",
          state: "pending"
        }
      ]
    };

    render(
      <TimelineView
        timelineKey={KEY}
        roomId="!room:example.invalid"
        transport={transport}
        onReply={vi.fn()}
        onDiagnosticLogEntry={onDiagnosticLogEntry}
      />
    );

    emit({
      kind: "Timeline",
      event: {
        InitialItems: {
          request_id: null,
          key: KEY,
          generation: 1,
          items: [item]
        }
      }
    });

    await waitFor(() => {
      expect(loadLinkPreviews).toHaveBeenCalledWith(
        "!room:example.invalid",
        "$pending-preview:example.invalid"
      );
      expect(onDiagnosticLogEntry).toHaveBeenCalledWith(
        expect.objectContaining({
          source: "timeline.preview",
          message: "kind=room stage=request trigger=viewport_pending pending=1"
        })
      );
    });

    emit({
      kind: "Timeline",
      event: {
        ItemsUpdated: {
          key: KEY,
          generation: 1,
          batch_id: 1,
          diffs: [
            {
              Set: {
                index: 0,
                item: {
                  ...item,
                  link_previews: [
                    {
                      url: "https://secret.example/article",
                      title: "Loaded",
                      state: "ready"
                    }
                  ]
                }
              }
            }
          ]
        }
      }
    });

    await waitFor(() => {
      expect(onDiagnosticLogEntry).toHaveBeenCalledWith(
        expect.objectContaining({
          source: "timeline.preview",
          message: "kind=room stage=update items=1 pending=0 loading=0 ready=1 failed=0"
        })
      );
    });

    const diagnosticText = onDiagnosticLogEntry.mock.calls
      .map(([entry]) => `${entry.source} ${entry.message}`)
      .join("\n");
    expect(diagnosticText).not.toContain("$pending-preview");
    expect(diagnosticText).not.toContain("secret.example");
  });

  it("limits initial link preview requests to the current viewport window", async () => {
    let emit: (payload: CoreEventPayload) => void = () => undefined;
    const loadLinkPreviews = vi.fn(async (_roomId: string, _eventId: string) => undefined);
    const transport = baseTransport({
      listenCoreEvents(nextListener) {
        emit = nextListener;
        return () => undefined;
      },
      loadLinkPreviews
    });
    const items = Array.from({ length: 40 }, (_, index) => ({
      ...message(`$preview-window-${index}`, `Preview row ${index}`),
      link_previews: [
        {
          url: `https://example.invalid/preview-window-${index}`,
          state: "pending" as const
        }
      ]
    }));
    // Real row geometry, so the mounted window and the preview request window
    // agree; jsdom reports zero heights otherwise.
    const rects: Record<string, { top: number; height: number }> = {};
    for (let index = 0; index < items.length; index += 1) {
      rects[`$preview-window-${index}`] = { top: index * 72, height: 72 };
    }
    const scrollContainerRef: { current: HTMLElement | null } = { current: null };
    mockTimelineRects(rects, { top: 0, height: 600 }, scrollContainerRef);

    render(
      <TimelineView
        timelineKey={KEY}
        roomId="!room:example.invalid"
        transport={transport}
        onReply={vi.fn()}
      />
    );

    emit({
      kind: "Timeline",
      event: {
        InitialItems: {
          request_id: null,
          key: KEY,
          generation: 1,
          items
        }
      }
    });

    const timeline = await screen.findByTestId("timeline-view");
    scrollContainerRef.current = timeline;
    Object.defineProperty(timeline, "clientHeight", { value: 600, configurable: true });
    Object.defineProperty(timeline, "scrollHeight", {
      value: items.length * 72,
      configurable: true
    });
    await waitFor(() => {
      expect(loadLinkPreviews).toHaveBeenCalled();
    });
    // Requests follow the mounted window, not every resident row: the room
    // opens at the live edge, so the first row is never in the request range.
    const requestedEventIds = loadLinkPreviews.mock.calls.map(([, eventId]) =>
      String(eventId)
    );
    const mountedEventIds = new Set(
      Array.from(timeline.querySelectorAll<HTMLElement>("[data-event-id]")).map(
        (node) => node.dataset["eventId"]
      )
    );
    for (const eventId of requestedEventIds) {
      expect(mountedEventIds).toContain(eventId);
    }
    expect(requestedEventIds).not.toContain("$preview-window-0");
    expect(requestedEventIds.length).toBeLessThanOrEqual(Math.ceil(600 / 72));
  });
});

describe("#2605 stage-0 compatibility reproduction", () => {
  it("no-port transport still issues legacy automatic requests for inline media and quotes", async () => {
    let emit: (payload: CoreEventPayload) => void = () => undefined;
    const downloadMedia = vi.fn(async () => undefined);
    const requestReplyQuoteThumbnail = vi.fn(async () => undefined);
    const transport = baseTransport({
      downloadMedia,
      requestReplyQuoteThumbnail,
      listenCoreEvents(nextListener) {
        emit = nextListener;
        return () => undefined;
      }
    });
    const quoted = {
      event_id: "$legacy-quote-target:example.invalid",
      sender: "@bob:example.invalid",
      sender_label: "Bob",
      body_preview: null,
      media: {
        kind: "image" as const,
        animated: false,
        width: 640,
        height: 480,
        has_thumbnail_source: true,
        source_revision: 7
      },
      permalink: null,
      can_open: true,
      state: "ready" as const
    };
    render(
      <TimelineView
        timelineKey={KEY}
        roomId="!room:example.invalid"
        transport={transport}
        onReply={vi.fn()}
      />
    );
    act(() => {
      emit({
        kind: "Timeline",
        event: {
          InitialItems: {
            request_id: null,
            key: KEY,
            generation: 1,
            items: [
              imageMessage("$legacy-inline", false),
              { ...message("$legacy-quote-row", "reply"), reply_quote: quoted }
            ]
          }
        }
      });
    });

    await waitFor(() => {
      expect(downloadMedia).toHaveBeenCalledWith(
        "!room:example.invalid",
        "$legacy-inline"
      );
      expect(requestReplyQuoteThumbnail).toHaveBeenCalledWith(
        "!room:example.invalid",
        "$legacy-quote-target:example.invalid",
        KEY
      );
    });
  });
});
