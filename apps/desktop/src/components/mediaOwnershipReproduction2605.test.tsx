// @vitest-environment jsdom

// Stage-0 reproductions for shinaoka/koushi-matrix#2605.
//
// Each test characterizes current main at 31420555f for one row of the issue's
// "Investigation" table. They are expected to pass now and be flipped or
// retired by the corresponding A/B stage.

import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { ReplyQuote, TimelineItem } from "../domain/coreEvents";
import type {
  TimelineMediaDownloadState,
  TimelineMediaGalleryItem
} from "../domain/types";
import {
  AnimatedGifImage,
  MAX_INLINE_ANIMATED_GIF_BYTES
} from "./AnimatedGifImage";
import { CustomEmojiImage, ImagePacksRuntimeContext } from "./CustomEmojiImage";
import { RoomMediaGallery } from "./mediaLists";
import { MediaViewer, mediaViewerEntryFromGallery } from "./mediaViewer";
import { GifPickerRuntimeContext } from "./GifPickerRuntimeContext";
import { TimelineRemoteGifCard } from "./timeline/TimelineRemoteGifCard";
import { collectDisplaySlots } from "./timeline/displayDemandSlots";
import { imageMessage } from "./timelineViewTestSupport";

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

const pausedGifAlt = "Paused provider GIF";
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
      slots.some((slot) => slot.slot === "file"),
      "current behavior: provider GIFs have no display-demand purpose/slot"
    ).toBe(false);
  });

  it("Provider GIFs: the card requests the shared picker cache on mount without a display grant and keeps a still source while paused", async () => {
    const fetchRemoteGifMedia = vi.fn(async () => undefined);
    const runtime = {
      setGifProviderApiKey: async () => undefined,
      clearGifProviderApiKey: async () => undefined,
      queryGifPicker: async () => undefined,
      fetchRemoteGifMedia,
      resetGifPickerSearch: async () => undefined
    };
    render(
      <GifPickerRuntimeContext.Provider value={runtime}>
        <TimelineRemoteGifCard
          gif={{
            url: "https://provider.example.invalid/repro.gif",
            provider: "giphy",
            standalone: true
          }}
        />
      </GifPickerRuntimeContext.Provider>
    );

    // Current behavior: the card itself calls the picker-cache fetch on mount;
    // no TimelineView display grant or attachment check exists in the card.
    expect(fetchRemoteGifMedia).toHaveBeenCalledWith(
      "https://provider.example.invalid/repro.gif"
    );

    render(
      <AnimatedGifImage
        src="koushi-thumbnail://localhost/gif-remote/0123456789abcdef"
        stillSrc="koushi-thumbnail://localhost/gif-still/gif-remote/0123456789abcdef"
        alt={pausedGifAlt}
        byteSize={MAX_INLINE_ANIMATED_GIF_BYTES + 1}
        width={320}
        height={240}
      />
    );
    const paused = screen.getByRole("img", { name: "Paused provider GIF" });
    expect(paused.getAttribute("data-gif-playback")).toBe("oversize");
    expect(paused.getAttribute("src")).toBe(
      "koushi-thumbnail://localhost/gif-still/gif-remote/0123456789abcdef"
    );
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
    expect(onRequestDownload).toHaveBeenCalledWith("$viewer-0:example.invalid");
    expect(onRequestDownload).toHaveBeenCalledWith("$viewer-2:example.invalid");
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
    expect(onRequestDownload).toHaveBeenCalledWith("$retry-0:example.invalid");
    expect(onRequestDownload).toHaveBeenCalledWith("$retry-2:example.invalid");
  });

});
