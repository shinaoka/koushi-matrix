import { expect, test, type Page } from "@playwright/test";

import { gotoReadyShell, seedTimelineItems } from "./support/basicOperations";
import { layoutBudgetItem } from "./support/roomSwitch";

/**
 * #2545 stage 5 — "Prove bounds" for display demand.
 *
 * One room, one mounted shell, a fixed measured viewport. Every row is a reply
 * quoting its own image, so every visible row is a distinct quote consumer.
 * For 100, 1,000 and 10,000 rows the spec scrolls from the live edge through
 * the whole history and back without a room change, WebView reset or purge,
 * and checks at settled checkpoints that live demand (the harness's headless
 * Core stand-in) names only quotes of mounted rows and covers every fully
 * visible one, and that after returning to the same viewport the live grants,
 * the mounted rows and the timeline DOM equal the starting checkpoint's,
 * independent of the history scrolled through.
 */

const VIEWPORT = { width: 1280, height: 800 } as const;
const ROW_COUNTS = [100, 1_000, 10_000] as const;
/** Checkpoints sampled on the way through history, per run. */
const CHECKPOINTS = 12;

type DemandCounts = {
  views: number;
  liveGrants: number;
  grantedSources: string[];
};

type Checkpoint = {
  demand: DemandCounts;
  mountedRows: number;
  timelineDomNodes: number;
  /** Quoted sources of rows wholly inside the viewport. */
  fullyVisibleQuotes: string[];
  /** Quoted sources of every mounted row (visible or overscan). */
  mountedQuotes: string[];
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
  return position;
}

async function checkpoint(page: Page): Promise<Checkpoint> {
  return page.evaluate(() => {
    const harness = (
      window as unknown as {
        __harness: { displayDemandCounts(): DemandCounts };
      }
    ).__harness;
    const container = document.querySelector<HTMLElement>(
      "[data-testid=timeline-view]",
    )!;
    const viewport = container.getBoundingClientRect();
    const fullyVisibleQuotes: string[] = [];
    const mountedQuotes: string[] = [];
    const frames = container.querySelectorAll<HTMLElement>(
      ".timeline-item-frame",
    );
    for (const row of container.querySelectorAll<HTMLElement>(
      "[data-item-id]",
    )) {
      const id = row.getAttribute("data-item-id") ?? "";
      const match = /^\$bounds-reply-(\d+):example\.invalid$/.exec(id);
      if (!match) continue;
      const quoted = `$bounds-picture-${match[1]}:example.invalid`;
      mountedQuotes.push(quoted);
      const rect = row.getBoundingClientRect();
      if (
        rect.height > 0 &&
        rect.top >= viewport.top &&
        rect.bottom <= viewport.bottom
      ) {
        fullyVisibleQuotes.push(quoted);
      }
    }
    return {
      demand: harness.displayDemandCounts(),
      mountedRows: frames.length,
      timelineDomNodes: container.querySelectorAll("*").length,
      fullyVisibleQuotes: fullyVisibleQuotes.sort(),
      mountedQuotes: mountedQuotes.sort(),
    };
  });
}

/**
 * Poll until live demand has settled for the current viewport: every granted
 * source is a mounted row's quote and every fully visible row's quote is
 * granted. Returns the settled checkpoint.
 */
async function settledCheckpoint(
  page: Page,
  label: string,
): Promise<Checkpoint> {
  let last: Checkpoint | null = null;
  await expect
    .poll(
      async () => {
        last = await checkpoint(page);
        const mounted = new Set(last.mountedQuotes);
        const granted = new Set(last.demand.grantedSources);
        return {
          grantsOutsideMountedRows: last.demand.grantedSources.filter(
            (id) => !mounted.has(id),
          ),
          visibleWithoutGrant: last.fullyVisibleQuotes.filter(
            (id) => !granted.has(id),
          ),
          oneGrantPerSource:
            last.demand.liveGrants === last.demand.grantedSources.length,
          oneView: last.demand.views === 1,
        };
      },
      { message: label, timeout: 10_000 },
    )
    .toEqual({
      grantsOutsideMountedRows: [],
      visibleWithoutGrant: [],
      oneGrantPerSource: true,
      oneView: true,
    });
  return last!;
}

async function scrollThroughAndReturn(
  page: Page,
  rows: number,
): Promise<{ start: Checkpoint; returned: Checkpoint; peakGrants: number }> {
  await gotoReadyShell(page);
  await seedTimelineItems(page, boundsItems(rows));
  await settleFrames(page, 6);
  const startPosition = await scrollTimelineTo(page, "bottom");
  const start = await settledCheckpoint(page, `rows=${rows} start`);
  expect(
    start.fullyVisibleQuotes.length,
    "the start viewport shows quoting rows",
  ).toBeGreaterThan(0);
  expect(start.mountedQuotes, "the start viewport is the live edge").toContain(
    quotedId(rows - 1),
  );

  // Walk through history to the top in evenly spaced checkpoints.
  let peakGrants = start.demand.liveGrants;
  const grantedOnTheWay = new Set(start.demand.grantedSources);
  for (let step = CHECKPOINTS - 1; step >= 0; step -= 1) {
    const target =
      step === 0 ? "top" : Math.floor((startPosition * step) / CHECKPOINTS);
    await scrollTimelineTo(page, target);
    const reached = await settledCheckpoint(
      page,
      `rows=${rows} checkpoint=${step}`,
    );
    peakGrants = Math.max(peakGrants, reached.demand.liveGrants);
    for (const id of reached.demand.grantedSources) grantedOnTheWay.add(id);
    if (step === 0) {
      // Positive control: the walk really reached the oldest row.
      expect(
        reached.mountedQuotes,
        `rows=${rows}: the walk reached the top`,
      ).toContain(quotedId(0));
    }
    expect(
      reached.demand.liveGrants,
      `rows=${rows} checkpoint=${step}: demand never exceeds the mounted rows`,
    ).toBeLessThanOrEqual(reached.mountedRows);
  }

  // Positive control: demand moved with the viewport through history.
  expect(
    grantedOnTheWay.size,
    `rows=${rows}: demand followed the walk`,
  ).toBeGreaterThanOrEqual(Math.min(rows, CHECKPOINTS));

  // Return to the same viewport.
  await scrollTimelineTo(page, "bottom");
  const returned = await settledCheckpoint(page, `rows=${rows} returned`);
  console.log(
    `bounds_2545 rows=${rows} start_grants=${start.demand.liveGrants}` +
      ` returned_grants=${returned.demand.liveGrants} peak_grants=${peakGrants}` +
      ` mounted=${returned.mountedRows} dom=${returned.timelineDomNodes}`,
  );
  return { start, returned, peakGrants };
}

test.describe("#2545 display demand bounds", () => {
  test.beforeEach(async ({ page }) => {
    await page.setViewportSize(VIEWPORT);
    await page.emulateMedia({ reducedMotion: "reduce" });
  });

  test("live demand follows the viewport and returns to the same counts at 100, 1,000 and 10,000 rows", async ({
    page,
    browserName,
  }) => {
    test.skip(
      browserName !== "chromium",
      "the bounds walk is a Chromium layout spec",
    );
    test.setTimeout(240_000);
    const runs = [];
    for (const rows of ROW_COUNTS) {
      const run = await scrollThroughAndReturn(page, rows);
      // Back at the same viewport: exactly the starting consumers remain.
      expect(
        run.returned.demand.grantedSources,
        `rows=${rows}: the same quotes are granted`,
      ).toEqual(run.start.demand.grantedSources);
      expect(
        run.returned.mountedRows,
        `rows=${rows}: the same rows are mounted`,
      ).toBe(run.start.mountedRows);
      expect(
        run.returned.timelineDomNodes,
        `rows=${rows}: the timeline DOM returned to its start size`,
      ).toBeLessThanOrEqual(run.start.timelineDomNodes + 40);
      runs.push(run);
    }
    // Independent of the history scrolled through.
    const [small, , large] = runs;
    expect(large!.returned.demand.liveGrants).toBe(
      small!.returned.demand.liveGrants,
    );
    expect(large!.peakGrants).toBeLessThanOrEqual(small!.peakGrants + 2);
    expect(large!.returned.mountedRows).toBeLessThanOrEqual(
      small!.returned.mountedRows + 2,
    );
    expect(large!.returned.timelineDomNodes).toBeLessThanOrEqual(
      small!.returned.timelineDomNodes + 40,
    );
  });
});
