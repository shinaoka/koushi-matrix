// @vitest-environment jsdom

import { describe, expect, it, vi } from "vitest";

import type { TimelineDisplayRow } from "../../domain/timelineDisplayProjection";
import type { TimelineItem } from "../../domain/coreEvents";
import {
  TIMELINE_ESTIMATED_ITEM_HEIGHT_PX,
  TIMELINE_VIRTUAL_OVERSCAN_SCREENS,
  buildTimelineHeightModel,
  calculateTimelineIndexRangeForPixels,
  calculateTimelineVirtualRange,
  scheduleTimelineFrame,
  timelineIndexAtOffset,
  timelineItemHeightAtIndex,
  timelineLiveEdgeScrollTop,
  timelineRangeIncludingIndex
} from "./TimelineViewportVirtualization";

/**
 * Headless layer-budget evidence for #2507.
 *
 * jsdom has no layout and no compositor, so this file measures the geometry the
 * compositor is handed — the mounted window, the virtual scroll extent and the
 * backing area those two imply — and asserts the invariants that keep scrolling
 * correct while the geometry changes. The macOS WebKit numbers (IOSurface bytes,
 * tiled backing layers, dirty graphics charge) are #2504's measurement, recorded
 * in `docs/qa/timeline-layer-budget.md`; none of them is produced here.
 *
 * Scope: these are fixed-input, steady-state geometry checks — one scroll
 * position per case, no scrolling, prepends or focus jumps in sequence. They
 * show that the mounted window and its modelled area are bounded for a given
 * history length and overscan; they are not a layer budget under churn, and
 * they do not bound what the compositor retains while the window moves. The
 * focus case below deliberately widens the window by 200 rows, i.e. it
 * documents an exception to the steady-state bound, not a guarantee of it.
 */

/** The #2504 comparison fixture: `1280x820` logical at `2x` Retina. */
const FIXTURE = {
  widthPx: 1280 * 2,
  viewportHeightPx: 820,
  scale: 2
} as const;

function rows(count: number): TimelineDisplayRow[] {
  return Array.from({ length: count }, (_, index) => ({
    row_id: `row-${index}`,
    item: {} as TimelineItem,
    content_event_id: null,
    activity_event_id: null,
    gap_id: null,
    content_timestamp_ms: null,
    display_timestamp_ms: null,
    kind: "event" as const
  }));
}

type MountedWindow = {
  mountedRows: number;
  mountedSpanPx: number;
  scrollExtentPx: number;
  /** Modelled backing area of the rows the compositor has to draw. */
  mountedAreaPx2: number;
  /** Geometry the overflow scroller hands to WebKit's tiling pass. */
  scrollAreaPx2: number;
  paddingTop: number;
  paddingBottom: number;
};

function mountedWindow(
  historyRows: readonly TimelineDisplayRow[],
  scrollTop: number,
  options: { overscanScreens?: number; measured?: ReadonlyMap<string, number> } = {}
): MountedWindow {
  const model = buildTimelineHeightModel(
    historyRows,
    options.measured ?? new Map(),
    TIMELINE_ESTIMATED_ITEM_HEIGHT_PX
  );
  const range = calculateTimelineVirtualRange({
    visibleItemsLength: historyRows.length,
    metrics: { scrollTop, clientHeight: FIXTURE.viewportHeightPx, listOffsetTop: 0 },
    model
  });
  const overscanScreens = options.overscanScreens ?? TIMELINE_VIRTUAL_OVERSCAN_SCREENS;
  const probe = calculateTimelineIndexRangeForPixels({
    visibleItemsLength: historyRows.length,
    metrics: { scrollTop, clientHeight: FIXTURE.viewportHeightPx, listOffsetTop: 0 },
    model,
    overscanScreens
  });
  const mountedSpanPx = probe.endIndex > probe.startIndex
    ? (model.offsets[probe.endIndex] ?? 0) - (model.offsets[probe.startIndex] ?? 0)
    : 0;
  return {
    mountedRows: probe.endIndex - probe.startIndex,
    mountedSpanPx,
    scrollExtentPx: model.totalHeight,
    mountedAreaPx2: mountedSpanPx * FIXTURE.widthPx,
    scrollAreaPx2: model.totalHeight * FIXTURE.widthPx,
    paddingTop: range.paddingTop,
    paddingBottom: range.paddingBottom
  };
}

function report(label: string, window: MountedWindow) {
  console.log(
    `timeline_layer_budget label=${label} mounted_rows=${window.mountedRows}` +
      ` mounted_span_px=${window.mountedSpanPx}` +
      ` scroll_extent_px=${window.scrollExtentPx}` +
      ` mounted_area_px2=${window.mountedAreaPx2}` +
      ` scroll_area_px2=${window.scrollAreaPx2}`
  );
}

describe("timeline layer budget (#2507): steady-state headless geometry", () => {
  it("bounds mounted rows and their backing area as history grows", () => {
    const histories = [147, 3_000, 30_000, 100_000];
    const windows = histories.map((count) => {
      const historyRows = rows(count);
      // Mid-history, where the window is entirely inside the modelled list.
      const window = mountedWindow(historyRows, Math.floor(count * 72 * 0.5));
      report(`history_${count}`, window);
      return window;
    });

    // The exact figures this file prints (and that
    // `docs/qa/timeline-layer-budget.md` §2 tabulates) are the fixture outputs;
    // the bounds below are what the code guarantees beyond them.
    for (const window of windows) {
      expect(window.mountedRows).toBe(35);
      expect(window.mountedSpanPx).toBe(2_520);
      expect(window.mountedAreaPx2).toBe(6_451_200);
      // #2504 measured 9–12 mounted rows on the real 3,000-row fixture.
      expect(window.mountedRows).toBeLessThanOrEqual(40);
      // A screen of overscan each side plus the viewport: three screens of
      // 820 px is the geometric ceiling for a row window that stays mounted.
      expect(window.mountedSpanPx).toBeLessThanOrEqual(3 * FIXTURE.viewportHeightPx + 480);
    }
    // The mounted window does not grow with history: the largest history mounts
    // no more rows than the smallest.
    expect(windows[3]!.mountedRows).toBeLessThanOrEqual(windows[0]!.mountedRows + 1);
    // Three screens of geometry plus the one row that straddles an edge.
    expect(windows[3]!.mountedAreaPx2).toBeLessThan(
      (3 * FIXTURE.viewportHeightPx + 480) * FIXTURE.widthPx
    );

    // The scroll extent is the one term that grows with history, and it grows
    // with rows, not with the mounted window. This is the geometry WebKit tiles;
    // #2504 measured it as `summed_layer_area_px2` (414,597,492 px² on the
    // 3,000-row fixture) dropping to 14,536,262 px² on leaving the room.
    for (const [index, count] of histories.entries()) {
      expect(windows[index]!.scrollExtentPx).toBe(count * TIMELINE_ESTIMATED_ITEM_HEIGHT_PX);
    }
    expect(windows[3]!.scrollAreaPx2 / windows[0]!.scrollAreaPx2).toBeCloseTo(100_000 / 147, 6);
  });

  it("trades one variable: an extra overscan screen adds 66% more mounted area", () => {
    const historyRows = rows(3_000);
    const scrollTop = 36_000;
    const oneScreen = mountedWindow(historyRows, scrollTop, { overscanScreens: 1 });
    const twoScreens = mountedWindow(historyRows, scrollTop, { overscanScreens: 2 });
    report("overscan_1", oneScreen);
    report("overscan_2", twoScreens);

    expect(TIMELINE_VIRTUAL_OVERSCAN_SCREENS).toBe(1);
    // Exact fixture outputs for both arms of the comparison.
    expect([oneScreen.mountedRows, oneScreen.mountedSpanPx]).toEqual([35, 2_520]);
    expect([twoScreens.mountedRows, twoScreens.mountedSpanPx]).toEqual([58, 4_176]);
    expect(twoScreens.mountedRows).toBeGreaterThan(oneScreen.mountedRows);
    // #1890 measured the reason one screen is enough: with one screen of
    // overscan no frame showed a non-empty spacer while the scroll frame
    // committed its window synchronously (16 such frames without it). Two
    // screens buy no coverage and mount 66% more rows, so the layer area that
    // follows the mounted window grows with it.
    expect(twoScreens.mountedSpanPx).toBeGreaterThan(oneScreen.mountedSpanPx * 1.5);
    // The overscan variable is the only difference: history and extent match.
    expect(twoScreens.scrollExtentPx).toBe(oneScreen.scrollExtentPx);
  });
});

describe("timeline geometry invariants (fixed inputs, not churn)", () => {
  it("keeps the mounted rows, both spacers and the model in one accounting identity", () => {
    const historyRows = rows(3_000);
    const model = buildTimelineHeightModel(
      historyRows,
      new Map(),
      TIMELINE_ESTIMATED_ITEM_HEIGHT_PX
    );
    for (const scrollTop of [0, 1_000, 36_000, 100_000, model.totalHeight - 820]) {
      const range = calculateTimelineVirtualRange({
        visibleItemsLength: historyRows.length,
        metrics: { scrollTop, clientHeight: FIXTURE.viewportHeightPx, listOffsetTop: 0 },
        model
      });
      let mounted = 0;
      for (let index = range.startIndex; index < range.endIndex; index += 1) {
        mounted += timelineItemHeightAtIndex(model, index);
      }
      // No gap and no overlap: the physical scroll height is always the model's.
      expect(range.paddingTop + mounted + range.paddingBottom).toBe(model.totalHeight);
    }
  });

  it("keeps a prepended history page anchored on the same row", () => {
    const older = rows(500).map((row, index) => ({ ...row, row_id: `old-${index}` }));
    const newer = rows(500);
    const measured = new Map<string, number>();
    for (const row of [...older, ...newer]) measured.set(row.row_id, 72);
    const before = buildTimelineHeightModel(newer, measured, TIMELINE_ESTIMATED_ITEM_HEIGHT_PX);
    const after = buildTimelineHeightModel(
      [...older, ...newer],
      measured,
      TIMELINE_ESTIMATED_ITEM_HEIGHT_PX
    );

    // The anchor is the row at the viewport top before pagination.
    const anchorScrollTop = 10_000;
    const anchorIndex = timelineIndexAtOffset(before.offsets, anchorScrollTop);
    const anchorRow = newer[anchorIndex]!;
    const anchorOffsetBefore = before.offsets[anchorIndex]!;

    // After the prepend that row sits one page lower, and the reader is moved by
    // exactly the page's height, so the same row is at the viewport top.
    const anchorOffsetAfter =
      after.offsets[older.length + anchorIndex]! - anchorOffsetBefore;
    expect(anchorOffsetAfter).toBe(500 * 72);
    const anchorAfter = timelineIndexAtOffset(
      after.offsets,
      anchorScrollTop + anchorOffsetAfter
    );
    expect([...older, ...newer][anchorAfter]!.row_id).toBe(anchorRow.row_id);
  });

  // Not a budget check: focusing a row 200 rows above the window widens the
  // mounted range by those 200 rows. This asserts the widened geometry is
  // exact, so the extra mounted area is accounted for rather than bounded.
  it("widens the window exactly to a focused target above it (unbounded by the budget)", () => {
    const historyRows = rows(3_000);
    const model = buildTimelineHeightModel(
      historyRows,
      new Map(),
      TIMELINE_ESTIMATED_ITEM_HEIGHT_PX
    );
    const range = calculateTimelineVirtualRange({
      visibleItemsLength: historyRows.length,
      metrics: { scrollTop: 36_000, clientHeight: FIXTURE.viewportHeightPx, listOffsetTop: 0 },
      model
    });
    const focusedIndex = range.startIndex - 200;
    const widened = timelineRangeIncludingIndex(model, range, focusedIndex);
    expect(widened.startIndex).toBe(focusedIndex);
    expect(widened.endIndex).toBe(range.endIndex);
    expect(widened.paddingTop).toBe(model.offsets[focusedIndex]);
  });

  it("pins the live edge at the bottom of the viewport", () => {
    const historyRows = rows(3_000);
    const model = buildTimelineHeightModel(
      historyRows,
      new Map(),
      TIMELINE_ESTIMATED_ITEM_HEIGHT_PX
    );
    const liveEdge = timelineLiveEdgeScrollTop(model, {
      scrollTop: 0,
      clientHeight: FIXTURE.viewportHeightPx,
      listOffsetTop: 48
    });
    expect(liveEdge).toBe(48 + model.totalHeight - FIXTURE.viewportHeightPx);

    const range = calculateTimelineVirtualRange({
      visibleItemsLength: historyRows.length,
      metrics: { scrollTop: liveEdge, clientHeight: FIXTURE.viewportHeightPx, listOffsetTop: 48 },
      model
    });
    expect(range.endIndex).toBe(historyRows.length);
    expect(range.paddingBottom).toBe(0);
  });

  it("commits at most one mounted-window frame per animation frame", () => {
    const frames: FrameRequestCallback[] = [];
    const requestAnimationFrame = vi
      .spyOn(window, "requestAnimationFrame")
      .mockImplementation((handler) => {
        frames.push(handler);
        return frames.length;
      });
    const setTimeout = vi.spyOn(window, "setTimeout");
    try {
      // A scroll frame that both the rAF and the timeout fallback reach must
      // commit once, not twice.
      const committed = vi.fn();
      const handle = scheduleTimelineFrame(committed);
      const [first] = frames;
      first?.(16);
      first?.(32);
      expect(committed).toHaveBeenCalledTimes(1);
      expect(setTimeout).toHaveBeenCalledTimes(1);
      handle.cancel();
      expect(committed).toHaveBeenCalledTimes(1);
    } finally {
      requestAnimationFrame.mockRestore();
      setTimeout.mockRestore();
    }
  });
});
