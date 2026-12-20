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
