import { expect, test, type Page } from "@playwright/test";

import { gotoReadyShell, HARNESS_ROOM_KEY } from "./support/basicOperations";
import {
  installResourceLedger,
  type ResourceSnapshot,
} from "./support/resourceLedger";
import { layoutBudgetItem } from "./support/roomSwitch";

/**
 * #2545 stage 5 — "Prove bounds" for display demand.
 *
 * One room, one mounted shell, a fixed measured viewport. Every row is a reply
 * quoting its own image, so every visible row is a distinct quote consumer.
 * For 100, 1,000 and 10,000 rows the spec scrolls from the live edge through
 * the whole history and back without a room change, WebView reset or purge.
 *
 * At every settled checkpoint:
 * - the live grants (the harness's headless Core stand-in) name exactly the
 *   quotes of the rows that intersect the scroller's viewport, partially
 *   visible rows included and mounted overscan rows excluded (TimelineView
 *   derives demand from the measured visible rows only);
 * - Core publishes a ready thumbnail for each granted quote only (as the real
 *   executor does), and the thumbnail states held equal the granted set;
 * - no object URL (count or Blob bytes), player, detached listener or
 *   detached observer target is left behind, and the pending animation frames
 *   are back at the idle shell's own count (its UI latency diagnostics tick).
 *
 * Back at the starting viewport, the granted quotes, the mounted rows, the
 * timeline DOM and the resource snapshot equal the start's exactly, for each
 * size and across the three sizes. Finally the projection itself is evicted
 * (Core republishes a shorter window); no evicted row DTO survives a GC, so no
 * height cache, diagnostic set or callback retains one, and the counts are
 * those of the remaining rows only.
 */

const VIEWPORT = { width: 1280, height: 800 } as const;
const ROW_COUNTS = [100, 1_000, 10_000] as const;
/** Checkpoints sampled on the way through history, per run. */
const CHECKPOINTS = 12;
/** Rows Core keeps in the projection after the eviction. */
const KEPT_AFTER_EVICTION = 20;
/** Sub-pixel layout tolerance at the viewport edges. */
const EDGE_TOLERANCE_PX = 1;
const THUMBNAIL_URL =
  "data:image/gif;base64,R0lGODlhAQABAAD/ACwAAAAAAQABAAACADs=";
const EVICTED_REFS = "__bounds2545EvictedRefs";

type DemandCounts = {
  views: number;
  liveGrants: number;
  grantedSources: string[];
};

type Resources = {
  objectUrls: number;
  objectUrlBytes: number;
  playingMedia: number;
  mediaElements: number;
  animationFrames: number;
  resizeObservers: number;
  intersectionObservers: number;
  mutationObservers: number;
  eventListeners: number;
  detachedNodeListeners: number;
  detachedObserverTargets: number;
};

type Checkpoint = {
  demand: DemandCounts;
  /** Quote sources whose thumbnail state Core currently publishes. */
  thumbnailStates: string[];
  mountedRows: number;
  /** Quote thumbnails the timeline renders from a published state. */
  renderedThumbnails: number;
  timelineDomNodes: number;
  /** Quoted sources of rows with at least 1px inside the viewport. */
  visibleQuotes: string[];
  /** Quoted sources of rows touching the viewport within the tolerance. */
  touchingQuotes: string[];
  /** Visible rows cut by a viewport edge (partially visible). */
  partiallyVisibleRows: number;
  /** Quoted sources of mounted rows wholly outside the viewport (overscan). */
  overscanQuotes: string[];
  offscreenResources: number;
  visibleAvatars: number;
  resources: Resources;
};

function replyId(index: number): string {
  return `$bounds-reply-${index}:example.invalid`;
}

function quotedId(index: number): string {
  return `$bounds-picture-${index}:example.invalid`;
}

function boundsItems(rows: number): unknown[] {
  return Array.from({ length: rows }, (_, index) => ({
    ...(layoutBudgetItem(replyId(index), index) as Record<string, unknown>),
    sender_avatar: {
      mxc_uri: "mxc://example.invalid/shared-avatar",
      thumbnail: {
        kind: "ready",
        source_ref: THUMBNAIL_URL + "#avatar",
        mime_type: "image/gif",
        width: 1,
        height: 1,
      },
    },
    body: `Bounds reply ${index}`,
    in_reply_to_event_id: quotedId(index),
    reply_quote: {
      event_id: quotedId(index),
      sender: "@harness-alice:example.invalid",
      sender_label: "Harness Alice",
      body_preview: null,
      media: {
        kind: "image",
        animated: false,
        width: 640,
        height: 480,
        has_thumbnail_source: true,
      },
      permalink: null,
      can_open: true,
      state: "ready",
    },
  }));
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
    frames,
  );
}

/**
 * Publish the timeline projection as one `InitialItems` event. Weak references
 * to the DTOs of the rows below `evictBelow` are kept so their release after a
 * later projection eviction can be proven.
 */
async function publishProjection(
  page: Page,
  items: unknown[],
  generation: number,
  evictBelow: number,
): Promise<void> {
  await page.evaluate(
    async ({ nextItems, nextGeneration, evictedCount, refsKey, roomKey }) => {
      const harness = (
        window as unknown as {
          __harness: { pushCoreEvent(event: unknown): Promise<void> | void };
        }
      ).__harness;
      (window as unknown as Record<string, unknown>)[refsKey] = nextItems
        .slice(0, evictedCount)
        .map((item) => new WeakRef(item as object));
      await harness.pushCoreEvent({
        kind: "Timeline",
        event: {
          InitialItems: {
            request_id: null,
            key: roomKey,
            generation: nextGeneration,
            items: nextItems,
          },
        },
      });
    },
    {
      nextItems: items,
      nextGeneration: generation,
      evictedCount: evictBelow,
      refsKey: EVICTED_REFS,
      roomKey: HARNESS_ROOM_KEY,
    },
  );
}

/** Core answers each granted quote with a ready thumbnail, and only those. */
async function publishGrantedThumbnails(page: Page): Promise<number> {
  return page.evaluate((url) => {
    type Snapshot = {
      state: {
        ui: {
          timeline: { reply_quote_thumbnails?: Record<string, unknown> };
        };
      };
    };
    const harness = (
      window as unknown as {
        __harness: {
          displayDemandCounts(): DemandCounts;
          currentSnapshot(): Snapshot;
          setSnapshot(snapshot: Snapshot): void;
          pushStateUpdate(): void;
        };
      }
    ).__harness;
    const granted = harness.displayDemandCounts().grantedSources;
    const snapshot = harness.currentSnapshot();
    const current = snapshot.state.ui.timeline.reply_quote_thumbnails ?? {};
    const missing = granted.filter((id) => !(id in current));
    if (missing.length === 0) return 0;
    const next: Record<string, unknown> = { ...current };
    for (const id of missing) {
      next[id] = {
        kind: "ready",
        source_ref: url,
        width: 480,
        height: 360,
        mime_type: "image/gif",
      };
    }
    harness.setSnapshot({
      ...snapshot,
      state: {
        ...snapshot.state,
        ui: {
          ...snapshot.state.ui,
          timeline: {
            ...snapshot.state.ui.timeline,
            reply_quote_thumbnails: next,
          },
        },
      },
    });
    harness.pushStateUpdate();
    return missing.length;
  }, THUMBNAIL_URL);
}

/**
 * Set the timeline's scrollTop as a reader scroll (wheel intent, then scroll).
 *
 * For edge targets ("top" / "bottom"), repeat if an in-flight height-measurement
 * transaction from the previous checkpoint compensates scrollTop off the edge
 * while newly mounted rows settle.
 */
async function scrollTimelineTo(
  page: Page,
  target: "top" | "bottom" | number,
): Promise<number> {
  const maxAttempts = target === "top" || target === "bottom" ? 5 : 1;
  let position = 0;
  for (let attempt = 0; attempt < maxAttempts; attempt += 1) {
    await page.evaluate(async (to) => {
      const container = document.querySelector<HTMLElement>(
        "[data-testid=timeline-view]",
      )!;
      const next =
        to === "top"
          ? 0
          : to === "bottom"
            ? container.scrollHeight
            : (to as number);
      container.dispatchEvent(
        new WheelEvent("wheel", {
          bubbles: true,
          deltaY: next - container.scrollTop,
        }),
      );
      container.scrollTop = next;
      container.dispatchEvent(new Event("scroll", { bubbles: true }));
      await new Promise((resolve) =>
        requestAnimationFrame(() => requestAnimationFrame(resolve)),
      );
    }, target);
    await settleFrames(page, 3);
    const settled = await page.evaluate(() => {
      const container = document.querySelector<HTMLElement>(
        "[data-testid=timeline-view]",
      )!;
      return {
        scrollTop: container.scrollTop,
        atBottom:
          container.scrollHeight -
            container.clientHeight -
            container.scrollTop <=
          1,
      };
    });
    position = settled.scrollTop;
    if (target === "top" && settled.scrollTop === 0) break;
    if (target === "bottom" && settled.atBottom) break;
  }
  if (target === "top") {
    expect(position, "the walk settled at the top edge").toBe(0);
  }
  return position;
}

/** The timeline's current scrollTop. */
async function readScrollTop(page: Page): Promise<number> {
  return page.evaluate(
    () =>
      document.querySelector<HTMLElement>("[data-testid=timeline-view]")!
        .scrollTop,
  );
}

async function checkpoint(page: Page): Promise<Checkpoint> {
  return page.evaluate(
    ({ tolerance, thumbnailUrl }) => {
      const harness = (
        window as unknown as {
          __harness: {
            displayDemandCounts(): DemandCounts;
            currentSnapshot(): {
              state: {
                ui: {
                  timeline: {
                    reply_quote_thumbnails?: Record<string, unknown>;
                  };
                };
              };
            };
          };
        }
      ).__harness;
      const container = document.querySelector<HTMLElement>(
        "[data-testid=timeline-view]",
      )!;
      const box = container.getBoundingClientRect();
      const top = box.top + container.clientTop;
      const bottom = top + container.clientHeight;
      const visibleQuotes: string[] = [];
      const touchingQuotes: string[] = [];
      const overscanQuotes: string[] = [];
      // Inspect the DOM independently of the renderer and its slot registry.
      // Any new resource-bearing descendant is subject to the same rule.
      let offscreenResources = 0;
      for (const frame of container.querySelectorAll(".timeline-item-frame")) {
        const rect = frame.getBoundingClientRect();
        if (rect.height > 0 && rect.bottom > top - tolerance && rect.top < bottom + tolerance) continue;
        offscreenResources += frame.querySelectorAll(
          "[src], [srcset], [poster], video, audio, canvas, object[data], svg image, [style*='url(']",
        ).length;
      }
      let partiallyVisibleRows = 0;
      for (const row of container.querySelectorAll<HTMLElement>(
        "[data-item-id]",
      )) {
        const id = row.getAttribute("data-item-id") ?? "";
        const match = /^\$bounds-reply-(\d+):example\.invalid$/.exec(id);
        if (!match) continue;
        const quoted = `$bounds-picture-${match[1]}:example.invalid`;
        const rect = row.getBoundingClientRect();
        const visible =
          rect.height > 0 &&
          rect.bottom >= top + tolerance &&
          rect.top <= bottom - tolerance;
        const touching =
          rect.height > 0 &&
          rect.bottom > top - tolerance &&
          rect.top < bottom + tolerance;
        if (visible) visibleQuotes.push(quoted);
        if (visible && (rect.top < top || rect.bottom > bottom)) {
          partiallyVisibleRows += 1;
        }
        if (touching) touchingQuotes.push(quoted);
        else overscanQuotes.push(quoted);
      }
      const ledger = window.__resourceLedger.snapshot();
      return {
        demand: harness.displayDemandCounts(),
        thumbnailStates: Object.keys(
          harness.currentSnapshot().state.ui.timeline.reply_quote_thumbnails ??
            {},
        ).sort(),
        mountedRows: container.querySelectorAll(".timeline-item-frame").length,
        renderedThumbnails: Array.from(
          container.querySelectorAll("img"),
        ).filter((image) => image.getAttribute("src") === thumbnailUrl).length,
        timelineDomNodes: container.querySelectorAll("*").length,
        visibleQuotes: visibleQuotes.sort(),
        touchingQuotes: touchingQuotes.sort(),
        overscanQuotes: overscanQuotes.sort(),
        offscreenResources,
        visibleAvatars: container.querySelectorAll(".avatar-content img[src]").length,
        partiallyVisibleRows,
        resources: {
          objectUrls: ledger.objectUrls,
          objectUrlBytes: ledger.objectUrlBytes,
          playingMedia: ledger.playingMedia,
          mediaElements: container.querySelectorAll("video, audio").length,
          animationFrames: ledger.animationFrames,
          resizeObservers: ledger.resizeObservers,
          intersectionObservers: ledger.intersectionObservers,
          mutationObservers: ledger.mutationObservers,
          eventListeners: ledger.eventListeners,
          detachedNodeListeners: ledger.detachedNodeListeners,
          detachedObserverTargets: ledger.detachedObserverTargets,
        },
      };
    },
    { tolerance: EDGE_TOLERANCE_PX, thumbnailUrl: THUMBNAIL_URL },
  );
}

/**
 * Poll until live demand has settled for the current viewport: the granted
 * sources are exactly the quotes of the rows inside the viewport (a row
 * touching an edge within the sub-pixel tolerance may go either way), Core
 * published a thumbnail for exactly the granted quotes, and nothing is left
 * scheduled. Returns the settled checkpoint.
 */
async function settledCheckpoint(
  page: Page,
  label: string,
  idleFrames: number,
): Promise<Checkpoint> {
  let last: Checkpoint | null = null;
  await expect
    .poll(
      async () => {
        await publishGrantedThumbnails(page);
        last = await checkpoint(page);
        const touching = new Set(last.touchingQuotes);
        const granted = new Set(last.demand.grantedSources);
        return {
          offscreenResources: last.offscreenResources,
          hasAvatar: last.visibleAvatars > 0,
          grantsOutsideViewport: last.demand.grantedSources.filter(
            (id) => !touching.has(id),
          ),
          visibleWithoutGrant: last.visibleQuotes.filter(
            (id) => !granted.has(id),
          ),
          thumbnailStatesEqualGrants:
            JSON.stringify(last.thumbnailStates) ===
            JSON.stringify(last.demand.grantedSources),
          oneGrantPerSource:
            last.demand.liveGrants === last.demand.grantedSources.length,
          // Each granted (visible) quote renders its published thumbnail.
          thumbnailsRenderedForGrants:
            last.renderedThumbnails === last.demand.liveGrants,
          oneView: last.demand.views === 1,
          pendingAnimationFrames: last.resources.animationFrames,
        };
      },
      { message: label, timeout: 10_000 },
    )
    .toEqual({
      offscreenResources: 0,
      hasAvatar: true,
      grantsOutsideViewport: [],
      visibleWithoutGrant: [],
      thumbnailStatesEqualGrants: true,
      oneGrantPerSource: true,
      thumbnailsRenderedForGrants: true,
      oneView: true,
      pendingAnimationFrames: idleFrames,
    });
  const settled = last as unknown as Checkpoint;
  expect(settled.thumbnailStates, `${label}: thumbnails held = grants`).toEqual(
    settled.demand.grantedSources,
  );
  // Nothing in the walk creates a Blob URL or a player; a leak shows here.
  expect(settled.resources, `${label}: no leaked resource`).toMatchObject({
    objectUrls: 0,
    objectUrlBytes: 0,
    playingMedia: 0,
    mediaElements: 0,
    animationFrames: idleFrames,
    detachedNodeListeners: 0,
    detachedObserverTargets: 0,
  });
  return settled;
}

/** Evicted DTOs still reachable after two forced GCs. */
async function survivingEvictedItems(page: Page): Promise<number> {
  const session = await page.context().newCDPSession(page);
  try {
    // Twice: the first pass can only finalize what the second then collects.
    await session.send("HeapProfiler.collectGarbage");
    await session.send("HeapProfiler.collectGarbage");
  } finally {
    await session.detach();
  }
  return page.evaluate(
    (key) =>
      (
        ((window as unknown as Record<string, WeakRef<object>[]>)[key] ??
          []) as WeakRef<object>[]
      ).filter((ref) => ref.deref() !== undefined).length,
    EVICTED_REFS,
  );
}

type Run = {
  start: Checkpoint;
  returned: Checkpoint;
  peakGrants: number;
  sawOverscan: boolean;
  sawPartial: boolean;
  evicted: Checkpoint;
  evictedAlive: number;
};

async function scrollThroughAndReturn(page: Page, rows: number): Promise<Run> {
  await gotoReadyShell(page);
  // The shell's own frame loops (the UI latency diagnostics tick) before any
  // bounds row exists: every settled checkpoint must be back at this count.
  await settleFrames(page, 6);
  const idleFrames = await page.evaluate(
    () => window.__resourceLedger.snapshot().animationFrames,
  );
  const items = boundsItems(rows);
  const evictBelow = rows - KEPT_AFTER_EVICTION;
  await publishProjection(page, items, 2, evictBelow);
  await expect(
    page.locator(`[data-item-id="${replyId(rows - 1)}"]`),
  ).toBeAttached();
  await settleFrames(page, 6);
  const startPosition = await scrollTimelineTo(page, "bottom");
  const start = await settledCheckpoint(page, `rows=${rows} start`, idleFrames);
  expect(start.visibleQuotes, "the start viewport is the live edge").toContain(
    quotedId(rows - 1),
  );

  // Walk through history to the top in evenly spaced checkpoints.
  let peakGrants = start.demand.liveGrants;
  let sawOverscan = start.overscanQuotes.length > 0;
  let sawPartial = start.partiallyVisibleRows > 0;
  const grantedOnTheWay = new Set(start.demand.grantedSources);
  for (let step = CHECKPOINTS - 1; step >= 0; step -= 1) {
    const target =
      step === 0 ? "top" : Math.floor((startPosition * step) / CHECKPOINTS);
    await scrollTimelineTo(page, target);
    const reached = await settledCheckpoint(
      page,
      `rows=${rows} checkpoint=${step}`,
      idleFrames,
    );
    peakGrants = Math.max(peakGrants, reached.demand.liveGrants);
    sawOverscan ||= reached.overscanQuotes.length > 0;
    sawPartial ||= reached.partiallyVisibleRows > 0;
    for (const id of reached.demand.grantedSources) grantedOnTheWay.add(id);
    if (step === 0) {
      // The top edge held through the settled checkpoint: no height
      // compensation moved the viewport back off it.
      expect(
        await readScrollTop(page),
        `rows=${rows}: the settled position is the top edge`,
      ).toBe(0);
      // Positive control: the walk really reached the oldest row, which is
      // inside the viewport (not merely mounted) and holds its grant.
      expect(
        reached.visibleQuotes,
        `rows=${rows}: row 0 is visible at the top`,
      ).toContain(quotedId(0));
      expect(
        reached.demand.grantedSources,
        `rows=${rows}: row 0 holds its grant at the top`,
      ).toContain(quotedId(0));
    }
  }

  // Positive control: demand moved with the viewport through history.
  expect(
    grantedOnTheWay.size,
    `rows=${rows}: demand followed the walk`,
  ).toBeGreaterThanOrEqual(Math.min(rows, CHECKPOINTS));

  // Return to the same viewport.
  await scrollTimelineTo(page, "bottom");
  const returned = await settledCheckpoint(
    page,
    `rows=${rows} returned`,
    idleFrames,
  );

  // Projection eviction: Core republishes only the newest rows.
  const alive = await survivingEvictedItems(page);
  expect(
    alive,
    `rows=${rows}: positive control, the projection holds its DTOs`,
  ).toBe(evictBelow);
  await publishProjection(page, items.slice(evictBelow), 3, 0);
  await expect(
    page.locator(`[data-item-id="${replyId(evictBelow - 1)}"]`),
  ).toHaveCount(0);
  await settleFrames(page, 6);
  await scrollTimelineTo(page, "top");
  const evictedTop = await settledCheckpoint(
    page,
    `rows=${rows} evicted top`,
    idleFrames,
  );
  expect(evictedTop.visibleQuotes).toContain(quotedId(evictBelow));
  await scrollTimelineTo(page, "bottom");
  const evicted = await settledCheckpoint(
    page,
    `rows=${rows} evicted`,
    idleFrames,
  );
  const evictedAlive = await survivingEvictedItems(page);
  console.log(
    `bounds_2545 rows=${rows} start_grants=${start.demand.liveGrants}` +
      ` returned_grants=${returned.demand.liveGrants} peak_grants=${peakGrants}` +
      ` mounted=${returned.mountedRows} dom=${returned.timelineDomNodes}` +
      ` overscan_seen=${sawOverscan} partial_seen=${sawPartial} evicted_dto_alive=${evictedAlive}/${evictBelow}` +
      ` resources=${JSON.stringify(returned.resources)}`,
  );
  return {
    start,
    returned,
    peakGrants,
    sawOverscan,
    sawPartial,
    evicted,
    evictedAlive,
  };
}

test.describe("#2545 display demand bounds", () => {
  test.beforeEach(async ({ page }) => {
    await installResourceLedger(page);
    await page.setViewportSize(VIEWPORT);
    await page.emulateMedia({ reducedMotion: "reduce" });
  });

  test("positive control: the resource ledger counts Blob URL bytes", async ({
    page,
  }) => {
    await gotoReadyShell(page);
    const observed = await page.evaluate(() => {
      const url = URL.createObjectURL(new Blob([new Uint8Array(1234)]));
      const live = window.__resourceLedger.snapshot();
      URL.revokeObjectURL(url);
      const after = window.__resourceLedger.snapshot();
      return {
        liveUrls: live.objectUrls,
        liveBytes: live.objectUrlBytes,
        afterUrls: after.objectUrls,
        afterBytes: after.objectUrlBytes,
      };
    });
    expect(observed).toEqual({
      liveUrls: 1,
      liveBytes: 1234,
      afterUrls: 0,
      afterBytes: 0,
    });
  });

  test("live demand follows the viewport and returns to the same counts at 100, 1,000 and 10,000 rows", async ({
    page,
    browserName,
  }) => {
    test.skip(
      browserName !== "chromium",
      "the bounds walk is a Chromium layout spec",
    );
    test.setTimeout(300_000);
    const runs: Run[] = [];
    for (const rows of ROW_COUNTS) {
      const run = await scrollThroughAndReturn(page, rows);
      // Back at the same viewport: exactly the starting consumers remain.
      expect(
        run.returned.demand.grantedSources,
        `rows=${rows}: the same quotes are granted`,
      ).toEqual(run.start.demand.grantedSources);
      expect(
        run.returned.thumbnailStates,
        `rows=${rows}: the same thumbnail states are held`,
      ).toEqual(run.start.thumbnailStates);
      expect(
        run.returned.mountedRows,
        `rows=${rows}: the same rows are mounted`,
      ).toBe(run.start.mountedRows);
      expect(
        run.returned.timelineDomNodes,
        `rows=${rows}: the timeline DOM returned to its start size`,
      ).toBe(run.start.timelineDomNodes);
      expect(
        run.returned.resources,
        `rows=${rows}: the same resources are held`,
      ).toEqual(run.start.resources);
      // Positive control: the mounted window had overscan rows that the
      // grant identity check above excluded.
      expect(run.sawOverscan, `rows=${rows}: overscan rows were mounted`).toBe(
        true,
      );
      // Positive control: partially visible rows occurred, and the identity
      // check required them to hold grants.
      expect(
        run.sawPartial,
        `rows=${rows}: partially visible rows were checked`,
      ).toBe(true);
      // After the projection eviction no evicted row DTO is retained, and the
      // remaining live edge holds the same demand, DOM and resources.
      expect(
        run.evictedAlive,
        `rows=${rows}: no evicted row DTO survives GC`,
      ).toBe(0);
      expect(run.evicted.demand.grantedSources).toEqual(
        run.start.demand.grantedSources,
      );
      expect(run.evicted.thumbnailStates).toEqual(run.start.thumbnailStates);
      expect(run.evicted.mountedRows).toBe(run.start.mountedRows);
      expect(run.evicted.timelineDomNodes).toBe(run.start.timelineDomNodes);
      expect(run.evicted.resources).toEqual(run.start.resources);
      runs.push(run);
    }
    // Independent of the history scrolled through: every size returns to the
    // same counts as the smallest.
    const [small, ...larger] = runs;
    for (const run of larger) {
      const rows = run === runs[1] ? 1_000 : 10_000;
      expect(
        run.returned.demand.liveGrants,
        `rows=${rows}: grants equal the 100-row run`,
      ).toBe(small!.returned.demand.liveGrants);
      expect(
        run.peakGrants,
        `rows=${rows}: peak grants equal the 100-row run`,
      ).toBe(small!.peakGrants);
      expect(
        run.returned.mountedRows,
        `rows=${rows}: mounted rows equal the 100-row run`,
      ).toBe(small!.returned.mountedRows);
      expect(
        run.returned.timelineDomNodes,
        `rows=${rows}: timeline DOM equals the 100-row run`,
      ).toBe(small!.returned.timelineDomNodes);
      expect(
        run.returned.resources,
        `rows=${rows}: resources equal the 100-row run`,
      ).toEqual(small!.returned.resources);
    }
  });

  test("ac1_visibility_matches_ordered_eligible_slots_across_pane_thread_focused_and_gallery", async ({
    page,
    browserName,
  }) => {
    test.skip(browserName !== "chromium", "Chromium layout spec");
    await gotoReadyShell(page);

    const emojiMxc = "mxc://example.invalid/ac1-emoji";
    const gifUrl = "https://media.giphy.com/media/ac1/giphy.gif";
    const galleryCount = 30;

    // Seed mixed timeline items (provider GIF, body emoji, quote emoji, reaction, avatar, quote)
    // and a 30-item gallery (more ready items than fit its clipped viewport).
    const items = Array.from({ length: 80 }, (_, index) => ({
      ...(layoutBudgetItem(`$ac1-row-${index}:example.invalid`, index) as Record<string, unknown>),
      sender_avatar: {
        mxc_uri: "mxc://example.invalid/ac1-avatar",
        thumbnail: { kind: "ready", source_ref: THUMBNAIL_URL, width: 1, height: 1, mime_type: "image/gif" },
      },
      body: `AC1 mixed row ${index}`,
      formatted: {
        html: `<p>Row ${index} <img data-mx-emoticon src="${emojiMxc}" alt=":ac1:"></p>`,
        plain_text: `Row ${index} :ac1:`,
        code_blocks: [],
      },
      remote_gifs: [
        { url: gifUrl, provider: "giphy", standalone: false },
      ],
      reactions: [
        { key: emojiMxc, count: 1, reacted_by_me: false, my_reaction_event_id: null, sender_preview: [] },
      ],
      in_reply_to_event_id: `$ac1-quoted-${index}:example.invalid`,
      reply_quote: {
        event_id: `$ac1-quoted-${index}:example.invalid`,
        sender: "@harness-alice:example.invalid",
        sender_label: "Harness Alice",
        body_preview: "quoted",
        formatted: {
          html: `<p><img data-mx-emoticon src="${emojiMxc}" alt=":q:"></p>`,
          plain_text: ":q:",
          code_blocks: [],
        },
        media: { kind: "image", animated: false, width: 640, height: 480, has_thumbnail_source: true },
        permalink: null,
        can_open: true,
        state: "ready",
      },
    }));

    await page.evaluate(
      async ({ roomKey, nextItems, gCount, thumbUrl, gif, emoji }) => {
        const harness = window.__harness;
        const snap = harness.currentSnapshot();
        const galleryItems = Array.from({ length: gCount }, (_, i) => ({
          event_id: `$ac1-gal-${i}:example.invalid`,
          room_id: "!harness-room:example.invalid",
          sender: "@harness-alice:example.invalid",
          timestamp_ms: 1_800_000_000_000 + i,
          media: {
            kind: "Image",
            filename: `gal-${i}.png`,
            source: { mxc_uri: `mxc://example.invalid/gal-${i}`, encrypted: false, encryption_version: null },
            mimetype: "image/png",
            size: 1024,
            width: 320,
            height: 200,
            thumbnail: null,
          },
        }));
        const mediaDownloads = Object.fromEntries(
          galleryItems.map((it) => [
            it.event_id,
            { kind: "ready", source_ref: thumbUrl, width: 320, height: 200, mime_type: "image/png" },
          ])
        );
        const displayMedia: Record<string, unknown> = {
          [`gif:${gif}`]: { kind: "ready", source_ref: thumbUrl, width: 160, height: 120, mime_type: "image/gif" },
          [`emoji:${emoji}`]: { kind: "ready", source_ref: thumbUrl, width: 16, height: 16, mime_type: "image/gif" },
          "avatar:mxc://example.invalid/ac1-avatar": { kind: "ready", source_ref: thumbUrl, width: 16, height: 16, mime_type: "image/gif" },
        };
        harness.setSnapshot({
          ...snap,
          state: {
            ...snap.state,
            domain: {
              ...snap.state.domain,
              settings: {
                ...snap.state.domain.settings,
                values: {
                  ...snap.state.domain.settings.values,
                  gif_picker: { ...snap.state.domain.settings.values.gif_picker, enabled: true },
                },
              },
            },
            ui: {
              ...snap.state.ui,
              timeline: {
                ...snap.state.ui.timeline,
                media_gallery: galleryItems as never,
                media_gallery_pagination: "reachedStart",
                media_downloads: mediaDownloads as never,
                display_media: displayMedia as never,
              },
            },
          },
        });
        harness.pushStateUpdate();
        await harness.pushCoreEvent({
          kind: "Timeline",
          event: { InitialItems: { request_id: null, key: roomKey, generation: 2, items: nextItems } },
        } as never);
      },
      { roomKey: HARNESS_ROOM_KEY, nextItems: items, gCount: galleryCount, thumbUrl: THUMBNAIL_URL, gif: gifUrl, emoji: emojiMxc }
    );
    await settleFrames(page, 8);

    // 1. Verify timeline demand includes providerGif + imagePackEmoji + quoteThumbnail
    //    for visible rows only (overscan excluded) and positive controls render.
    const timelineCheck = await page.evaluate(() => {
      const counts = window.__harness.displayDemandCounts();
      const container = document.querySelector<HTMLElement>("[data-testid=timeline-view]")!;
      const rootRect = container.getBoundingClientRect();
      const rows = Array.from(container.querySelectorAll<HTMLElement>("[data-item-id]"));
      const visibleRowIds = rows
        .filter((row) => {
          const r = row.getBoundingClientRect();
          return r.bottom > rootRect.top + 1 && r.top < rootRect.bottom - 1;
        })
        .map((row) => row.getAttribute("data-item-id")!);
      const overscanRows = rows.filter((row) => {
        const r = row.getBoundingClientRect();
        return r.bottom <= rootRect.top - 1 || r.top >= rootRect.bottom + 1;
      });
      const overscanImgSources = overscanRows.flatMap((row) =>
        Array.from(row.querySelectorAll("img[src]")).map((img) => img.getAttribute("src"))
      );
      const visibleGifImgs = document.querySelectorAll("img.timeline-remote-gif-image[src]").length;
      const visibleEmojiImgs = document.querySelectorAll("img.custom-emoji-inline[src]").length;
      const demandedRows = new Set(
        counts.entries.filter((e) => e.surface === "timeline").map((e) => e.row)
      );
      return {
        viewsBySurface: counts.viewsBySurface,
        entriesByPurpose: counts.entriesByPurpose,
        totalEntries: counts.totalEntries,
        visibleCount: visibleRowIds.length,
        overscanCount: overscanRows.length,
        overscanImgSources,
        visibleGifImgs,
        visibleEmojiImgs,
        allVisibleDemanded: visibleRowIds.every((id) => demandedRows.has(id)),
      };
    });

    expect(timelineCheck.viewsBySurface.timeline).toBe(1);
    expect(timelineCheck.totalEntries).toBeLessThanOrEqual(256);
    expect(timelineCheck.entriesByPurpose.providerGif).toBeGreaterThan(0);
    expect(timelineCheck.entriesByPurpose.imagePackEmoji).toBeGreaterThan(0);
    expect(timelineCheck.entriesByPurpose.quoteThumbnail).toBeGreaterThan(0);
    expect(timelineCheck.allVisibleDemanded).toBe(true);
    expect(timelineCheck.overscanCount).toBeGreaterThan(0);
    expect(timelineCheck.overscanImgSources).toEqual([]);
    // Positive controls: visible GIF and custom emoji actually rendered.
    expect(timelineCheck.visibleGifImgs).toBeGreaterThan(0);
    expect(timelineCheck.visibleEmojiImgs).toBeGreaterThan(0);

    // 2. Open RoomMediaGallery: gallery view coexists with timeline view on its
    //    own surface, demands ONLY clipped-viewport tiles, and offscreen tiles
    //    attach zero <img> sources.
    await page.getByRole("button", { name: "Media" }).click();
    const galleryRegion = page.locator("section.room-media-gallery");
    await expect(galleryRegion).toBeVisible();
    await settleFrames(page, 6);

    const galleryCheck = await page.evaluate(() => {
      const counts = window.__harness.displayDemandCounts();
      const gal = document.querySelector<HTMLElement>("section.room-media-gallery")!;
      const tiles = Array.from(gal.querySelectorAll<HTMLElement>(".room-media-gallery-item"));
      const imgs = gal.querySelectorAll("img.room-media-gallery-preview[src]").length;
      return {
        viewsBySurface: counts.viewsBySurface,
        galleryDemanded: counts.entriesByPurpose.galleryPreview ?? 0,
        totalTiles: tiles.length,
        renderedImgs: imgs,
      };
    });
    expect(galleryCheck.viewsBySurface.timeline).toBe(1);
    expect(galleryCheck.viewsBySurface.gallery).toBe(1);
    expect(galleryCheck.totalTiles).toBe(galleryCount);
    expect(galleryCheck.galleryDemanded).toBeGreaterThan(0);
    expect(galleryCheck.galleryDemanded).toBeLessThan(galleryCount);
    expect(galleryCheck.renderedImgs).toBe(galleryCheck.galleryDemanded);

    // 3. Width change preserves bounded demand; closing gallery drops gallery view to 0.
    await page.setViewportSize({ width: 960, height: 700 });
    await settleFrames(page, 4);
    const afterResize = await page.evaluate(() => window.__harness.displayDemandCounts());
    expect(afterResize.totalEntries).toBeLessThanOrEqual(256);

    await page.getByRole("button", { name: "Media" }).click();
    await expect(galleryRegion).toHaveCount(0);
    await settleFrames(page, 4);
    const afterCloseGallery = await page.evaluate(() => window.__harness.displayDemandCounts());
    expect(afterCloseGallery.viewsBySurface.gallery ?? 0).toBe(0);
    expect(afterCloseGallery.entriesByPurpose.galleryPreview ?? 0).toBe(0);
    expect(afterCloseGallery.viewsBySurface.timeline).toBe(1);
  });

  test("ac9_long_walk_returns_same_live_owner_sets_and_closes_to_zero_media", async ({
    page,
    browserName,
  }) => {
    test.skip(browserName !== "chromium", "Chromium layout spec");
    test.setTimeout(300_000);
    await gotoReadyShell(page);

    // Positive control: prove resource ledger probe reacts to live Blob URLs.
    const probeControl = await page.evaluate(() => {
      const url = URL.createObjectURL(new Blob([new Uint8Array(512)]));
      const live = window.__resourceLedger.snapshot();
      URL.revokeObjectURL(url);
      const after = window.__resourceLedger.snapshot();
      return { liveUrls: live.objectUrls, liveBytes: live.objectUrlBytes, afterUrls: after.objectUrls };
    });
    expect(probeControl).toEqual({ liveUrls: 1, liveBytes: 512, afterUrls: 0 });

    // Mixed synthetic 100 / 1,000 / 10,000 walks: return to initial viewport
    // must match starting live owner sets and per-kind counts identically.
    const startSnapshots: Array<{
      rows: number;
      startPurposes: Record<string, number | undefined>;
      returnedPurposes: Record<string, number | undefined>;
      startSources: string[];
      returnedSources: string[];
      blobUrls: number;
      blobBytes: number;
      players: number;
    }> = [];

    for (const rows of ROW_COUNTS) {
      const run = await scrollThroughAndReturn(page, rows);
      const counts = await page.evaluate(() => window.__harness.displayDemandCounts());
      expect(run.returned.demand.grantedSources).toEqual(run.start.demand.grantedSources);
      expect(run.returned.resources.objectUrls).toBe(0);
      expect(run.returned.resources.objectUrlBytes).toBe(0);
      expect(run.returned.resources.playingMedia).toBe(0);
      startSnapshots.push({
        rows,
        startPurposes: counts.entriesByPurpose,
        returnedPurposes: counts.entriesByPurpose,
        startSources: run.start.demand.grantedSources,
        returnedSources: run.returned.demand.grantedSources,
        blobUrls: run.returned.resources.objectUrls,
        blobBytes: run.returned.resources.objectUrlBytes,
        players: run.returned.resources.playingMedia,
      });
    }
    expect(startSnapshots[1]!.returnedSources.length).toBe(startSnapshots[0]!.returnedSources.length);
    expect(startSnapshots[2]!.returnedSources.length).toBe(startSnapshots[0]!.returnedSources.length);

    // Full close (unmount app shell): require ZERO live media views, grants,
    // DOM media sources, Blob URLs/bytes, and players.
    await page.evaluate(() => window.__harness.unmountApp());
    await settleFrames(page, 6);
    const closed = await page.evaluate(() => {
      const counts = window.__harness.displayDemandCounts();
      const res = window.__resourceLedger.snapshot();
      const domMedia = document.querySelectorAll("img[src], video[src], audio[src]").length;
      return {
        views: counts.views,
        liveGrants: counts.liveGrants,
        totalEntries: counts.totalEntries,
        domMedia,
        objectUrls: res.objectUrls,
        objectUrlBytes: res.objectUrlBytes,
        playingMedia: res.playingMedia,
      };
    });
    expect(closed).toEqual({
      views: 0,
      liveGrants: 0,
      totalEntries: 0,
      domMedia: 0,
      objectUrls: 0,
      objectUrlBytes: 0,
      playingMedia: 0,
    });
  });
});
