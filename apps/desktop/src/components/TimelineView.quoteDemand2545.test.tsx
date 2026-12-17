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
// fails on its final "no request" assertion. Only that assertion is marked:
// `expectFails2545` requires it to fail (TODO(#2545)) and every precondition
// before it is an ordinary assertion, so an unrelated failure in the test body
// still fails the test. `KOUSHI_2545_UNSKIP=1` runs the marked assertion as an
// ordinary one so its failure is printed. Every id here is synthetic.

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

/**
 * TODO(#2545): the one assertion of a test that current main fails. Without
 * `KOUSHI_2545_UNSKIP=1` it must throw an assertion error (and nothing else is
 * absorbed); remove the marker once quote demand follows the visible range.
 */
function expectFails2545(label: string, assertion: () => void): void {
  if (UNSKIP) {
    assertion();
    return;
  }
  let failure: unknown = null;
  try {
    assertion();
  } catch (error) {
    failure = error;
  }
  expect(
    failure !== null && (failure as Error).name === "AssertionError",
    `TODO(#2545): "${label}" is expected to fail on the current implementation; remove the marker`
  ).toBe(true);
}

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

const ROW_HEIGHT = 60;

/** Event id of a synthetic item (every item here is an event). */
function eventIdOf(item: TimelineItem): string {
  return (item.id as { Event: { event_id: string } }).Event.event_id;
}

/**
 * A measured layout: every row is `ROW_HEIGHT` px, stacked in item order, and
 * the viewport is `clientHeight` px starting at `scrollTop` (content y).
 */
function stackedGeometry(
  items: readonly TimelineItem[],
  clientHeight: number,
  scrollTop: number
): Geometry {
  const rects: Geometry["rects"] = {};
  items.forEach((item, index) => {
    rects[eventIdOf(item)] = { top: index * ROW_HEIGHT, height: ROW_HEIGHT };
  });
  return { rects, clientHeight, scrollHeight: items.length * ROW_HEIGHT, scrollTop };
}

/** Whether the row of an event intersects the measured viewport. */
function inMeasuredViewport(geometry: Geometry, eventId: string): boolean {
  const rect = geometry.rects[eventId];
  const scrollTop = screen.getByTestId("timeline-view").scrollTop;
  if (!rect || rect.height <= 0) return false;
  return rect.top + rect.height > scrollTop && rect.top < scrollTop + geometry.clientHeight;
}

describe("#2545 quote thumbnail demand follows the visible range", () => {
  it("a zero-height viewport has no quote demand", async () => {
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

    expect(mountedRow("$zero-viewport-reply-a:example.invalid"), "the reply is mounted").not.toBeNull();
    expectFails2545("no thumbnail request without a measured viewport", () =>
      expect(view.requested(), "no thumbnail request without a measured viewport").toEqual([])
    );
  });

  it("a partially visible row is demanded; a zero-height edge row and an overscan row are not", async () => {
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
        // Top clipped: 40 of its 80 px are inside the viewport.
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

    expect(mountedRow(overscan), "the overscan row is mounted").not.toBeNull();
    expect(view.requested(), "the partially visible row is demanded").toContain(partialQuoted);
    expectFails2545("no request for the zero-height edge row or the overscan row", () =>
      expect(
        view.requested().filter((id) => id === zeroHeightQuoted || id === overscanQuoted),
        "no request for the zero-height edge row or the overscan row"
      ).toEqual([])
    );
  });

  it("two visible replies share one request and quotes outside the mounted range are not requested", async () => {
    const offscreenQuoted = [0, 1, 2].map(
      (index) => `$mounted-offscreen-picture-${index}:example.invalid`
    );
    const second = "$mounted-reply-second:example.invalid";
    const first = "$mounted-reply-first:example.invalid";
    const items = Array.from({ length: 147 }, (_, index) => {
      if (index === 40 || index === 42 || index === 44) {
        const slot = (index - 40) / 2;
        return reply(`$mounted-offscreen-reply-${slot}:example.invalid`, offscreenQuoted[slot]!);
      }
      if (index === 145) return reply(second, SHARED_QUOTED);
      if (index === 146) return reply(first, SHARED_QUOTED);
      return filler(index, "mounted");
    });
    // The live edge: the last 600 px (rows 137-146) are on screen.
    const geometry = stackedGeometry(items, 600, items.length * ROW_HEIGHT - 600);
    const view = await renderTimeline({ geometry });
    view.emit(initialItems(KEY, items));
    await settle();

    const timeline = screen.getByTestId("timeline-view");
    const rendered = Number(timeline.getAttribute("data-rendered-items"));
    expect(rendered, "the list is virtualized").toBeLessThan(items.length);
    for (const id of [first, second]) {
      expect(mountedRow(id), `${id} is mounted`).not.toBeNull();
      expect(inMeasuredViewport(geometry, id), `${id} is in the measured viewport`).toBe(true);
    }
    for (const index of [40, 42, 44]) {
      expect(
        mountedRow(`$mounted-offscreen-reply-${(index - 40) / 2}:example.invalid`),
        `offscreen reply at ${index} is not mounted`
      ).toBeNull();
    }
    expect(
      view.requested().filter((id) => id === SHARED_QUOTED),
      "the two visible replies share exactly one request"
    ).toEqual([SHARED_QUOTED]);
    expectFails2545("no thumbnail request for quotes outside the mounted range", () =>
      expect(
        view.requested().filter((id) => offscreenQuoted.includes(id)),
        "no thumbnail request for quotes outside the mounted range"
      ).toEqual([])
    );
  });

  it("a distant pinned target does not grant demand to the rows between it and the live edge", async () => {
    const target = "$pinned-target:example.invalid";
    const nearTarget = "$pinned-near-reply:example.invalid";
    const nearQuoted = "$pinned-near-picture:example.invalid";
    const betweenQuoted = [0, 1, 2].map(
      (index) => `$pinned-between-picture-${index}:example.invalid`
    );
    const items = Array.from({ length: 147 }, (_, index) => {
      if (index === 5) return message(target, "Pinned target");
      if (index === 7) return reply(nearTarget, nearQuoted);
      if (index === 70 || index === 100 || index === 140) {
        const slot = index === 70 ? 0 : index === 100 ? 1 : 2;
        return reply(`$pinned-between-reply-${slot}:example.invalid`, betweenQuoted[slot]!);
      }
      return filler(index, "pinned");
    });
    // The viewport is held on the target: content y in [180, 780), rows 3-12.
    const geometry = stackedGeometry(items, 600, 180);
    const focusedKey = focusedTimelineKey("@alice:example.invalid", ROOM, target);
    const view = await renderTimeline({ timelineKey: focusedKey, geometry });
    view.emit(initialItems(focusedKey, items));
    await settle();

    for (const id of [target, nearTarget]) {
      expect(mountedRow(id), `${id} is mounted`).not.toBeNull();
      expect(inMeasuredViewport(geometry, id), `${id} is in the measured viewport`).toBe(true);
    }
    for (const slot of [0, 1, 2]) {
      expect(
        mountedRow(`$pinned-between-reply-${slot}:example.invalid`),
        `between reply ${slot} is not mounted`
      ).toBeNull();
    }
    expect(
      view.requested().filter((id) => id === nearQuoted),
      "the visible quote next to the pinned target is demanded once"
    ).toEqual([nearQuoted]);
    expectFails2545("no thumbnail request for rows far from the pinned target", () =>
      expect(
        view.requested().filter((id) => betweenQuoted.includes(id)),
        "no thumbnail request for rows far from the pinned target"
      ).toEqual([])
    );
  });

  it("a prepend that shifts every index neither re-requests nor grants demand to new history", async () => {
    const visibleReply = "$prepend-visible-reply:example.invalid";
    const prependedQuoted = [0, 1, 2].map(
      (index) => `$prepend-history-picture-${index}:example.invalid`
    );
    const initial = [
      ...Array.from({ length: 20 }, (_, index) => filler(index, "prepend-live")),
      reply(visibleReply, SHARED_QUOTED)
    ];
    // The live edge: the last 600 px (rows 11-20) are on screen.
    const geometry = stackedGeometry(initial, 600, initial.length * ROW_HEIGHT - 600);
    const view = await renderTimeline({ geometry });
    view.emit(initialItems(KEY, initial));
    await settle();
    expect(mountedRow(visibleReply), "the visible reply is mounted").not.toBeNull();
    expect(inMeasuredViewport(geometry, visibleReply), "the reply is on screen").toBe(true);
    expect(
      view.requested().filter((id) => id === SHARED_QUOTED),
      "the visible quote is demanded once before the prepend"
    ).toEqual([SHARED_QUOTED]);

    // Back-pagination lands 120 older rows, three of them quoting images. The
    // layout grows above the viewport and the browser keeps the visible
    // content in place (scroll anchoring), so the same rows stay on screen.
    const older = Array.from({ length: 120 }, (_, index) => {
      if (index === 10 || index === 50 || index === 90) {
        const slot = index === 10 ? 0 : index === 50 ? 1 : 2;
        return reply(`$prepend-history-reply-${slot}:example.invalid`, prependedQuoted[slot]!);
      }
      return filler(index, "prepend-history");
    });
    const grown = stackedGeometry([...older, ...initial], 600, 0);
    Object.assign(geometry.rects, grown.rects);
    const timeline = screen.getByTestId("timeline-view");
    const shift = older.length * ROW_HEIGHT;
    Object.defineProperty(timeline, "scrollHeight", {
      value: grown.scrollHeight,
      configurable: true
    });
    const scrollTopBefore = timeline.scrollTop;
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
    if (timeline.scrollTop === scrollTopBefore) timeline.scrollTop = scrollTopBefore + shift;
    timeline.dispatchEvent(new Event("scroll"));
    await settle();

    expect(mountedRow(visibleReply), "the visible reply stays mounted").not.toBeNull();
    expect(inMeasuredViewport(geometry, visibleReply), "the reply stays on screen").toBe(true);
    expect(
      view.requested().filter((id) => id === SHARED_QUOTED),
      "the shift of indices does not re-request the visible quote"
    ).toEqual([SHARED_QUOTED]);
    expectFails2545("no thumbnail request for prepended history above the viewport", () =>
      expect(
        view.requested().filter((id) => prependedQuoted.includes(id)),
        "no thumbnail request for prepended history above the viewport"
      ).toEqual([])
    );
  });
});
