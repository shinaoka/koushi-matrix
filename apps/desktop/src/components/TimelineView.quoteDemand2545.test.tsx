// @vitest-environment jsdom

// #2545 stage 1 — "reproduce before changing code", layoutless half.
//
// Quote-thumbnail demand must come from the measured viewport: the rows that
// intersect the committed visible range. A row that is only resident (in the
// projection) or only mounted (in overscan) has no demand, and a missing or
// zero-height layout means empty demand, never "all rows". The browser spec
// `e2e/timeline-resource-lifetime.spec.ts` covers the same contract with a real
// measured viewport; these tests pin the geometry cases it does not: a
// zero-height viewport, a zero-height row on the viewport edge, a partially
// visible row next to an overscan row, a distant pinned target, and a prepend
// that shifts every index.
//
// Expected failure: the current implementation requests a thumbnail for every
// reply quote of the resident projection (`visibleRows`), so each test below
// fails on its "no request" assertion. They are marked `it.fails` with
// TODO(#2545) until the lifetime redesign lands; `KOUSHI_2545_UNSKIP=1` runs them
// as ordinary tests so the failing assertions are printed. Every id here is
// synthetic.

import { act, cleanup, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import {
  focusedTimelineKey,
  type CoreEventPayload,
  type ReplyQuote,
  type TimelineItem,
  type TimelineKey
} from "../domain/coreEvents";
import { TimelineView, clearTimelineViewportSessionMemoryForTests } from "./TimelineView";
import { KEY, baseTransport, message, mockTimelineRects } from "./timelineViewTestSupport";

const UNSKIP = process.env.KOUSHI_2545_UNSKIP === "1";
/** TODO(#2545): remove once quote demand follows the visible range. */
const fails2545 = UNSKIP ? it : it.fails;

const ROOM = "!room:example.invalid";
const SHARED_QUOTED = "$quote-demand-shared:example.invalid";

// jsdom has no layout, so it does not implement scrollIntoView; a pinned
// target scrolls its row into view.
let restoreScrollIntoView = () => undefined;

afterEach(() => {
  restoreScrollIntoView();
  restoreScrollIntoView = () => undefined;
  cleanup();
  clearTimelineViewportSessionMemoryForTests();
  vi.restoreAllMocks();
});

function imageQuote(quotedEventId: string): ReplyQuote {
  return {
    event_id: quotedEventId,
    sender: "@alice:example.invalid",
    sender_label: "Alice",
    body_preview: null,
    media: {
      kind: "image",
      animated: false,
      width: 640,
      height: 480,
      has_thumbnail_source: true
    },
    permalink: null,
    can_open: true,
    state: "ready"
  };
}

function reply(eventId: string, quotedEventId: string): TimelineItem {
  return {
    ...message(eventId, `Reply ${eventId}`),
    in_reply_to_event_id: quotedEventId,
    reply_quote: imageQuote(quotedEventId)
  };
}

/** The mounted row of an event, if any (jsdom has no `CSS.escape`). */
function mountedRow(eventId: string): Element | null {
  return (
    Array.from(document.querySelectorAll("[data-item-id]")).find(
      (row) => row.getAttribute("data-item-id") === eventId
    ) ?? null
  );
}

function filler(index: number, prefix = "filler"): TimelineItem {
  return message(`$${prefix}-${index}:example.invalid`, `${prefix} ${index}`);
}

type Geometry = {
  /** Row rectangles in content coordinates, keyed by event id. */
  rects: Record<string, { top: number; height: number }>;
  clientHeight: number;
  scrollHeight: number;
  scrollTop: number;
};

async function renderTimeline(options: {
  timelineKey?: TimelineKey;
  geometry?: Geometry;
}) {
  let emit: (payload: CoreEventPayload) => void = () => undefined;
  const requestReplyQuoteThumbnail = vi.fn(async () => undefined);
  const transport = baseTransport({
    requestReplyQuoteThumbnail,
    listenCoreEvents(listener) {
      emit = listener;
      return () => undefined;
    }
  });
  const containerRef: { current: HTMLElement | null } = { current: null };
  if (options.geometry) {
    mockTimelineRects(
      options.geometry.rects,
      { top: 0, height: options.geometry.clientHeight },
      containerRef
    );
  }
  const scrollIntoView = Element.prototype.scrollIntoView;
  Element.prototype.scrollIntoView = () => undefined;
  restoreScrollIntoView = () => {
    Element.prototype.scrollIntoView = scrollIntoView;
  };
  render(
    <TimelineView
      timelineKey={options.timelineKey ?? KEY}
      roomId={ROOM}
      transport={transport}
      onReply={vi.fn()}
    />
  );
  const timeline = await screen.findByTestId("timeline-view");
  containerRef.current = timeline;
  if (options.geometry) {
    Object.defineProperties(timeline, {
      clientHeight: { value: options.geometry.clientHeight, configurable: true },
      scrollHeight: { value: options.geometry.scrollHeight, configurable: true },
      scrollTop: { value: options.geometry.scrollTop, writable: true, configurable: true }
    });
  }
  return {
    requestReplyQuoteThumbnail,
    emit: (payload: CoreEventPayload) => act(() => emit(payload)),
    /** Quoted event ids the view asked Core to fetch a thumbnail for. */
    requested: () =>
      requestReplyQuoteThumbnail.mock.calls.map((call) => String((call as unknown[])[1]))
  };
}

function initialItems(timelineKey: TimelineKey, items: TimelineItem[]): CoreEventPayload {
  return {
    kind: "Timeline",
    event: {
      InitialItems: {
        request_id: null,
        key: timelineKey,
        generation: 1,
        items
      }
    }
  };
}

async function settle(): Promise<void> {
  // Let effects and the frame-scheduled range commits run.
  for (let pass = 0; pass < 4; pass += 1) {
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 20));
    });
  }
}

describe("#2545 quote thumbnail demand follows the visible range", () => {
  fails2545("a zero-height viewport has no quote demand", async () => {
    // A hidden pane or a not-yet-measured viewport: jsdom reports
    // clientHeight 0 and no row rectangles. Missing layout is empty demand.
    const view = await renderTimeline({});
    view.emit(
      initialItems(KEY, [
        filler(0),
        reply("$zero-viewport-reply-a:example.invalid", SHARED_QUOTED),
        reply("$zero-viewport-reply-b:example.invalid", SHARED_QUOTED)
      ])
    );
    await settle();

    expect(view.requested(), "no thumbnail request without a measured viewport").toEqual([]);
  });

  fails2545(
    "a partially visible row is demanded; a zero-height edge row and an overscan row are not",
    async () => {
      // Viewport: content y in [100, 600) (scrollTop 100, clientHeight 500).
      const partial = "$geometry-partial:example.invalid";
      const zeroHeight = "$geometry-zero-height:example.invalid";
      const overscan = "$geometry-overscan:example.invalid";
      const partialQuoted = "$geometry-partial-picture:example.invalid";
      const zeroHeightQuoted = "$geometry-zero-height-picture:example.invalid";
      const overscanQuoted = "$geometry-overscan-picture:example.invalid";
      const items = [
        filler(0, "geometry"),
        reply(partial, partialQuoted),
        filler(2, "geometry"),
        reply(zeroHeight, zeroHeightQuoted),
        reply(overscan, overscanQuoted)
      ];
      const geometry: Geometry = {
        rects: {
          "$geometry-0:example.invalid": { top: 0, height: 60 },
          // Top clipped: 40 of its 120 px are inside the viewport.
          [partial]: { top: 60, height: 80 },
          "$geometry-2:example.invalid": { top: 140, height: 460 },
          // Zero height exactly on the viewport's bottom edge: no visible area.
          [zeroHeight]: { top: 600, height: 0 },
          // Mounted (five rows never virtualize) but below the viewport.
          [overscan]: { top: 620, height: 80 }
        },
        clientHeight: 500,
        scrollHeight: 700,
        scrollTop: 100
      };
      const view = await renderTimeline({ geometry });
      view.emit(initialItems(KEY, items));
      await settle();

      expect(
        mountedRow(overscan),
        "the overscan row is mounted"
      ).not.toBeNull();
      expect(view.requested(), "the partially visible row is demanded").toContain(partialQuoted);
      expect(
        view.requested().filter((id) => id === zeroHeightQuoted || id === overscanQuoted),
        "no request for the zero-height edge row or the overscan row"
      ).toEqual([]);
    }
  );

  fails2545(
    "two visible replies share one request and quotes outside the mounted range are not requested",
    async () => {
      const offscreenQuoted = [0, 1, 2].map(
        (index) => `$mounted-offscreen-picture-${index}:example.invalid`
      );
      const items = Array.from({ length: 147 }, (_, index) => {
        if (index === 40 || index === 42 || index === 44) {
          const slot = (index - 40) / 2;
          return reply(`$mounted-offscreen-reply-${slot}:example.invalid`, offscreenQuoted[slot]!);
        }
        if (index === 145) return reply("$mounted-reply-second:example.invalid", SHARED_QUOTED);
        if (index === 146) return reply("$mounted-reply-first:example.invalid", SHARED_QUOTED);
        return filler(index, "mounted");
      });
      const view = await renderTimeline({});
      view.emit(initialItems(KEY, items));
      await settle();

      const timeline = screen.getByTestId("timeline-view");
      const rendered = Number(timeline.getAttribute("data-rendered-items"));
      expect(rendered, "the list is virtualized").toBeLessThan(items.length);
      for (const index of [40, 42, 44]) {
        expect(
          mountedRow(`$mounted-offscreen-reply-${(index - 40) / 2}:example.invalid`),
          `offscreen reply at ${index} is not mounted`
        ).toBeNull();
      }
      expect(
        view.requested().filter((id) => id === SHARED_QUOTED).length,
        "at most one shared request"
      ).toBeLessThanOrEqual(1);
      expect(
        view.requested().filter((id) => offscreenQuoted.includes(id)),
        "no thumbnail request for quotes outside the mounted range"
      ).toEqual([]);
    }
  );

  fails2545(
    "a distant pinned target does not grant demand to the rows between it and the live edge",
    async () => {
      const target = "$pinned-target:example.invalid";
      const betweenQuoted = [0, 1, 2].map(
        (index) => `$pinned-between-picture-${index}:example.invalid`
      );
      const items = Array.from({ length: 147 }, (_, index) => {
        if (index === 5) return message(target, "Pinned target");
        if (index === 70 || index === 100 || index === 140) {
          const slot = index === 70 ? 0 : index === 100 ? 1 : 2;
          return reply(`$pinned-between-reply-${slot}:example.invalid`, betweenQuoted[slot]!);
        }
        return filler(index, "pinned");
      });
      const focusedKey = focusedTimelineKey("@alice:example.invalid", ROOM, target);
      const view = await renderTimeline({ timelineKey: focusedKey });
      view.emit(initialItems(focusedKey, items));
      await settle();

      expect(mountedRow(target), "the pinned target is mounted").not.toBeNull();
      expect(
        mountedRow("$pinned-between-reply-1:example.invalid"),
        "a row far from the target is not mounted"
      ).toBeNull();
      expect(
        view.requested().filter((id) => betweenQuoted.includes(id)),
        "no thumbnail request for rows far from the pinned target"
      ).toEqual([]);
    }
  );

  fails2545(
    "a prepend that shifts every index neither re-requests nor grants demand to new history",
    async () => {
      const visibleReply = "$prepend-visible-reply:example.invalid";
      const prependedQuoted = [0, 1, 2].map(
        (index) => `$prepend-history-picture-${index}:example.invalid`
      );
      const initial = [
        ...Array.from({ length: 20 }, (_, index) => filler(index, "prepend-live")),
        reply(visibleReply, SHARED_QUOTED)
      ];
      const view = await renderTimeline({});
      view.emit(initialItems(KEY, initial));
      await settle();
      const sharedBefore = view.requested().filter((id) => id === SHARED_QUOTED).length;

      // Back-pagination lands 120 older rows, three of them quoting images.
      const older = Array.from({ length: 120 }, (_, index) => {
        if (index === 10 || index === 50 || index === 90) {
          const slot = index === 10 ? 0 : index === 50 ? 1 : 2;
          return reply(`$prepend-history-reply-${slot}:example.invalid`, prependedQuoted[slot]!);
        }
        return filler(index, "prepend-history");
      });
      view.emit({
        kind: "Timeline",
        event: {
          ItemsUpdated: {
            key: KEY,
            generation: 1,
            batch_id: 1,
            diffs: older
              .slice()
              .reverse()
              .map((item) => ({ PushFront: { item } }))
          }
        }
      });
      await settle();

      expect(
        view.requested().filter((id) => id === SHARED_QUOTED).length,
        "the shift of indices does not re-request the visible quote"
      ).toBe(sharedBefore);
      expect(
        view.requested().filter((id) => prependedQuoted.includes(id)),
        "no thumbnail request for prepended history above the viewport"
      ).toEqual([]);
    }
  );
});
