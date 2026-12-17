import { expect, test, type Page } from "@playwright/test";

import {
  gotoReadyShell,
  seedTimelineItems
} from "./support/basicOperations";
import {
  installResourceLedger,
  resourceSnapshot,
  type ResourceSnapshot
} from "./support/resourceLedger";
import { layoutBudgetItem } from "./support/roomSwitch";

/**
 * #2545 stage 1 — "reproduce before changing code".
 *
 * One room, one mounted shell, a real measured viewport and synthetic rows.
 * Two replies near the live edge quote the same image; three replies far up in
 * history quote distinct images. The spec walks the five transitions of the
 * issue's "First failing test to write" table and asserts every release point
 * while the shell is still mounted — never at global teardown.
 *
 * Expected failure: the current implementation requests quote thumbnails for
 * the whole resident projection, keeps a row's thumbnail attached while the row
 * sits in overscan, and reattaches a thumbnail state that landed while no row
 * consumed it. The test is marked `test.fail` until #2545 lands the lifetime
 * redesign; `KOUSHI_2545_UNSKIP=1` runs it as an ordinary test so the failing
 * assertions are printed. Each transition uses soft assertions so one run
 * reports every transition that does not hold yet, not only the first.
 */

const UNSKIP = process.env.KOUSHI_2545_UNSKIP === "1";

const VIEWPORT = { width: 1280, height: 800 } as const;
const TOTAL_ROWS = 300;

const SHARED_QUOTED_ID = "$lifetime-shared-picture:example.invalid";
const REPLY_FIRST_ID = "$lifetime-reply-first:example.invalid";
const REPLY_SECOND_ID = "$lifetime-reply-second:example.invalid";
const OFFSCREEN_QUOTED_IDS = [
  "$lifetime-offscreen-picture-0:example.invalid",
  "$lifetime-offscreen-picture-1:example.invalid",
  "$lifetime-offscreen-picture-2:example.invalid"
] as const;
const OFFSCREEN_REPLY_IDS = [
  "$lifetime-offscreen-reply-0:example.invalid",
  "$lifetime-offscreen-reply-1:example.invalid",
  "$lifetime-offscreen-reply-2:example.invalid"
] as const;
/** Row indices (oldest first) of the distinct offscreen quotes. */
const OFFSCREEN_REPLY_INDEX = [40, 42, 44] as const;
/**
 * The second reply sits directly above the first, which is the newest row. At
 * the measured 1280x800 window the second reply starts partially visible (its
 * top is clipped) and stays visible after the first one leaves the viewport.
 */
const REPLY_SECOND_INDEX = TOTAL_ROWS - 2;
const REPLY_FIRST_INDEX = TOTAL_ROWS - 1;

const THUMBNAIL_URL = "data:image/gif;base64,R0lGODlhAQABAAD/ACwAAAAAAQABAAACADs=";
/** A thumbnail state that lands while no row consumes it (an earlier completion). */
const STALE_THUMBNAIL_URL =
  "data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' width='4' height='3'/%3E";
const ORIGINAL_SOURCE_REF = "download/lifetime-shared-original";
const VIEWER_LEASE_ID = 2545;
const SAVE_LEASE_ID = 2546;

const LIFETIME_REFS = "__lifetime2545Refs";

function quoteOf(eventId: string, senderLabel: string) {
  return {
    event_id: eventId,
    sender: "@harness-alice:example.invalid",
    sender_label: senderLabel,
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

function replyItem(eventId: string, index: number, quotedEventId: string, senderLabel: string) {
  return {
    ...(layoutBudgetItem(eventId, index) as Record<string, unknown>),
    body: `Lifetime reply ${index}`,
    in_reply_to_event_id: quotedEventId,
    reply_quote: quoteOf(quotedEventId, senderLabel)
  };
}

function timelineItems(): unknown[] {
  return Array.from({ length: TOTAL_ROWS }, (_, index) => {
    const offscreen = OFFSCREEN_REPLY_INDEX.indexOf(index as (typeof OFFSCREEN_REPLY_INDEX)[number]);
    if (offscreen >= 0) {
      return replyItem(
        OFFSCREEN_REPLY_IDS[offscreen]!,
        index,
        OFFSCREEN_QUOTED_IDS[offscreen]!,
        `Offscreen Sender ${offscreen}`
      );
    }
    if (index === REPLY_SECOND_INDEX) {
      return replyItem(REPLY_SECOND_ID, index, SHARED_QUOTED_ID, "Harness Alice");
    }
    if (index === REPLY_FIRST_INDEX) {
      return replyItem(REPLY_FIRST_ID, index, SHARED_QUOTED_ID, "Harness Alice");
    }
    return layoutBudgetItem(`$lifetime-filler-${index}:example.invalid`, index);
  });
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

/**
 * Move the timeline's own scroll container by `deltaPx` (negative is toward
 * older history). The wheel event marks reader intent; the scrollTop write is
 * the controlled transition, so it also works while a modal dialog keeps real
 * wheel input away from the background timeline.
 */
async function scrollTimelineBy(page: Page, deltaPx: number): Promise<void> {
  await page.evaluate(async (delta) => {
    const container = document.querySelector<HTMLElement>("[data-testid=timeline-view]")!;
    container.dispatchEvent(new WheelEvent("wheel", { bubbles: true, deltaY: delta }));
    container.scrollTop = Math.max(0, container.scrollTop + delta);
    container.dispatchEvent(new Event("scroll", { bubbles: true }));
    await new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)));
  }, deltaPx);
  await settleFrames(page, 2);
}

/** Scroll until the row's top is `gapPx` below the viewport's bottom edge. */
async function scrollRowBelowViewport(page: Page, eventId: string, gapPx = 8): Promise<void> {
  const delta = await page.evaluate(
    ({ id, gap }) => {
      const container = document.querySelector<HTMLElement>("[data-testid=timeline-view]")!;
      const row = container.querySelector<HTMLElement>(`[data-item-id="${CSS.escape(id)}"]`)!;
      return container.getBoundingClientRect().bottom - row.getBoundingClientRect().top + gap;
    },
    { id: eventId, gap: gapPx }
  );
  await scrollTimelineBy(page, -Math.ceil(delta));
}

type RowViewport = { mounted: boolean; inViewport: boolean };

async function rowViewport(page: Page, eventId: string): Promise<RowViewport> {
  return page.evaluate((id) => {
    const container = document.querySelector<HTMLElement>("[data-testid=timeline-view]")!;
    const row = container.querySelector<HTMLElement>(`[data-item-id="${CSS.escape(id)}"]`);
    if (!row) return { mounted: false, inViewport: false };
    const viewport = container.getBoundingClientRect();
    const rect = row.getBoundingClientRect();
    return {
      mounted: true,
      inViewport: rect.bottom > viewport.top && rect.top < viewport.bottom
    };
  }, eventId);
}

async function mountedRowIds(page: Page): Promise<string[]> {
  return page.evaluate(() =>
    Array.from(
      document.querySelectorAll<HTMLElement>("[data-testid=timeline-view] .timeline-item-frame")
    ).map((frame) => frame.getAttribute("data-frame-item-id") ?? "")
  );
}

/** The quote thumbnail slot of one row: its box and the image source it shows, if any. */
async function quoteSlot(
  page: Page,
  eventId: string
): Promise<{ height: number; width: number; imageSrc: string | null } | null> {
  return page.evaluate((id) => {
    const row = document.querySelector<HTMLElement>(`[data-item-id="${CSS.escape(id)}"]`);
    const slot = row?.querySelector<HTMLElement>(".reply-quote-thumbnail");
    if (!slot) return null;
    const rect = slot.getBoundingClientRect();
    const image = slot.querySelector<HTMLImageElement>("img");
    const src = image?.getAttribute("src");
    return { height: rect.height, width: rect.width, imageSrc: src ? src : null };
  }, eventId);
}

async function quoteRequests(page: Page): Promise<string[]> {
  return page.evaluate(() =>
    window.__harness
      .invocationsOf("request_reply_quote_thumbnail")
      .map((invocation) => String(invocation.args.quotedEventId))
  );
}

async function invocationArgs(page: Page, command: string): Promise<Record<string, unknown>[]> {
  return page.evaluate(
    (cmd) => window.__harness.invocationsOf(cmd).map((invocation) => invocation.args),
    command
  );
}

/** Publish quote-thumbnail and original-download states as Core would. */
async function publishMediaStates(
  page: Page,
  thumbnails: Record<string, string>,
  originals: Record<string, string>
): Promise<void> {
  await page.evaluate(
    ({ thumbnailRefs, originalRefs }) => {
      const snapshot = window.__harness.currentSnapshot();
      const replyQuoteThumbnails = { ...snapshot.state.ui.timeline.reply_quote_thumbnails };
      for (const [eventId, sourceRef] of Object.entries(thumbnailRefs)) {
        replyQuoteThumbnails[eventId] = {
          kind: "ready",
          source_ref: sourceRef,
          width: 480,
          height: 360,
          mime_type: "image/gif"
        };
      }
      const mediaDownloads = { ...snapshot.state.ui.timeline.media_downloads };
      for (const [eventId, sourceRef] of Object.entries(originalRefs)) {
        mediaDownloads[eventId] = {
          kind: "ready",
          source_ref: sourceRef,
          width: 640,
          height: 480,
          mime_type: "image/png"
        };
      }
      window.__harness.setSnapshot({
        ...snapshot,
        state: {
          ...snapshot.state,
          ui: {
            ...snapshot.state.ui,
            timeline: {
              ...snapshot.state.ui.timeline,
              reply_quote_thumbnails: replyQuoteThumbnails,
              media_downloads: mediaDownloads
            }
          }
        }
      });
      window.__harness.pushStateUpdate();
    },
    { thumbnailRefs: thumbnails, originalRefs: originals }
  );
  await settleFrames(page, 2);
}

/** Keep weak references to the row instances so their release can be proven. */
async function rememberRowInstances(page: Page, eventIds: readonly string[]): Promise<void> {
  await page.evaluate(
    ({ ids, key }) => {
      const refs: WeakRef<Element>[] = [];
      for (const id of ids) {
        const row = document.querySelector<HTMLElement>(`[data-item-id="${CSS.escape(id)}"]`);
        if (!row) continue;
        refs.push(new WeakRef(row));
        for (const element of Array.from(row.querySelectorAll("*"))) {
          refs.push(new WeakRef(element));
        }
      }
      (window as unknown as Record<string, unknown>)[key] = refs;
    },
    { ids: eventIds, key: LIFETIME_REFS }
  );
}

async function survivingRowInstances(page: Page): Promise<string[]> {
  const session = await page.context().newCDPSession(page);
  try {
    // Twice: the first pass can only finalize what the second then collects.
    await session.send("HeapProfiler.collectGarbage");
    await session.send("HeapProfiler.collectGarbage");
  } finally {
    await session.detach();
  }
  // Element names only (tag and class), never text: the evidence stays synthetic.
  return page.evaluate(
    (key) =>
      ((window as unknown as Record<string, WeakRef<Element>[]>)[key] ?? []).flatMap((ref) => {
        const element = ref.deref();
        if (!element) return [];
        const className = typeof element.className === "string" ? element.className : "";
        return [`${element.tagName.toLowerCase()}${className ? `.${className.split(/\s+/).join(".")}` : ""}`];
      }),
    LIFETIME_REFS
  );
}

function expectNoMoreThan(
  label: string,
  current: ResourceSnapshot,
  baseline: ResourceSnapshot,
  fields: readonly (keyof ResourceSnapshot)[]
): void {
  for (const field of fields) {
    expect.soft(current[field], `${label}: ${field}`).toBeLessThanOrEqual(baseline[field]);
  }
}

test.describe("#2545 timeline resource lifetimes within one room", () => {
  test.beforeEach(async ({ page }) => {
    await page.setViewportSize(VIEWPORT);
    await page.emulateMedia({ reducedMotion: "reduce" });
    await installResourceLedger(page);
    await gotoReadyShell(page);
  });

  test("scrolling releases offscreen quote work without a room change or teardown", async ({
    page,
    browserName
  }) => {
    test.skip(browserName !== "chromium", "the GC probe uses the Chromium DevTools protocol");
    test.fail(
      !UNSKIP,
      "TODO(#2545): the timeline keeps quote work for resident and overscan rows; " +
        "run with KOUSHI_2545_UNSKIP=1 to see the failing assertions"
    );

    await page.evaluate(() => window.__harness.clearInvocations());
    await seedTimelineItems(page, timelineItems());
    await settleFrames(page, 6);

    // ---------------------------------------------------------------------
    // Setup: both shared replies on screen, the distinct quotes unmounted.
    // ---------------------------------------------------------------------
    for (const id of [REPLY_FIRST_ID, REPLY_SECOND_ID]) {
      expect(await rowViewport(page, id), `${id} starts on screen`).toEqual({
        mounted: true,
        inViewport: true
      });
    }
    for (const id of OFFSCREEN_REPLY_IDS) {
      expect((await rowViewport(page, id)).mounted, `${id} starts outside the mounted range`).toBe(
        false
      );
    }

    await expect
      .poll(async () => (await quoteRequests(page)).filter((id) => id === SHARED_QUOTED_ID).length)
      .toBeGreaterThan(0);
    await settleFrames(page, 4);
    const initialRequests = await quoteRequests(page);
    expect
      .soft(
        initialRequests.filter((id) => id === SHARED_QUOTED_ID),
        "the two on-screen replies share one thumbnail request"
      )
      .toEqual([SHARED_QUOTED_ID]);
    expect
      .soft(
        initialRequests.filter((id) => (OFFSCREEN_QUOTED_IDS as readonly string[]).includes(id)),
        "no thumbnail request for quotes outside the mounted range"
      )
      .toEqual([]);

    await publishMediaStates(page, { [SHARED_QUOTED_ID]: THUMBNAIL_URL }, {
      [SHARED_QUOTED_ID]: ORIGINAL_SOURCE_REF
    });
    for (const id of [REPLY_FIRST_ID, REPLY_SECOND_ID]) {
      await expect.poll(async () => (await quoteSlot(page, id))?.imageSrc).toBe(THUMBNAIL_URL);
    }
    const firstSlotBefore = (await quoteSlot(page, REPLY_FIRST_ID))!;
    const baseline = await resourceSnapshot(page);

    // ---------------------------------------------------------------------
    // Transition 1: the first reply leaves the viewport but stays mounted.
    // ---------------------------------------------------------------------
    const mountedBefore = await mountedRowIds(page);
    await scrollRowBelowViewport(page, REPLY_FIRST_ID);
    expect(await rowViewport(page, REPLY_FIRST_ID), "first reply is in overscan").toEqual({
      mounted: true,
      inViewport: false
    });
    expect(await rowViewport(page, REPLY_SECOND_ID), "second reply is still visible").toEqual({
      mounted: true,
      inViewport: true
    });
    const mountedAfter = await mountedRowIds(page);
    console.log(
      `lifetime_2545 transition=1 mounted_before=${mountedBefore.length}` +
        ` mounted_after=${mountedAfter.length}` +
        ` mounted_range_unchanged=${JSON.stringify(mountedBefore) === JSON.stringify(mountedAfter)}`
    );
    const firstSlotInOverscan = await quoteSlot(page, REPLY_FIRST_ID);
    expect(firstSlotInOverscan, "the overscan row keeps a quote shell").not.toBeNull();
    expect
      .soft(firstSlotInOverscan?.height, "the overscan shell keeps its height")
      .toBeCloseTo(firstSlotBefore.height, 1);
    expect
      .soft(firstSlotInOverscan?.width, "the overscan shell keeps its width")
      .toBeCloseTo(firstSlotBefore.width, 1);
    expect
      .soft(
        firstSlotInOverscan?.imageSrc ?? null,
        "transition 1: the row that left the viewport released its thumbnail image"
      )
      .toBeNull();
    expect
      .soft((await quoteSlot(page, REPLY_SECOND_ID))?.imageSrc, "the second reply keeps it")
      .toBe(THUMBNAIL_URL);

    // ---------------------------------------------------------------------
    // Transition 2: open the original from the second reply, then scroll the
    // reply out while the modal viewer blocks background scrolling.
    // ---------------------------------------------------------------------
    await page.evaluate(() => {
      window.__harness.deferCommand("hold_downloaded_media");
      window.__harness.setCommandResponse("plugin:dialog|save", "/synthetic/lifetime-2545.png");
      window.__harness.setCommandResponse("default_media_save_path", "lifetime-2545.png");
      window.__harness.deferCommand("save_downloaded_media");
    });
    await page
      .locator(`[data-item-id="${REPLY_SECOND_ID}"]`)
      .getByRole("button", { name: "Open image from Harness Alice" })
      .click();
    const viewer = page.getByRole("dialog", { name: "Media viewer" });
    await expect(viewer).toBeVisible();
    await expect
      .poll(async () => (await invocationArgs(page, "hold_downloaded_media")).length)
      .toBe(1);
    expect((await invocationArgs(page, "hold_downloaded_media"))[0]).toMatchObject({
      sourceRef: ORIGINAL_SOURCE_REF
    });

    await scrollRowBelowViewport(page, REPLY_SECOND_ID);
    await expect(viewer).toBeVisible();
    expect(
      (await rowViewport(page, REPLY_SECOND_ID)).inViewport,
      "second reply left the viewport"
    ).toBe(false);
    for (const id of [REPLY_FIRST_ID, REPLY_SECOND_ID]) {
      const slot = await quoteSlot(page, id);
      expect
        .soft(slot?.imageSrc ?? null, `transition 2: ${id} no longer holds the thumbnail`)
        .toBeNull();
    }
    expect
      .soft(
        await invocationArgs(page, "release_downloaded_media"),
        "the viewer keeps its own access to the original"
      )
      .toEqual([]);

    // The save is accepted separately while the viewer is open.
    await viewer.getByRole("button", { name: /^Download / }).click();
    await expect
      .poll(async () => (await invocationArgs(page, "hold_downloaded_media")).length)
      .toBe(2);
    await page.evaluate(
      (lease) => window.__harness.resolveDeferredCommand("hold_downloaded_media", 1, lease),
      SAVE_LEASE_ID
    );
    await expect
      .poll(async () => (await invocationArgs(page, "save_downloaded_media")).length)
      .toBe(1);

    // ---------------------------------------------------------------------
    // Transition 3: scroll into unseen history until both replies leave
    // overscan. No row DOM, observers, element refs, listeners or scheduled
    // callbacks survive for those instances.
    // ---------------------------------------------------------------------
    await rememberRowInstances(page, [REPLY_FIRST_ID, REPLY_SECOND_ID]);
    for (let step = 0; step < 400; step += 1) {
      const target = await rowViewport(page, OFFSCREEN_REPLY_IDS[1]);
      if (target.inViewport) break;
      await scrollTimelineBy(page, -400);
    }
    expect(
      (await rowViewport(page, OFFSCREEN_REPLY_IDS[1])).inViewport,
      "the history excursion reached the distinct quotes"
    ).toBe(true);
    await settleFrames(page, 4);
    for (const id of [REPLY_FIRST_ID, REPLY_SECOND_ID]) {
      expect((await rowViewport(page, id)).mounted, `${id} left overscan`).toBe(false);
    }
    await page.evaluate(() => window.__resourceLedger.flushAnimationFrames());
    const inHistory = await resourceSnapshot(page);
    expect.soft(inHistory.detachedNodeListeners, "transition 3: listeners on removed rows").toBe(0);
    expect
      .soft(inHistory.detachedObserverTargets, "transition 3: observers on removed rows")
      .toBe(0);
    expect
      .soft(inHistory.animationFrames, "transition 3: scheduled frames")
      .toBeLessThanOrEqual(baseline.animationFrames);
    const survivors = await survivingRowInstances(page);
    console.log(
      `lifetime_2545 transition=3 surviving_row_elements=${survivors.length}` +
        ` sample=${JSON.stringify(survivors.slice(0, 8))}`
    );
    expect.soft(survivors, "transition 3: element refs of the removed rows").toEqual([]);

    // ---------------------------------------------------------------------
    // Transition 4: close the viewer. Its access is released, including the
    // acquisition that completes late; the accepted save finishes after it.
    // ---------------------------------------------------------------------
    await viewer.getByRole("button", { name: "Close media viewer" }).click();
    await expect(viewer).toBeHidden();
    await page.evaluate(
      (lease) => window.__harness.resolveDeferredCommand("hold_downloaded_media", 0, lease),
      VIEWER_LEASE_ID
    );
    await expect
      .poll(async () => (await invocationArgs(page, "release_downloaded_media")).map((a) => a.leaseId))
      .toContain(VIEWER_LEASE_ID);
    expect
      .soft(
        (await invocationArgs(page, "release_downloaded_media")).map((a) => a.leaseId),
        "transition 4: closing the viewer does not end the accepted save"
      )
      .not.toContain(SAVE_LEASE_ID);
    await page.evaluate(() =>
      window.__harness.resolveDeferredCommand("save_downloaded_media", 0, null)
    );
    await expect
      .poll(async () => (await invocationArgs(page, "release_downloaded_media")).map((a) => a.leaseId))
      .toContain(SAVE_LEASE_ID);

    // Diagnostic only: whether the row instances outlive the viewer, too.
    const survivorsAfterClose = await survivingRowInstances(page);
    console.log(
      `lifetime_2545 transition=4 surviving_row_elements=${survivorsAfterClose.length}`
    );

    // An earlier completion for the shared quote lands while no row consumes it.
    await publishMediaStates(page, { [SHARED_QUOTED_ID]: STALE_THUMBNAIL_URL }, {});
    const sharedRequestsBeforeReturn = (await quoteRequests(page)).filter(
      (id) => id === SHARED_QUOTED_ID
    ).length;

    // ---------------------------------------------------------------------
    // Transition 5: return to the same rows. The earlier completion cannot
    // reattach to the new instances; a cache hit is allowed after validation.
    // ---------------------------------------------------------------------
    for (let step = 0; step < 400; step += 1) {
      const target = await rowViewport(page, REPLY_FIRST_ID);
      if (target.inViewport) break;
      await scrollTimelineBy(page, 400);
    }
    await scrollTimelineBy(page, 100_000);
    await settleFrames(page, 4);
    for (const id of [REPLY_FIRST_ID, REPLY_SECOND_ID]) {
      expect(await rowViewport(page, id), `${id} is back on screen`).toEqual({
        mounted: true,
        inViewport: true
      });
      expect
        .soft(
          (await quoteSlot(page, id))?.imageSrc ?? null,
          `transition 5: ${id} does not reattach a completion from before it was mounted`
        )
        .not.toBe(STALE_THUMBNAIL_URL);
    }
    expect
      .soft(
        (await quoteRequests(page)).filter((id) => id === SHARED_QUOTED_ID).length,
        "transition 5: the returning rows issue a fresh demand to validate the thumbnail"
      )
      .toBeGreaterThan(sharedRequestsBeforeReturn);

    // A validated cache hit is fine.
    await publishMediaStates(page, { [SHARED_QUOTED_ID]: THUMBNAIL_URL }, {});
    for (const id of [REPLY_FIRST_ID, REPLY_SECOND_ID]) {
      await expect.poll(async () => (await quoteSlot(page, id))?.imageSrc).toBe(THUMBNAIL_URL);
    }

    // Back at the same viewport the live resources match the first visit.
    await page.evaluate(() => window.__resourceLedger.flushAnimationFrames());
    const returned = await resourceSnapshot(page);
    console.log(
      `lifetime_2545 baseline=${JSON.stringify(baseline)} returned=${JSON.stringify(returned)}`
    );
    expectNoMoreThan("returned to the same viewport", returned, baseline, [
      "resizeObservers",
      "intersectionObservers",
      "mutationObservers",
      "eventListeners",
      "detachedNodeListeners",
      "detachedObserverTargets",
      "objectUrls",
      "playingMedia"
    ]);
    expect.soft(returned.detachedNodeListeners).toBe(0);
    expect.soft(returned.detachedObserverTargets).toBe(0);
    // Still one room, one shell: nothing above was proven by a teardown.
    await expect(page.getByRole("main", { name: "Conversation timeline" })).toBeVisible();
  });
});
