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
import type { ReplaceDisplayDemand } from "../domain/displayDemand";
import type {
  TimelineMediaDownloadState,
  TimelineMediaGalleryItem
} from "../domain/types";
import { MAX_INLINE_ANIMATED_GIF_BYTES } from "./AnimatedGifImage";
import { CustomEmojiImage, ImagePacksRuntimeContext } from "./CustomEmojiImage";
import { RoomMediaGallery } from "./mediaLists";
import { MediaViewer, mediaViewerEntryFromGallery } from "./mediaViewer";
import {
  renderableThumbnailSourceUrl,
  renderableThumbnailStillSourceUrl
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
const GIF_STILL_URL = renderableThumbnailStillSourceUrl(GIF_SOURCE_REF);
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
      "linkPreview:link:0"
    ]);
    expect(
      slots.some((slot) => slot.slot === "inline" && slot.sourceEventId === "$row:example.invalid")
    ).toBe(true);
    expect(
      slots.filter((slot) => slot.slot.startsWith("gif") || slot.slot.includes("remote")),
      "current behavior: the row's provider GIF yields no display slot of any purpose"
    ).toEqual([]);
  });

  it("Provider GIFs: the card requests the shared picker cache on mount without a display grant", () => {
    const fetchRemoteGifMedia = vi.fn(async () => undefined);
    render(
      <GifPickerRuntimeContext.Provider value={gifRuntime(fetchRemoteGifMedia)}>
        <TimelineRemoteGifCard gif={PROVIDER_GIF} />
      </GifPickerRuntimeContext.Provider>
    );

    // Current behavior: the card itself calls the picker-cache fetch on mount;
    // no TimelineView display grant or attachment check exists in the card.
    expect(fetchRemoteGifMedia.mock.calls).toEqual([[PROVIDER_GIF.url]]);
  });

  it("Provider GIFs: a Ready card reported offscreen by its IntersectionObserver keeps a still source attached while paused", () => {
    const observers = installIntersectionObserver();
    useAppStore.setState({
      snapshot: warmSnapshot({ gif: true, emoji: false }) as never,
      stateGeneration: 1
    });
    render(
      <GifPickerRuntimeContext.Provider value={gifRuntime(vi.fn(async () => undefined))}>
        <TimelineRemoteGifCard gif={PROVIDER_GIF} />
      </GifPickerRuntimeContext.Provider>
    );
    const image = () =>
      document.querySelector<HTMLImageElement>("img.timeline-remote-gif-image")!;
    // The byte size is far below the inline cap, so this is not the
    // `oversize` branch: only the observer decides between animated/paused.
    expect(GIF_READY.byte_count).toBeLessThan(MAX_INLINE_ANIMATED_GIF_BYTES);
    act(() => observers.report(true));
    expect(image().getAttribute("data-gif-playback")).toBe("animated");
    expect(image().getAttribute("src")).toBe(GIF_ANIMATED_URL);

    act(() => observers.report(false));
    expect(image().getAttribute("data-gif-playback")).toBe("paused");
    expect(
      image().getAttribute("src"),
      "current behavior: a paused offscreen card still owns an attached (still) source"
    ).toBe(GIF_STILL_URL);
    expect(image().isConnected).toBe(true);
  });

  it("Custom emoji: a mounted instance without a ready override requests a thumbnail on mount; ready rendering still assigns a lazy source", () => {
    const requestThumbnail = vi.fn();
    const { rerender } = render(
      <ImagePacksRuntimeContext.Provider value={{ requestThumbnail }}>
        <CustomEmojiImage
          mxcUri="mxc://example.invalid/emoji"
          alt={customEmojiAlt}
          className="custom-emoji-inline"
          dataMxEmoticon
        />
      </ImagePacksRuntimeContext.Provider>
    );
    expect(requestThumbnail).toHaveBeenCalledWith("mxc://example.invalid/emoji");

    rerender(
      <ImagePacksRuntimeContext.Provider value={{ requestThumbnail }}>
        <CustomEmojiImage
          mxcUri="mxc://example.invalid/emoji"
          alt={customEmojiAlt}
          className="custom-emoji-inline"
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
    expect(img.getAttribute("loading")).toBe("lazy");
    expect(img.getAttribute("src")).toBe("data:image/png;base64,AAAA");
  });

  it("Gallery and originals: RoomMediaGallery assigns lazy sources to every Ready item in the whole list", () => {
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
    expect(images).toHaveLength(3);
    for (const [index, image] of images.entries()) {
      expect(image.getAttribute("src")).toBe(`data:image/png;base64,${index}`);
      expect(image.getAttribute("loading")).toBe("lazy");
    }
  });

  it("Gallery and originals: the viewer requests both adjacent originals once the selection is ready and keeps a session retry set", () => {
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
    // The Ready selection is not re-requested; only its two neighbours are,
    // previous first.
    expect(onRequestDownload.mock.calls).toEqual([
      ["$viewer-0:example.invalid"],
      ["$viewer-2:example.invalid"]
    ]);
  });

  it("Gallery and originals: a failed neighbour is retried once in the same viewer session", () => {
    const items = [0, 1, 2].map((index) =>
      galleryItem(`$retry-${index}:example.invalid`, index)
    );
    const entries = items.map((item) => mediaViewerEntryFromGallery(item));
    const mediaDownloads: Record<string, TimelineMediaDownloadState> = {
      "$retry-1:example.invalid": {
        kind: "ready",
        source_ref: "data:image/png;base64,1",
        width: 320,
        height: 200,
        mime_type: "image/png"
      },
      "$retry-0:example.invalid": { kind: "failed", failure_kind: "network" },
      "$retry-2:example.invalid": { kind: "failed", failure_kind: "network" }
    };
    const onRequestDownload = vi.fn();
    const viewer = (downloads: Record<string, TimelineMediaDownloadState>) => (
      <MediaViewer
        index={1}
        items={entries}
        mediaDownloads={downloads}
        onClose={vi.fn()}
        onSelectIndex={vi.fn()}
        onRequestDownload={onRequestDownload}
      />
    );
    const { rerender } = render(viewer(mediaDownloads));
    expect(onRequestDownload.mock.calls).toEqual([
      ["$retry-0:example.invalid"],
      ["$retry-2:example.invalid"]
    ]);
    // Two more state updates with both neighbours still failed (fresh maps, so
    // the request effect re-runs): the session retry set suppresses a second
    // retry of either neighbour.
    rerender(viewer({ ...mediaDownloads }));
    rerender(viewer({ ...mediaDownloads }));
    expect(onRequestDownload.mock.calls).toEqual([
      ["$retry-0:example.invalid"],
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

const EMOJI_REQUEST = `emoji:${EMOJI_MXC}`;
const GIF_REQUEST = `gif:${PROVIDER_GIF.url}`;
/**
 * Mount order of the row's media requests: the quoted emoji, the two inline
 * emoji, the provider GIF card, then the reaction chip. Four emoji requests
 * for one rendition: every `CustomEmojiImage` instance requests on its own.
 */
const COLD_MOUNT_REQUESTS = [
  EMOJI_REQUEST,
  EMOJI_REQUEST,
  EMOJI_REQUEST,
  GIF_REQUEST,
  EMOJI_REQUEST
];
/** Attached `src` of the row's images in DOM order (quote, 2 inline, GIF, reaction). */
const attached = (gif: string | null) => [
  EMOJI_SOURCE_REF,
  EMOJI_SOURCE_REF,
  EMOJI_SOURCE_REF,
  gif,
  EMOJI_SOURCE_REF
];

describe("#2605 stage-0 primary reproduction: a mounted overscan row", () => {
  it("cold caches: requests on mount, no withdrawal on exit, and a completion attaches to the offscreen row", async () => {
    const { onScreen, offScreen, completedOffScreen, reEntered } =
      await runPrimaryReproduction(false);

    expect(onScreen.mounted && onScreen.scrollTop === SCROLL_IN).toBe(true);
    // Network/cache requests: one per mounted instance, none through a grant.
    expect(onScreen.network).toEqual(COLD_MOUNT_REQUESTS);
    // DOM: nothing is Ready yet, so no source is assigned.
    expect(onScreen.srcAssignments).toEqual([]);
    // Grant/lease calls: one replace is in flight (its acknowledgement held)
    // and it carries no entry for any of the row's five media; no handle.
    expect(onScreen.replaceRequests).toBe(1);
    expect(onScreen.acknowledgedReplaces).toBe(0);
    expect(onScreen.targetSlots).toEqual([[]]);
    expect(onScreen.handles).toEqual([]);
    expect(onScreen.legacyDownloads).toBe(0);

    // Scrolled out, still mounted in the overscan.
    expect(offScreen.mounted && offScreen.scrollTop === SCROLL_OUT).toBe(true);
    expect(
      offScreen.network,
      "current behavior: the exit neither withdraws nor re-issues any request"
    ).toEqual(COLD_MOUNT_REQUESTS);
    expect(offScreen.replaceRequests).toBe(1);
    expect(offScreen.targetSlots).toEqual([[]]);
    expect(offScreen.handles).toEqual([]);

    // Rust completes while the row is offscreen.
    expect(completedOffScreen?.mounted).toBe(true);
    expect(completedOffScreen?.network).toEqual(COLD_MOUNT_REQUESTS);
    expect(
      completedOffScreen?.srcAssignments,
      "current behavior: the completion attaches five sources to a row outside the viewport"
    ).toEqual(attached(GIF_STILL_URL));
    expect(completedOffScreen?.attachedSources).toEqual(attached(GIF_STILL_URL));
    expect(completedOffScreen?.replaceRequests).toBe(1);
    expect(completedOffScreen?.handles).toEqual([]);

    // Re-entry: no new request; only the GIF switches from still to animated.
    expect(reEntered.mounted && reEntered.scrollTop === SCROLL_IN).toBe(true);
    expect(reEntered.network).toEqual(COLD_MOUNT_REQUESTS);
    expect(reEntered.srcAssignments).toEqual([
      ...attached(GIF_STILL_URL),
      GIF_ANIMATED_URL
    ]);
    expect(reEntered.attachedSources).toEqual(attached(GIF_ANIMATED_URL));
    expect(reEntered.replaceRequests).toBe(1);
    expect(reEntered.acknowledgedReplaces).toBe(0);
    expect(reEntered.targetSlots).toEqual([[]]);
    expect(reEntered.handles).toEqual([]);
    expect(reEntered.legacyDownloads).toBe(0);
  });

  it("warm caches: no request, sources attached on mount, and the emoji stay attached outside the viewport", async () => {
    const { onScreen, offScreen, completedOffScreen, reEntered } =
      await runPrimaryReproduction(true);
    expect(completedOffScreen).toBeNull();

    expect(onScreen.mounted && onScreen.scrollTop === SCROLL_IN).toBe(true);
    expect(onScreen.network).toEqual([]);
    // The GIF mounts paused (its observer has not reported yet) and switches
    // to the animated source once it reports intersecting.
    expect(onScreen.srcAssignments).toEqual([
      ...attached(GIF_STILL_URL),
      GIF_ANIMATED_URL
    ]);
    expect(onScreen.attachedSources).toEqual(attached(GIF_ANIMATED_URL));
    expect(onScreen.replaceRequests).toBe(1);
    expect(onScreen.acknowledgedReplaces).toBe(0);
    expect(onScreen.targetSlots).toEqual([[]]);
    expect(onScreen.handles).toEqual([]);

    expect(offScreen.mounted && offScreen.scrollTop === SCROLL_OUT).toBe(true);
    expect(offScreen.network).toEqual([]);
    // Only the GIF reacts to the exit (animated -> still); no source is
    // detached and the four emoji keep theirs.
    expect(offScreen.srcAssignments).toEqual([
      ...attached(GIF_STILL_URL),
      GIF_ANIMATED_URL,
      GIF_STILL_URL
    ]);
    expect(
      offScreen.attachedSources,
      "current behavior: five sources stay attached to a row outside the viewport"
    ).toEqual(attached(GIF_STILL_URL));
    expect(offScreen.replaceRequests).toBe(1);
    expect(offScreen.handles).toEqual([]);

    expect(reEntered.mounted && reEntered.scrollTop === SCROLL_IN).toBe(true);
    expect(reEntered.network).toEqual([]);
    expect(reEntered.srcAssignments).toEqual([
      ...attached(GIF_STILL_URL),
      GIF_ANIMATED_URL,
      GIF_STILL_URL,
      GIF_ANIMATED_URL
    ]);
    expect(reEntered.attachedSources).toEqual(attached(GIF_ANIMATED_URL));
    expect(reEntered.replaceRequests).toBe(1);
    expect(reEntered.targetSlots).toEqual([[]]);
    expect(reEntered.handles).toEqual([]);
    expect(reEntered.legacyDownloads).toBe(0);
  });
});
