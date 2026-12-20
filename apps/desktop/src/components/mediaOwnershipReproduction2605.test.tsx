// @vitest-environment jsdom

// Stage-0 reproductions for shinaoka/koushi-matrix#2605.
//
// Each test characterizes current main at 31420555f for one row of the issue's
// "Investigation" table. They are expected to pass now and be flipped or
// retired by the corresponding A/B stage.

import { act, cleanup, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { useAppStore } from "../domain/appStore";
import type {
  CoreEventPayload,
  ReplyQuote,
  TimelineItem,
  TimelineRemoteGif
} from "../domain/coreEvents";
import {
  displaySourceRevision,
  type ReplaceDisplayDemand
} from "../domain/displayDemand";
import type {
  TimelineMediaDownloadState,
  TimelineMediaGalleryItem
} from "../domain/types";
import { MAX_INLINE_ANIMATED_GIF_BYTES } from "./AnimatedGifImage";
import { CustomEmojiImage, ImagePacksRuntimeContext } from "./CustomEmojiImage";
import { RoomMediaGallery } from "./mediaLists";
import { MediaViewer, mediaViewerEntryFromGallery } from "./mediaViewer";
import {
  renderableThumbnailSourceUrl
} from "../backend/linkMediaRuntime";
import { GifPickerRuntimeContext } from "./GifPickerRuntimeContext";
import { TimelineRemoteGifCard } from "./timeline/TimelineRemoteGifCard";
import { collectDisplaySlots } from "./timeline/displayDemandSlots";
import { fakePort } from "./timeline/fakeDisplayDemandPort.testSupport";
import {
  TimelineView,
  clearTimelineViewportSessionMemoryForTests
} from "./TimelineView";
import {
  KEY,
  baseTransport,
  imageMessage,
  message,
  mockTimelineRects
} from "./timelineViewTestSupport";

afterEach(() => {
  cleanup();
  clearTimelineViewportSessionMemoryForTests();
  useAppStore.setState({ snapshot: null, stateGeneration: 0 });
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

const PROVIDER_GIF: TimelineRemoteGif = {
  url: "https://provider.example.invalid/repro.gif",
  provider: "giphy",
  standalone: false
};
const GIF_SOURCE_REF = "gif-remote/0123456789abcdef";
const GIF_READY = {
  kind: "ready" as const,
  source_ref: GIF_SOURCE_REF,
  width: 320,
  height: 240,
  byte_count: 4096
};
const GIF_ANIMATED_URL = renderableThumbnailSourceUrl(GIF_SOURCE_REF);
const EMOJI_MXC = "mxc://example.invalid/repro-emoji";
const EMOJI_SOURCE_REF = "data:image/png;base64,RU1PSkk=";
const EMOJI_READY = {
  kind: "ready" as const,
  source_ref: EMOJI_SOURCE_REF,
  width: 16,
  height: 16,
  mime_type: "image/png"
};

function gifRuntime(fetchRemoteGifMedia: (url: string) => Promise<void>) {
  return {
    setGifProviderApiKey: async () => undefined,
    clearGifProviderApiKey: async () => undefined,
    queryGifPicker: async () => undefined,
    fetchRemoteGifMedia,
    resetGifPickerSearch: async () => undefined
  };
}

/** A store snapshot with only the media caches the row's media read. */
function warmSnapshot(warm: { gif: boolean; emoji: boolean }) {
  return {
    state: {
      domain: {
        gif_picker: {
          media_cache: warm.gif ? { [PROVIDER_GIF.url]: GIF_READY } : {}
        },
        image_packs: {
          thumbnails: warm.emoji ? { [EMOJI_MXC]: EMOJI_READY } : {}
        }
      }
    }
  };
}

/**
 * A controllable IntersectionObserver: every observer instance reports the
 * given intersection for each element it observes (the timeline's own
 * observers included), as a browser would after a layout pass.
 */
function installIntersectionObserver() {
  const instances: Array<{
    callback: IntersectionObserverCallback;
    targets: Element[];
    self: IntersectionObserver;
  }> = [];
  class ControlledIntersectionObserver {
    private readonly record: (typeof instances)[number];
    constructor(callback: IntersectionObserverCallback) {
      this.record = {
        callback,
        targets: [],
        self: this as unknown as IntersectionObserver
      };
      instances.push(this.record);
    }
    observe(target: Element) {
      this.record.targets.push(target);
    }
    unobserve(target: Element) {
      this.record.targets = this.record.targets.filter((t) => t !== target);
    }
    disconnect() {
      this.record.targets = [];
    }
    takeRecords(): IntersectionObserverEntry[] {
      return [];
    }
  }
  vi.stubGlobal("IntersectionObserver", ControlledIntersectionObserver);
  return {
    report(isIntersecting: boolean, filter: (target: Element) => boolean = () => true) {
      for (const instance of instances) {
        const targets = instance.targets.filter(filter);
        if (targets.length === 0) continue;
        instance.callback(
          targets.map((target) => ({ isIntersecting, target }) as IntersectionObserverEntry),
          instance.self
        );
      }
    }
  };
}

const customEmojiAlt = ":emoji:";

function imageQuote(eventId: string): ReplyQuote {
  return {
    event_id: eventId,
    sender: "@alice:example.invalid",
    sender_label: "Alice",
    body_preview: null,
    media: {
      kind: "image",
      animated: false,
      width: 640,
      height: 480,
      has_thumbnail_source: true,
      source_revision: 7
    },
    permalink: null,
    can_open: true,
    state: "ready"
  };
}

function galleryItem(eventId: string, index: number): TimelineMediaGalleryItem {
  return {
    event_id: eventId,
    room_id: "!room:example.invalid",
    sender: "@alice:example.invalid",
    timestamp_ms: 1_800_000_000_000 + index,
    media: {
      kind: "Image",
      filename: `${index}.png`,
      source: {
        mxc_uri: `mxc://example.invalid/${index}`,
        encrypted: false,
        encryption_version: null
      },
      mimetype: "image/png",
      size: 2048,
      width: 320,
      height: 200,
      thumbnail: null
    }
  };
}

describe("#2605 stage-0 investigation reproductions", () => {
  it("Existing ownership: collectDisplaySlots covers inline/file/quote/avatar/receipt/link but not provider GIFs", () => {
    const item: TimelineItem = {
      ...imageMessage("$row:example.invalid"),
      sender_avatar: {
        mxc_uri: "mxc://example.invalid/avatar",
        thumbnail: { kind: "notRequested" }
      },
      reply_quote: imageQuote("$quoted:example.invalid"),
      remote_gifs: [
        {
          url: "https://provider.example.invalid/repro.gif",
          provider: "giphy",
          standalone: true
        }
      ],
      link_previews: [
        {
          url: "https://example.invalid/article",
          title: "Article",
          image: {
            source: { mxc_uri: "mxc://example.invalid/link-image" }
          } as never,
          state: "ready"
        }
      ]
    };

    const slots = collectDisplaySlots(
      [{ item }],
      imageQuote("$composer-quoted:example.invalid"),
      true,
      {},
      {
        "$row:example.invalid": {
          total_count: 1,
          overflow_count: 0,
          readers: [
            {
              user_id: "@reader:example.invalid",
              display_name: "Reader",
              original_display_label: "Reader",
              timestamp_ms: null,
              avatar: {
                mxc_uri: "mxc://example.invalid/receipt-avatar",
                thumbnail: { kind: "notRequested" }
              }
            }
          ],
          has_more: false
        } as never
      }
    );

    expect(slots.map((slot) => `${slot.purpose}:${slot.slot}`)).toEqual([
      "quoteThumbnail:composer",
      "quoteThumbnail:quote",
      "inlineMedia:inline",
      "avatar:avatar",
      "receiptImage:receipt:0",
      "linkPreview:link:0",
      "providerGif:gif:0"
    ]);
    expect(
      slots.some((slot) => slot.slot === "inline" && slot.sourceEventId === "$row:example.invalid")
    ).toBe(true);
    expect(
      slots.filter((slot) => slot.purpose === "providerGif"),
      "stage B: the row's provider GIF yields a display-demand slot"
    ).toHaveLength(1);
  });

  it("Provider GIFs: in display-demand mode the card issues zero picker requests and renders only from granted displayState", () => {
    const fetchRemoteGifMedia = vi.fn(async () => undefined);
    const { rerender } = render(
      <GifPickerRuntimeContext.Provider value={gifRuntime(fetchRemoteGifMedia)}>
        <TimelineRemoteGifCard gif={PROVIDER_GIF} displayControlled displayActive />
      </GifPickerRuntimeContext.Provider>
    );

    expect(fetchRemoteGifMedia).not.toHaveBeenCalled();
    expect(document.querySelector("img.timeline-remote-gif-image")).toBeNull();

    // Positive control: granted Ready displayState renders the image when active,
    // and detaches immediately (zero animated or still source) when displayActive flips false.
    rerender(
      <GifPickerRuntimeContext.Provider value={gifRuntime(fetchRemoteGifMedia)}>
        <TimelineRemoteGifCard
          gif={PROVIDER_GIF}
          displayControlled
          displayActive
          displayState={{
            kind: "ready",
            source_ref: GIF_SOURCE_REF,
            width: 320,
            height: 240,
            mime_type: "image/gif"
          }}
        />
      </GifPickerRuntimeContext.Provider>
    );
    expect(document.querySelector("img.timeline-remote-gif-image")).not.toBeNull();

    rerender(
      <GifPickerRuntimeContext.Provider value={gifRuntime(fetchRemoteGifMedia)}>
        <TimelineRemoteGifCard
          gif={PROVIDER_GIF}
          displayControlled
          displayActive={false}
          displayState={{
            kind: "ready",
            source_ref: GIF_SOURCE_REF,
            width: 320,
            height: 240,
            mime_type: "image/gif"
          }}
        />
      </GifPickerRuntimeContext.Provider>
    );
    expect(document.querySelector("img.timeline-remote-gif-image")).toBeNull();
    expect(fetchRemoteGifMedia).not.toHaveBeenCalled();
  });

  it("Provider GIFs: a Ready card detaches both animated and still sources when displayActive is false", () => {
    const observers = installIntersectionObserver();
    useAppStore.setState({
      snapshot: warmSnapshot({ gif: true, emoji: false }) as never,
      stateGeneration: 1
    });
    const { rerender } = render(
      <GifPickerRuntimeContext.Provider value={gifRuntime(vi.fn(async () => undefined))}>
        <TimelineRemoteGifCard
          gif={PROVIDER_GIF}
          displayControlled
          displayActive
          displayState={{
            kind: "ready",
            source_ref: GIF_SOURCE_REF,
            width: 320,
            height: 240,
            mime_type: "image/gif"
          }}
        />
      </GifPickerRuntimeContext.Provider>
    );
    const image = () =>
      document.querySelector<HTMLImageElement>("img.timeline-remote-gif-image");
    expect(GIF_READY.byte_count).toBeLessThan(MAX_INLINE_ANIMATED_GIF_BYTES);
    act(() => observers.report(true));
    expect(image()?.getAttribute("data-gif-playback")).toBe("animated");
    expect(image()?.getAttribute("src")).toBe(GIF_ANIMATED_URL);

    // First committed visible exit detaches both animated and still sources immediately.
    rerender(
      <GifPickerRuntimeContext.Provider value={gifRuntime(vi.fn(async () => undefined))}>
        <TimelineRemoteGifCard
          gif={PROVIDER_GIF}
          displayControlled
          displayActive={false}
          displayState={{
            kind: "ready",
            source_ref: GIF_SOURCE_REF,
            width: 320,
            height: 240,
            mime_type: "image/gif"
          }}
        />
      </GifPickerRuntimeContext.Provider>
    );
    expect(image(), "stage B: detached card keeps zero animated or still <img> source").toBeNull();
    expect(document.querySelector(".timeline-remote-gif-frame")).not.toBeNull();
  });

  it("Custom emoji: passive row instances never call requestThumbnail or read picker cache, and render only when granted Ready", () => {
    const requestThumbnail = vi.fn();
    useAppStore.setState({
      snapshot: warmSnapshot({ gif: false, emoji: true }) as never,
      stateGeneration: 1
    });
    const { rerender } = render(
      <ImagePacksRuntimeContext.Provider value={{ requestThumbnail }}>
        <CustomEmojiImage
          mxcUri={EMOJI_MXC}
          alt={customEmojiAlt}
          className="custom-emoji-inline"
          passive
          dataMxEmoticon
        />
      </ImagePacksRuntimeContext.Provider>
    );
    expect(requestThumbnail).not.toHaveBeenCalled();
    expect(document.querySelector("img")).toBeNull();

    // Positive control: granted Ready override renders <img>.
    rerender(
      <ImagePacksRuntimeContext.Provider value={{ requestThumbnail }}>
        <CustomEmojiImage
          mxcUri={EMOJI_MXC}
          alt={customEmojiAlt}
          className="custom-emoji-inline"
          passive
          dataMxEmoticon
          thumbnailOverride={{
            kind: "ready",
            source_ref: "data:image/png;base64,AAAA",
            width: 16,
            height: 16,
            mime_type: "image/png"
          }}
        />
      </ImagePacksRuntimeContext.Provider>
    );
    const img = screen.getByRole("img", { name: ":emoji:" });
    expect(img.tagName).toBe("IMG");
    expect(img.getAttribute("src")).toBe("data:image/png;base64,AAAA");
    expect(requestThumbnail).not.toHaveBeenCalled();
  });

  it("Gallery and originals: RoomMediaGallery attaches previews only to tiles intersecting its clipped viewport", () => {
    const items = [0, 1, 2].map((index) =>
      galleryItem(`$gallery-${index}:example.invalid`, index)
    );
    const mediaDownloads = Object.fromEntries(
      items.map((item, index) => [
        item.event_id,
        {
          kind: "ready" as const,
          source_ref: `data:image/png;base64,${index}`,
          width: 320,
          height: 200,
          mime_type: "image/png"
        }
      ])
    );
    // 1. Missing/zero-height viewport attaches ZERO previews.
    const { unmount } = render(
      <RoomMediaGallery
        items={items}
        mediaDownloads={mediaDownloads}
        onOpenItem={() => undefined}
      />
    );
    expect(document.querySelectorAll("img.room-media-gallery-preview")).toHaveLength(0);
    unmount();

    // 2. Clipped viewport (height 200) where only tile 0 intersects: attaches ONLY tile 0.
    const rectSpy = vi
      .spyOn(HTMLElement.prototype, "getBoundingClientRect")
      .mockImplementation(function (this: HTMLElement) {
        if (this.classList.contains("room-media-gallery")) {
          return { x: 0, y: 0, top: 0, left: 0, bottom: 200, right: 300, width: 300, height: 200, toJSON: () => ({}) };
        }
        const id = this.dataset.galleryEventId;
        const idx = items.findIndex((i) => i.event_id === id);
        const top = idx >= 0 ? idx * 250 : 0;
        return { x: 0, y: top, top, left: 0, bottom: top + 180, right: 300, width: 300, height: 180, toJSON: () => ({}) };
      });
    render(
      <RoomMediaGallery
        items={items}
        mediaDownloads={mediaDownloads}
        onOpenItem={() => undefined}
      />
    );
    const images = Array.from(
      document.querySelectorAll<HTMLImageElement>("img.room-media-gallery-preview")
    );
    expect(images).toHaveLength(1);
    expect(images[0]?.getAttribute("src")).toBe("data:image/png;base64,0");
    rectSpy.mockRestore();
  });

  it("Gallery and originals: the viewer requests zero adjacent originals (stage-0 frozen prefetch = 0)", () => {
    const items = [0, 1, 2].map((index) =>
      galleryItem(`$viewer-${index}:example.invalid`, index)
    );
    const entries = items.map((item) => mediaViewerEntryFromGallery(item));
    const mediaDownloads = {
      "$viewer-1:example.invalid": {
        kind: "ready" as const,
        source_ref: "data:image/png;base64,1",
        width: 320,
        height: 200,
        mime_type: "image/png"
      }
    };
    const onRequestDownload = vi.fn();
    render(
      <MediaViewer
        index={1}
        items={entries}
        mediaDownloads={mediaDownloads}
        onClose={vi.fn()}
        onSelectIndex={vi.fn()}
        onRequestDownload={onRequestDownload}
      />
    );
    // Stage 0 policy: adjacent-image prefetch = 0. Neither neighbour is requested.
    expect(onRequestDownload.mock.calls).toEqual([]);
  });

  it("Gallery and originals: failed selected image retries at most once per selection interval and never prefetches neighbours", () => {
    const items = [0, 1, 2].map((index) =>
      galleryItem(`$retry-${index}:example.invalid`, index)
    );
    const entries = items.map((item) => mediaViewerEntryFromGallery(item));
    const mediaDownloads: Record<string, TimelineMediaDownloadState> = {
      "$retry-1:example.invalid": { kind: "failed", failure_kind: "network" },
      "$retry-0:example.invalid": { kind: "failed", failure_kind: "network" },
      "$retry-2:example.invalid": { kind: "failed", failure_kind: "network" }
    };
    const onRequestDownload = vi.fn();
    const viewer = (downloads: Record<string, TimelineMediaDownloadState>, index = 1) => (
      <MediaViewer
        index={index}
        items={entries}
        mediaDownloads={downloads}
        onClose={vi.fn()}
        onSelectIndex={vi.fn()}
        onRequestDownload={onRequestDownload}
      />
    );
    const { rerender } = render(viewer(mediaDownloads, 1));
    // Only the selected image is retried once; neighbours are never requested.
    expect(onRequestDownload.mock.calls).toEqual([["$retry-1:example.invalid"]]);
    rerender(viewer({ ...mediaDownloads }, 1));
    rerender(viewer({ ...mediaDownloads }, 1));
    expect(onRequestDownload.mock.calls).toEqual([["$retry-1:example.invalid"]]);
    // Selecting another failed image gives it its own single retry interval (no session-wide set).
    rerender(viewer({ ...mediaDownloads }, 2));
    expect(onRequestDownload.mock.calls).toEqual([
      ["$retry-1:example.invalid"],
      ["$retry-2:example.invalid"]
    ]);
  });

});

// ---------------------------------------------------------------------------
// Primary stage-0 reproduction (#2605): one mounted overscan row holding a
// provider GIF, two identical inline custom emoji, a quoted custom emoji and a
// custom-emoji reaction, seeded cold and warm as two cases. The display-demand
// replace acknowledgement is held throughout. The row is scrolled out of the
// measured viewport without unmounting (it stays in the overscan) and back in.
// Three ledgers are recorded separately: network/cache requests (the
// transport/runtime calls that reach Rust), DOM `src` assignments, and the
// display-demand grant/lease calls (replace entries, media handles).
// ---------------------------------------------------------------------------

const ROOM = "!room:example.invalid";
const TARGET = "$primary-target:example.invalid";
const PRIMARY_ROW_HEIGHT = 60;
const PRIMARY_ROWS = 20;
const TARGET_INDEX = 17;
const VIEWPORT_HEIGHT = 300;
/**
 * The live edge, where the room opens: content y [900, 1200), so the target
 * row (y 1020-1080) is on screen.
 */
const SCROLL_IN = PRIMARY_ROWS * PRIMARY_ROW_HEIGHT - VIEWPORT_HEIGHT;
/**
 * Content y [600, 900): the target row is below the viewport but inside the
 * one screen of overscan, so it stays mounted.
 */
const SCROLL_OUT = SCROLL_IN - VIEWPORT_HEIGHT;
const EMOJI_ALT = ":repro:";
const EMOJI_HTML = `<img data-mx-emoticon src="${EMOJI_MXC}" alt="${EMOJI_ALT}">`;

function primaryRow(): TimelineItem {
  return {
    ...message(TARGET, `${EMOJI_ALT} ${EMOJI_ALT} ${PROVIDER_GIF.url}`),
    formatted: {
      html: `${EMOJI_HTML} ${EMOJI_HTML}`,
      plain_text: `${EMOJI_ALT} ${EMOJI_ALT}`,
      code_blocks: []
    },
    in_reply_to_event_id: "$primary-quoted:example.invalid",
    reply_quote: {
      event_id: "$primary-quoted:example.invalid",
      sender: "@bob:example.invalid",
      sender_label: "Bob",
      body_preview: EMOJI_ALT,
      formatted: { html: EMOJI_HTML, plain_text: EMOJI_ALT, code_blocks: [] },
      media: null,
      permalink: null,
      can_open: true,
      state: "ready"
    },
    remote_gifs: [PROVIDER_GIF],
    reactions: [
      {
        key: EMOJI_MXC,
        count: 1,
        reacted_by_me: false,
        my_reaction_event_id: null,
        sender_preview: []
      }
    ]
  };
}

async function settlePrimary(): Promise<void> {
  for (let pass = 0; pass < 4; pass += 1) {
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 20));
    });
  }
}

async function runPrimaryReproduction(warm: boolean) {
  const observers = installIntersectionObserver();
  useAppStore.setState({
    snapshot: (warm ? warmSnapshot({ gif: true, emoji: true }) : null) as never,
    stateGeneration: warm ? 1 : 0
  });
  const items = Array.from({ length: PRIMARY_ROWS }, (_, index) =>
    index === TARGET_INDEX
      ? primaryRow()
      : message(`$primary-filler-${index}:example.invalid`, `filler ${index}`)
  );
  const rects: Record<string, { top: number; height: number }> = {};
  items.forEach((item, index) => {
    const id = (item.id as { Event: { event_id: string } }).Event.event_id;
    rects[id] = { top: index * PRIMARY_ROW_HEIGHT, height: PRIMARY_ROW_HEIGHT };
  });
  const containerRef: { current: HTMLElement | null } = { current: null };
  mockTimelineRects(rects, { top: 0, height: VIEWPORT_HEIGHT }, containerRef);
  const scrollIntoView = Element.prototype.scrollIntoView;
  Element.prototype.scrollIntoView = () => undefined;

  // Network/cache requests: every call that asks Rust to fetch bytes.
  const network: string[] = [];
  const fetchRemoteGifMedia = vi.fn(async (url: string) => {
    network.push(`gif:${url}`);
  });
  const requestThumbnail = vi.fn((mxc: string) => {
    network.push(`emoji:${mxc}`);
  });
  // DOM `src` assignments on <img> elements, in order.
  const srcAssignments: string[] = [];
  const setAttribute = Element.prototype.setAttribute;
  vi.spyOn(Element.prototype, "setAttribute").mockImplementation(function (
    this: Element,
    name: string,
    value: string
  ) {
    if (this.tagName === "IMG" && name === "src") {
      srcAssignments.push(value);
    }
    return setAttribute.call(this, name, value);
  });
  // Display-demand grant/lease calls, with the replace acknowledgement held.
  const { port, calls } = fakePort();
  const heldAcks: Array<() => void> = [];
  const replaceRequests: ReplaceDisplayDemand[] = [];
  const replace = port.replace;
  const handleCalls: string[] = [];
  const heldPort = {
    ...port,
    replace: (request: ReplaceDisplayDemand) =>
      new Promise<Awaited<ReturnType<typeof replace>>>((resolve, reject) => {
        replaceRequests.push(request);
        heldAcks.push(() => void replace(request).then(resolve, reject));
      }),
    openMediaHandle: async (...args: Parameters<typeof port.openMediaHandle>) => {
      handleCalls.push("open");
      return port.openMediaHandle(...args);
    },
    closeMediaHandle: async (...args: Parameters<typeof port.closeMediaHandle>) => {
      handleCalls.push("close");
      return port.closeMediaHandle(...args);
    }
  };
  let emit: (payload: CoreEventPayload) => void = () => undefined;
  const downloadMedia = vi.fn(async () => undefined);
  const transport = baseTransport({
    displayDemand: heldPort,
    downloadMedia,
    listenCoreEvents(listener) {
      emit = listener;
      return () => undefined;
    }
  });

  render(
    <GifPickerRuntimeContext.Provider value={gifRuntime(fetchRemoteGifMedia)}>
      <ImagePacksRuntimeContext.Provider value={{ requestThumbnail }}>
        <TimelineView timelineKey={KEY} roomId={ROOM} transport={transport} onReply={vi.fn()} />
      </ImagePacksRuntimeContext.Provider>
    </GifPickerRuntimeContext.Provider>
  );
  const timeline = await screen.findByTestId("timeline-view");
  containerRef.current = timeline;
  Object.defineProperties(timeline, {
    clientHeight: { value: VIEWPORT_HEIGHT, configurable: true },
    scrollHeight: { value: PRIMARY_ROWS * PRIMARY_ROW_HEIGHT, configurable: true },
    scrollTop: { value: SCROLL_IN, writable: true, configurable: true }
  });
  act(() =>
    emit({
      kind: "Timeline",
      event: {
        InitialItems: { request_id: null, key: KEY, generation: 1, items }
      }
    })
  );
  await settlePrimary();
  act(() => observers.report(true));
  await settlePrimary();

  const targetRow = () =>
    Array.from(document.querySelectorAll("[data-item-id]")).find(
      (row) => row.getAttribute("data-item-id") === TARGET
    ) ?? null;
  const targetSlots = () =>
    replaceRequests.map((request) =>
      request.entries
        .filter((entry) => entry.slot.row === TARGET)
        .map((entry) => `${entry.purpose}:${entry.slot.slot}`)
    );
  const targetImgSources = () =>
    Array.from(targetRow()?.querySelectorAll("img") ?? []).map((img) => img.getAttribute("src"));
  const snapshotPhase = () => ({
    mounted: targetRow() !== null,
    network: [...network],
    srcAssignments: [...srcAssignments],
    attachedSources: targetImgSources(),
    replaceRequests: replaceRequests.length,
    acknowledgedReplaces: calls.replaces.length,
    opens: calls.open,
    closes: calls.close,
    scrollTop: containerRef.current?.scrollTop,
    targetSlots: targetSlots(),
    handles: [...handleCalls],
    legacyDownloads: downloadMedia.mock.calls.length
  });
  const onScreen = snapshotPhase();

  timeline.scrollTop = SCROLL_OUT;
  timeline.dispatchEvent(new Event("scroll"));
  await settlePrimary();
  act(() => observers.report(false, (target) => targetRow()?.contains(target) ?? false));
  await settlePrimary();
  const offScreen = snapshotPhase();

  // Cold case only: Rust completes the requests while the row is outside the
  // measured viewport (the reducer publishes Ready into both caches).
  let completedOffScreen: ReturnType<typeof snapshotPhase> | null = null;
  if (!warm) {
    act(() => {
      useAppStore.setState({
        snapshot: warmSnapshot({ gif: true, emoji: true }) as never,
        stateGeneration: 1
      });
    });
    await settlePrimary();
    completedOffScreen = snapshotPhase();
  }

  timeline.scrollTop = SCROLL_IN;
  timeline.dispatchEvent(new Event("scroll"));
  await settlePrimary();
  act(() => observers.report(true, (target) => targetRow()?.contains(target) ?? false));
  await settlePrimary();
  const reEntered = snapshotPhase();

  Element.prototype.scrollIntoView = scrollIntoView;
  return { onScreen, offScreen, completedOffScreen, reEntered };
}

const EXPECTED_TARGET_SLOTS = [
  "providerGif:gif:0",
  "imagePackEmoji:body:0",
  "imagePackEmoji:body:1",
  "imagePackEmoji:quote:emoji:0",
  `imagePackEmoji:reaction:${EMOJI_MXC}`
];

describe("#2605 stage-B primary verification: a mounted overscan row", () => {
  it("cold caches: zero unowned requests on mount, all 5 slots enter display demand, and offscreen cache completion attaches zero sources", async () => {
    const { onScreen, offScreen, completedOffScreen, reEntered } =
      await runPrimaryReproduction(false);

    expect(onScreen.mounted && onScreen.scrollTop === SCROLL_IN).toBe(true);
    // Stage B: zero direct picker/thumbnail calls bypass the display-demand ledger.
    expect(onScreen.network).toEqual([]);
    // DOM: acknowledgement is held -> zero sources attached.
    expect(onScreen.srcAssignments).toEqual([]);
    // All 5 media slots are included in the ordered display-demand replace set.
    expect(onScreen.replaceRequests).toBe(1);
    expect(onScreen.acknowledgedReplaces).toBe(0);
    expect(onScreen.targetSlots).toEqual([EXPECTED_TARGET_SLOTS]);
    expect(onScreen.handles).toEqual([]);
    expect(onScreen.legacyDownloads).toBe(0);

    // Scrolled out, still mounted in the overscan: zero sources, zero unowned requests.
    expect(offScreen.mounted && offScreen.scrollTop === SCROLL_OUT).toBe(true);
    expect(offScreen.network).toEqual([]);
    expect(offScreen.attachedSources).toEqual([]);
    expect(offScreen.replaceRequests).toBe(1);
    expect(offScreen.handles).toEqual([]);

    // Picker/pack store completion while offscreen attaches ZERO sources to the row.
    expect(completedOffScreen?.mounted).toBe(true);
    expect(completedOffScreen?.network).toEqual([]);
    expect(completedOffScreen?.srcAssignments).toEqual([]);
    expect(completedOffScreen?.attachedSources).toEqual([]);
    expect(completedOffScreen?.replaceRequests).toBe(1);
    expect(completedOffScreen?.handles).toEqual([]);

    // Re-entry while ack is still held: still zero ungranted sources, zero unowned requests.
    expect(reEntered.mounted && reEntered.scrollTop === SCROLL_IN).toBe(true);
    expect(reEntered.network).toEqual([]);
    expect(reEntered.srcAssignments).toEqual([]);
    expect(reEntered.attachedSources).toEqual([]);
    expect(reEntered.replaceRequests).toBe(1);
    expect(reEntered.acknowledgedReplaces).toBe(0);
    expect(reEntered.handles).toEqual([]);
    expect(reEntered.legacyDownloads).toBe(0);
  });

  it("warm caches: warm picker/pack stores never bypass display grants while ack is held, and offscreen rows attach zero sources", async () => {
    const { onScreen, offScreen, completedOffScreen, reEntered } =
      await runPrimaryReproduction(true);
    expect(completedOffScreen).toBeNull();

    expect(onScreen.mounted && onScreen.scrollTop === SCROLL_IN).toBe(true);
    expect(onScreen.network).toEqual([]);
    // Stage B: even on warm caches, an unacknowledged replace attaches ZERO sources.
    expect(onScreen.srcAssignments).toEqual([]);
    expect(onScreen.attachedSources).toEqual([]);
    expect(onScreen.replaceRequests).toBe(1);
    expect(onScreen.acknowledgedReplaces).toBe(0);
    expect(onScreen.targetSlots).toEqual([EXPECTED_TARGET_SLOTS]);
    expect(onScreen.handles).toEqual([]);

    expect(offScreen.mounted && offScreen.scrollTop === SCROLL_OUT).toBe(true);
    expect(offScreen.network).toEqual([]);
    expect(offScreen.srcAssignments).toEqual([]);
    expect(offScreen.attachedSources).toEqual([]);
    expect(offScreen.replaceRequests).toBe(1);
    expect(offScreen.handles).toEqual([]);

    expect(reEntered.mounted && reEntered.scrollTop === SCROLL_IN).toBe(true);
    expect(reEntered.network).toEqual([]);
    expect(reEntered.srcAssignments).toEqual([]);
    expect(reEntered.attachedSources).toEqual([]);
    expect(reEntered.replaceRequests).toBe(1);
    expect(reEntered.handles).toEqual([]);
    expect(reEntered.legacyDownloads).toBe(0);
  });

  it("editing a row omits provider GIF, body emoji, and custom-emoji reaction slots", () => {
    const row = primaryRow();
    const normalSlots = collectDisplaySlots([{ item: row }], null, false, {}, null, {
      gifPickerEnabled: true
    });
    expect(normalSlots.map((slot) => slot.slot)).toEqual([
      "gif:0",
      "body:0",
      "body:1",
      "quote:emoji:0",
      `reaction:${EMOJI_MXC}`
    ]);

    const editingSlots = collectDisplaySlots([{ item: row }], null, false, {}, null, {
      gifPickerEnabled: true,
      editingRowIds: new Set([TARGET])
    });
    expect(editingSlots.map((slot) => slot.slot)).toEqual(["quote:emoji:0"]);
  });

  it("opening an off-window gallery item in MediaViewer opens an explicit handle with its gallery source revision", async () => {
    const offWindowItem = galleryItem("$off-window-gal:example.invalid", 42);
    const expectedRevision = String(
      displaySourceRevision(offWindowItem.media.source.mxc_uri)
    );
    const { port } = fakePort();
    const openSpy = vi.fn(async () => ({
      kind: "handle" as const,
      handle: "77",
      preview_pinned: false
    }));
    const closeSpy = vi.fn(async () => true);
    let openGalleryItem: ((item: TimelineMediaGalleryItem) => void) | null = null;
    const transport = baseTransport({
      displayDemand: {
        ...port,
        openMediaHandle: openSpy,
        closeMediaHandle: closeSpy
      }
    });

    const { unmount } = render(
      <TimelineView
        roomId={ROOM}
        timelineKey={KEY}
        onReply={vi.fn()}
        mediaDownloads={{}}
        mediaGallery={[offWindowItem]}
        onRegisterOpenGalleryItem={(handler) => {
          openGalleryItem = handler;
        }}
        transport={transport}
      />
    );

    await act(async () => {
      await Promise.resolve();
    });
    expect(openGalleryItem).not.toBeNull();

    await act(async () => {
      openGalleryItem!(offWindowItem);
      await Promise.resolve();
      await Promise.resolve();
    });

    expect(openSpy).toHaveBeenCalledWith({
      origin: { kind: "explicit" },
      source_event_id: "$off-window-gal:example.invalid",
      source_revision: expectedRevision
    });

    unmount();
    await act(async () => {
      await Promise.resolve();
    });
    expect(closeSpy).toHaveBeenCalledWith({ handle: "77" });
  });
});
