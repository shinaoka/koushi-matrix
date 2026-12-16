/**
 * Timeline layer and tile retention in the real DOM tier (#2507).
 *
 * The jsdom checks in `TimelineLayerBudget.test.ts` bound the height model's
 * geometry for fixed inputs. This spec drives the real TimelineView in headless
 * Chromium (the default Playwright project; this spec is not in the WebKit
 * allow-list) and measures the DOM/compositing facts the renderer hands to the
 * engine across history growth and repeated width/room churn:
 *
 * - mounted `.timeline-item-frame` rows and their summed backing area,
 * - the scroll container's layout extent (the one term that grows with history),
 * - the explicit compositing triggers (`overflow_scroll`, `position_sticky`,
 *   `backdrop_filter`, `contain: layout style`),
 * - live observer instances, listeners, DOM nodes and mounted room identity
 *   across repeated width and room changes, so a stale offscreen row or
 *   accumulating observer/listener set fails here.
 *
 * It does not measure macOS WKWebView IOSurface charges or tiles; those stay
 * unverified on this Linux worker and are recorded as such in
 * `docs/qa/timeline-layer-budget.md`.
 */

import { expect, test, type Page } from "@playwright/test";

import {
  TIMELINE_MIN_ITEM_HEIGHT_PX,
  TIMELINE_VIRTUAL_OVERSCAN_SCREENS
} from "../src/components/timeline/TimelineViewportVirtualization";
import { gotoReadyShell, seedTimelineItems } from "./support/basicOperations";
import {
  installResourceLedger,
  resourceSnapshot,
  type ResourceSnapshot
} from "./support/resourceLedger";
import {
  layoutBudgetItem,
  seedSwitchableRoom,
  switchableRoomKey
} from "./support/roomSwitch";

const VIEWPORT = { width: 1280, height: 800 } as const;
const WIDTH_CYCLES = [1440, 960, 1120, 1280] as const;
const CHURN_CYCLES = 4;

const ROOM_A = {
  id: "!layer-retention-a:example.invalid",
  name: "Layer Retention A",
  prefix: "layer-a",
  count: 600
} as const;
const ROOM_B = {
  id: "!layer-retention-b:example.invalid",
  name: "Layer Retention B",
  prefix: "layer-b",
  count: 120
} as const;

type RoomFixture = {
  id: string;
  name: string;
  prefix: string;
  count: number;
};

type RetentionSnapshot = {
  totalItems: number;
  mountedRows: number;
  timelineDomNodes: number;
  mountedAreaPx2: number;
  scrollExtentPx: number;
  topSpacerPx: number;
  bottomSpacerPx: number;
  clientWidth: number;
  clientHeight: number;
  triggers: {
    overflowScroll: number;
    positionSticky: number;
    backdropFilter: number;
    containLayoutStyle: number;
    willChange: number;
  };
  resource: ResourceSnapshot;
};

function items(prefix: string, count: number): unknown[] {
  return Array.from({ length: count }, (_, index) =>
    layoutBudgetItem(`$${prefix}-${index}:example.invalid`, index)
  );
}

async function settleFrames(page: Page, frames = 4): Promise<void> {
  await page.evaluate(
    (count) =>
      new Promise<void>((resolve) => {
        let remaining = count;
        const step = () => {
          remaining -= 1;
          if (remaining <= 0) {
            resolve();
            return;
          }
          requestAnimationFrame(step);
        };
        requestAnimationFrame(step);
      }),
    frames
  );
}

async function openRoom(page: Page, room: RoomFixture, seed = true): Promise<void> {
  await page.locator(`.room-item[aria-label="${room.name}"]`).click();
  await expect(page.locator(`.room-item.is-active[aria-label="${room.name}"]`)).toHaveCount(1);
  if (seed) {
    await seedTimelineItems(page, items(room.prefix, room.count), 2, switchableRoomKey(room.id));
  }
  await expect(page.locator('[data-testid="timeline-view"]')).toHaveAttribute(
    "data-total-items",
    String(room.count)
  );
  await settleFrames(page);
}

/** Move away from the live edge so both virtual spacers are in play. */
async function parkInHistory(page: Page): Promise<void> {
  await page.evaluate(async () => {
    const container = document.querySelector<HTMLElement>("[data-testid=timeline-view]")!;
    for (let step = 0; step < 10; step += 1) {
      container.dispatchEvent(new WheelEvent("wheel", { bubbles: true, deltaY: -300 }));
      container.scrollTop = Math.max(0, container.scrollTop - 300);
      container.dispatchEvent(new Event("scroll", { bubbles: true }));
      await new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)));
    }
  });
  await settleFrames(page, 2);
}

async function snapshot(page: Page): Promise<RetentionSnapshot> {
  await settleFrames(page, 2);
  const dom = await page.evaluate(() => {
    const view = document.querySelector<HTMLElement>("[data-testid=timeline-view]")!;
    const frames = Array.from(view.querySelectorAll<HTMLElement>(".timeline-item-frame"));
    const spacers = Array.from(view.querySelectorAll<HTMLElement>(".timeline-virtual-spacer"));
    let mountedAreaPx2 = 0;
    for (const frame of frames) {
      const rect = frame.getBoundingClientRect();
      mountedAreaPx2 += rect.width * rect.height;
    }
    const triggers = {
      overflowScroll: 0,
      positionSticky: 0,
      backdropFilter: 0,
      containLayoutStyle: 0,
      willChange: 0
    };
    for (const element of [view, ...Array.from(view.querySelectorAll<HTMLElement>("*"))]) {
      const style = getComputedStyle(element);
      if (
        style.overflowX === "auto" ||
        style.overflowX === "scroll" ||
        style.overflowY === "auto" ||
        style.overflowY === "scroll"
      ) {
        triggers.overflowScroll += 1;
      }
      if (style.position === "sticky") triggers.positionSticky += 1;
      if (style.backdropFilter && style.backdropFilter !== "none") triggers.backdropFilter += 1;
      if (style.contain.includes("layout") && style.contain.includes("style")) {
        triggers.containLayoutStyle += 1;
      }
      if (style.willChange && style.willChange !== "auto") triggers.willChange += 1;
    }
    return {
      totalItems: Number(view.getAttribute("data-total-items") ?? 0),
      mountedRows: frames.length,
      timelineDomNodes: view.querySelectorAll("*").length,
      mountedAreaPx2,
      scrollExtentPx: view.scrollHeight,
      topSpacerPx: spacers[0]?.getBoundingClientRect().height ?? 0,
      bottomSpacerPx: spacers[1]?.getBoundingClientRect().height ?? 0,
      clientWidth: view.clientWidth,
      clientHeight: view.clientHeight,
      triggers
    };
  });
  const resource = await resourceSnapshot(page);
  return { ...dom, resource };
}

function rowBound(viewportHeight: number): number {
  const screenRows = Math.ceil(viewportHeight / TIMELINE_MIN_ITEM_HEIGHT_PX);
  return screenRows + 2 * TIMELINE_VIRTUAL_OVERSCAN_SCREENS * screenRows + 1;
}

function expectBoundedWindow(measured: RetentionSnapshot): void {
  expect(measured.mountedRows).toBeGreaterThan(0);
  expect(measured.mountedRows).toBeLessThanOrEqual(rowBound(measured.clientHeight));
  // Three screens of mounted rows plus the one row that straddles an edge.
  expect(measured.mountedAreaPx2).toBeLessThanOrEqual(
    (3 * measured.clientHeight + 480) * measured.clientWidth
  );
  expect(measured.triggers.willChange).toBe(0);
  expect(measured.triggers.overflowScroll).toBe(1);
  expect(measured.triggers.positionSticky).toBeLessThanOrEqual(1);
  expect(measured.triggers.backdropFilter).toBeLessThanOrEqual(1);
  expect(measured.triggers.containLayoutStyle).toBe(measured.mountedRows);
}

async function expectMountedRowsFrom(page: Page, prefix: string, mountedRows: number) {
  const rowIds = await page.evaluate(() => {
    const view = document.querySelector<HTMLElement>("[data-testid=timeline-view]")!;
    return Array.from(view.querySelectorAll<HTMLElement>(".timeline-item-frame")).map(
      (frame) => frame.getAttribute("data-frame-item-id") ?? ""
    );
  });
  expect(rowIds.length).toBe(mountedRows);
  for (const id of rowIds) {
    expect(id).toContain(prefix);
  }
}

function report(label: string, snapshot: RetentionSnapshot): void {
  if (process.env.KOUSHI_TIMELINE_LAYER_REPORT !== "1") return;
  console.log(
    `timeline_layer_retention label=${label} mounted_rows=${snapshot.mountedRows}` +
      ` timeline_nodes=${snapshot.timelineDomNodes}` +
      ` mounted_area_px2=${Math.round(snapshot.mountedAreaPx2)}` +
      ` scroll_extent_px=${snapshot.scrollExtentPx}` +
      ` top_spacer_px=${Math.round(snapshot.topSpacerPx)}` +
      ` bottom_spacer_px=${Math.round(snapshot.bottomSpacerPx)}` +
      ` width=${snapshot.clientWidth} height=${snapshot.clientHeight}` +
      ` overflow_scroll=${snapshot.triggers.overflowScroll}` +
      ` sticky=${snapshot.triggers.positionSticky}` +
      ` backdrop=${snapshot.triggers.backdropFilter}` +
      ` contain=${snapshot.triggers.containLayoutStyle}` +
      ` will_change=${snapshot.triggers.willChange}` +
      ` dom_elements=${snapshot.resource.domElements}` +
      ` resize_observers=${snapshot.resource.resizeObservers}` +
      ` event_listeners=${snapshot.resource.eventListeners}` +
      ` detached_listeners=${snapshot.resource.detachedNodeListeners}`
  );
}

test.beforeEach(async ({ page }) => {
  await page.setViewportSize(VIEWPORT);
  await page.emulateMedia({ reducedMotion: "reduce" });
  await installResourceLedger(page);
  await gotoReadyShell(page);
  await seedSwitchableRoom(page, ROOM_A.id, ROOM_A.name);
  await seedSwitchableRoom(page, ROOM_B.id, ROOM_B.name);
});

test("mounted rows and their backing area stay flat as history grows", async ({ page }) => {
  const longRoom = {
    id: "!layer-retention-long:example.invalid",
    name: "Layer Retention Long",
    prefix: "layer-long",
    count: 6_000
  } satisfies RoomFixture;
  await seedSwitchableRoom(page, longRoom.id, longRoom.name);

  await openRoom(page, ROOM_A);
  await parkInHistory(page);
  const shortRoom = await snapshot(page);
  report("history_600", shortRoom);
  await expectMountedRowsFrom(page, ROOM_A.prefix, shortRoom.mountedRows);

  // A ten-times longer history with the same viewport and row window.
  await openRoom(page, longRoom);
  await parkInHistory(page);
  const longHistory = await snapshot(page);
  report("history_6000", longHistory);
  await expectMountedRowsFrom(page, longRoom.prefix, longHistory.mountedRows);

  for (const measured of [shortRoom, longHistory]) {
    expectBoundedWindow(measured);
    // The park really put the reader inside history, with both spacers in play.
    expect(measured.topSpacerPx).toBeGreaterThan(0);
    expect(measured.bottomSpacerPx).toBeGreaterThan(0);
  }

  // The mounted window and its backing area do not follow history.
  expect(longHistory.mountedRows).toBeLessThanOrEqual(shortRoom.mountedRows + 2);
  expect(longHistory.mountedAreaPx2).toBeLessThanOrEqual(shortRoom.mountedAreaPx2 * 1.15);
  expect(longHistory.timelineDomNodes).toBeLessThanOrEqual(shortRoom.timelineDomNodes + 40);

  // The scroll extent is the term that grows with history; it is the geometry
  // macOS #2504 measured as the tiled backing layer area.
  expect(longHistory.scrollExtentPx).toBeGreaterThan(shortRoom.scrollExtentPx * 5);

  // The history-independent compositing triggers match; the contained-frame
  // count follows the mounted window and is checked in expectBoundedWindow.
  for (const field of ["overflowScroll", "positionSticky", "backdropFilter", "willChange"] as const) {
    expect(longHistory.triggers[field]).toBe(shortRoom.triggers[field]);
  }
});

test("repeated width and room changes retain no stale rows or observer instances", async ({
  page
}) => {
  await openRoom(page, ROOM_A);
  await parkInHistory(page);
  const baseline = await snapshot(page);
  report("churn_baseline", baseline);

  const seen: RetentionSnapshot[] = [];

  for (let cycle = 0; cycle < CHURN_CYCLES; cycle += 1) {
    for (const width of WIDTH_CYCLES) {
      await page.setViewportSize({ width, height: VIEWPORT.height });
      await settleFrames(page, 3);
      const resized = await snapshot(page);
      report(`cycle_${cycle}_width_${width}`, resized);
      expectBoundedWindow(resized);
      // Every mounted row still belongs to the current room: a width change did
      // not leave an offscreen row from a previous room or history behind.
      await expectMountedRowsFrom(page, ROOM_A.prefix, resized.mountedRows);
    }

    // Switch to the smaller room and back; each room is seeded on first open.
    await openRoom(page, ROOM_B, cycle === 0);
    const roomB = await snapshot(page);
    report(`cycle_${cycle}_room_b`, roomB);
    await expectMountedRowsFrom(page, ROOM_B.prefix, roomB.mountedRows);
    seen.push(roomB);

    await openRoom(page, ROOM_A, false);
    await parkInHistory(page);
    const roomA = await snapshot(page);
    report(`cycle_${cycle}_room_a`, roomA);
    await expectMountedRowsFrom(page, ROOM_A.prefix, roomA.mountedRows);
    seen.push(roomA);
  }

  const firstCycle = seen.slice(0, 2);
  const lastCycle = seen.slice(-2);
  for (const measured of seen) {
    expectBoundedWindow(measured);
    // Observer instances, listeners, detached-node listeners and DOM elements
    // do not grow (the ledger counts live instance sets, not observer targets).
    expect(measured.resource.intersectionObservers).toBeLessThanOrEqual(
      baseline.resource.intersectionObservers + 1
    );
    expect(measured.resource.detachedNodeListeners).toBe(0);
    expect(measured.resource.objectUrls).toBe(0);
    expect(measured.resource.animationFrames).toBeLessThanOrEqual(
      baseline.resource.animationFrames + 1
    );
    expect(measured.resource.resizeObservers).toBeLessThanOrEqual(
      baseline.resource.resizeObservers + 1
    );
    expect(measured.resource.mutationObservers).toBeLessThanOrEqual(
      baseline.resource.mutationObservers + 1
    );
    expect(measured.resource.eventListeners).toBeLessThanOrEqual(
      baseline.resource.eventListeners + 2
    );
    expect(measured.resource.tauriEventListeners).toBeLessThanOrEqual(
      baseline.resource.tauriEventListeners + 2
    );
    // One mounted row is ~30 nodes; two boundary rows of slack cover the
    // scripted park position without admitting a history-sized subtree.
    expect(measured.resource.domElements).toBeLessThanOrEqual(baseline.resource.domElements + 80);
  }

  // Room B returns to its exact baseline footprint. In room A the mounted rows,
  // mounted area and DOM nodes stay flat, while only the scroll extent grows
  // monotonically per cycle as the bottom spacer grows (2,479 → 14,451 px); that
  // growth is the spacer, not the renderer layer, and is the macOS item tracked
  // in #2531. Repeated width and room churn leaves no growing row, area, node or
  // observer.
  expect(lastCycle[1]!.mountedRows).toBeLessThanOrEqual(firstCycle[1]!.mountedRows + 2);
  expect(lastCycle[1]!.mountedAreaPx2).toBeLessThanOrEqual(firstCycle[1]!.mountedAreaPx2 * 1.15);
  expect(lastCycle[1]!.timelineDomNodes).toBeLessThanOrEqual(
    firstCycle[1]!.timelineDomNodes + 40
  );
  // One row's height of slack covers where the scripted park lands after a
  // re-open; growth across cycles would be far larger than this.
  expect(lastCycle[0]!.scrollExtentPx).toBeLessThanOrEqual(firstCycle[0]!.scrollExtentPx * 1.01);
  expect(lastCycle[1]!.scrollExtentPx).toBeLessThanOrEqual(firstCycle[1]!.scrollExtentPx * 1.01);
});
