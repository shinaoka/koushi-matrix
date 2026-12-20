import { expect, test, type Page } from "@playwright/test";

import { gotoReadyShell, seedTimelineItems } from "./support/basicOperations";
import {
  installResourceLedger,
  resourceSnapshot,
  type RemovalFrame,
  type ResourceSnapshot
} from "./support/resourceLedger";
import { layoutBudgetItem } from "./support/roomSwitch";

/**
 * #2545 — timeline resource lifetimes within one room.
 *
 * One room, one mounted shell, a real measured viewport and synthetic rows.
 * Two replies near the live edge quote the same image; three replies far up in
 * history quote distinct images. The spec walks the five transitions of the
 * issue's "First failing test to write" table and asserts every release point
 * while the shell is still mounted — never at global teardown.
 *
 * Collect all failed claims so a run reports every broken release edge.
 */

const SHARED_QUOTED_ID = "$lifetime-shared-picture:example.invalid";
const OFFSCREEN_QUOTED_IDS = [
  "$lifetime-offscreen-picture-0:example.invalid",
  "$lifetime-offscreen-picture-1:example.invalid",
  "$lifetime-offscreen-picture-2:example.invalid"
] as const;
const THUMBNAIL_URL = "data:image/gif;base64,R0lGODlhAQABAAD/ACwAAAAAAQABAAACADs=";
/** A thumbnail state published while no row consumes it. */
const STALE_THUMBNAIL_URL =
  "data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' width='4' height='3'/%3E";
/**
 * Records named #2545 claims, each with the value it observed. Only an
 * assertion error is recorded as a claim failure; anything else (a crash, a
 * closed page) is rethrown.
 */
class Claims {
  private readonly outcomes: {
    id: string;
    observed: unknown;
    error: string | null;
  }[] = [];

  async check(id: string, observed: unknown, assertion: () => void | Promise<void>): Promise<void> {
    if (this.outcomes.some((outcome) => outcome.id === id)) {
      throw new Error(`duplicate #2545 claim: ${id}`);
    }
    try {
      await assertion();
      this.outcomes.push({ id, observed, error: null });
    } catch (error) {
      if ((error as { matcherResult?: unknown }).matcherResult === undefined) throw error;
      const message = String((error as Error).message)
        // eslint-disable-next-line no-control-regex
        .replace(/\u001b\[[0-9;]*m/g, "")
        .split("\n")
        .filter((line) => line.trim() !== "")
        .slice(0, 4)
        .join(" | ");
      this.outcomes.push({ id, observed, error: message });
    }
  }

  verify(): void {
    for (const outcome of this.outcomes) {
      console.log(
        `lifetime_2545 claim ${outcome.error === null ? "holds" : "fails"}: ${outcome.id}` +
          ` observed=${JSON.stringify(outcome.observed)}` +
          (outcome.error === null ? "" : ` -- ${outcome.error}`)
      );
    }
    const failing = this.outcomes.filter((outcome) => outcome.error !== null);
    expect(failing, "#2545 claims that do not hold").toEqual([]);
  }
}

const VIEWPORT = { width: 1280, height: 800 } as const;
const TOTAL_ROWS = 300;

const REPLY_FIRST_ID = "$lifetime-reply-first:example.invalid";
const REPLY_SECOND_ID = "$lifetime-reply-second:example.invalid";
const OFFSCREEN_REPLY_IDS = [
  "$lifetime-offscreen-reply-0:example.invalid",
  "$lifetime-offscreen-reply-1:example.invalid",
  "$lifetime-offscreen-reply-2:example.invalid"
] as const;
/** Row indices (oldest first) of the distinct offscreen quotes. */
const OFFSCREEN_REPLY_INDEX = [40, 42, 44] as const;
/**
 * The second reply sits directly above the first, which is the newest row; a
 * tall filler sits above both. At the measured 1280x800 window both replies
 * start on screen, and the second stays visible after the first one leaves
 * the viewport. The tall filler spans the top edge of the overscan both
 * before and after that scroll, so the mounted range does not change.
 */
const REPLY_SECOND_INDEX = TOTAL_ROWS - 2;
const REPLY_FIRST_INDEX = TOTAL_ROWS - 1;

const ORIGINAL_SOURCE_REF = "download/lifetime-shared-original";
const VIEWER_LEASE_ID = 2545;
const SAVE_LEASE_ID = 2546;
/** Acquired late while the viewer is still open and the reply is out of view. */
const LATE_VIEWER_LEASE_ID = 2547;
/** Acquired after the viewer closed, with the reply out of view. */
const LATE_AFTER_CLOSE_LEASE_ID = 2548;
/** The filler directly above the replies is tall enough to hold the overscan edge. */
const TALL_FILLER_INDEX = TOTAL_ROWS - 3;
const TALL_FILLER_LINES = 160;

/**
 * Modules that own the shell (the timeline viewport, scrolling and the app
 * harness), not a row. Animation frames they schedule are not row work.
 */
const SHELL_FRAME_OWNERS = [
  /^src\/components\/TimelineView\.tsx$/,
  /^src\/components\/timeline\/TimelineViewport[A-Za-z]*\.ts$/,
  /^src\/components\/composer\.tsx$/,
  /^src\/components\/WorkspaceRailEdge\.tsx$/,
  /^src\/app\//,
  /^src\/test\//
];

const LIFETIME_REFS = "__lifetime2545Refs";
const CONTROL_LOOPS = "__lifetime2545ControlLoops";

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
    sender_avatar: {
      mxc_uri: "mxc://example.invalid/row-avatar",
      thumbnail: { kind: "ready", source_ref: THUMBNAIL_URL, width: 1, height: 1, mime_type: "image/gif" }
    },
    body: `Lifetime reply ${index}`,
    in_reply_to_event_id: quotedEventId,
    reply_quote: quoteOf(quotedEventId, senderLabel)
  };
}

function timelineItems(): unknown[] {
  return Array.from({ length: TOTAL_ROWS }, (_, index) => {
    const offscreen = OFFSCREEN_REPLY_INDEX.indexOf(
      index as (typeof OFFSCREEN_REPLY_INDEX)[number]
    );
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
    if (index === TALL_FILLER_INDEX) {
      return {
        ...(layoutBudgetItem(`$lifetime-filler-${index}:example.invalid`, index) as Record<
          string,
          unknown
        >),
        body: Array.from(
          { length: TALL_FILLER_LINES },
          (_, line) => `Tall filler line ${line}`
        ).join("\n")
      };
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
    return {
      height: rect.height,
      width: rect.width,
      imageSrc: src ? src : null
    };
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
      const replyQuoteThumbnails = {
        ...snapshot.state.ui.timeline.reply_quote_thumbnails
      };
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
async function rememberRowInstances(page: Page, eventIds: readonly string[]): Promise<number> {
  return page.evaluate(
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
      return refs.length;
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
        return [
          `${element.tagName.toLowerCase()}${className ? `.${className.split(/\s+/).join(".")}` : ""}`
        ];
      }),
    LIFETIME_REFS
  );
}

/** Scroll back to the live edge, where both shared replies are on screen. */
async function scrollToLiveEdge(page: Page): Promise<void> {
  for (let step = 0; step < 400; step += 1) {
    if ((await rowViewport(page, REPLY_FIRST_ID)).inViewport) break;
    await scrollTimelineBy(page, 400);
  }
  await scrollTimelineBy(page, 100_000);
  await settleFrames(page, 4);
}

/**
 * The lease ids released so far. With `awaitLease`, first give that release
 * up to ~120 frames to arrive, so a claim that it happens reads a settled list.
 */
async function releasedLeases(page: Page, awaitLease?: number): Promise<unknown[]> {
  const read = async () =>
    (await invocationArgs(page, "release_downloaded_media")).map((args) => args.leaseId);
  if (awaitLease !== undefined) {
    for (let attempt = 0; attempt < 60; attempt += 1) {
      if ((await read()).includes(awaitLease)) break;
      await settleFrames(page, 2);
    }
  }
  return read();
}

/** Watch the given rows for removal from the document; returns how many were found. */
async function watchRowRemoval(page: Page, eventIds: readonly string[]): Promise<number> {
  return page.evaluate((ids) => {
    const rows = ids.flatMap((id) => {
      const row = document.querySelector(`[data-item-id="${CSS.escape(id)}"]`);
      return row ? [row] : [];
    });
    window.__resourceLedger.watchRemoval(rows);
    return rows.length;
  }, eventIds);
}

/** Scroll into unseen history until the distinct offscreen quotes are on screen. */
async function scrollIntoHistory(page: Page): Promise<void> {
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
}

/**
 * The callbacks pending when the watched rows left the document. Preconditions:
 * the ledger saw every watched row leave (so an empty capture cannot come from
 * a missed removal), and every captured callback was registered after tracing
 * began (so none is captured without an owner and context).
 */
async function capturedRemovalFrames(page: Page): Promise<RemovalFrame[]> {
  expect(
    await page.evaluate(() => window.__resourceLedger.unobservedRemovals()),
    "the ledger observed the removal of every watched row"
  ).toBe(0);
  const frames = await page.evaluate(() => {
    const frames = window.__resourceLedger.removalFrames();
    // Drop the probe's own strong references before testing collection.
    window.__resourceLedger.watchRemoval([]);
    return frames;
  });
  expect(
    frames.filter((frame) => !frame.traced),
    "no callback pending at removal was queued before tracing began"
  ).toEqual([]);
  return frames;
}

/** Callbacks scheduled for a DOM context inside a removed row. */
function framesOwnedByRemovedRows(frames: readonly RemovalFrame[]): RemovalFrame[] {
  return frames.filter((frame) => frame.context === "removed-row");
}

/** Callbacks without a DOM context whose scheduling module is not a shell module. */
function framesFromRowModules(frames: readonly RemovalFrame[]): RemovalFrame[] {
  return frames.filter(
    (frame) =>
      frame.context === "none" &&
      frame.owner !== null &&
      !SHELL_FRAME_OWNERS.some((pattern) => pattern.test(frame.owner!))
  );
}

function expectNoMoreThan(
  label: string,
  current: ResourceSnapshot,
  baseline: ResourceSnapshot,
  fields: readonly (keyof ResourceSnapshot)[]
): void {
  for (const field of fields) {
    expect(current[field], `${label}: ${field}`).toBeLessThanOrEqual(baseline[field]);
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
    const claims = new Claims();

    await page.evaluate(() => {
      window.__harness.clearInvocations();
      // Before any row mounts: no callback a row schedules is queued untraced.
      window.__resourceLedger.traceFrameOwners();
    });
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
    expect(
      initialRequests.filter((id) => id === SHARED_QUOTED_ID),
      "the two on-screen replies share one thumbnail request"
    ).toEqual([SHARED_QUOTED_ID]);
    const offscreenRequests = initialRequests
      .filter((id) => (OFFSCREEN_QUOTED_IDS as readonly string[]).includes(id))
      .sort();
    await claims.check(
      "setup: no thumbnail request for quotes outside the mounted range",
      offscreenRequests,
      () =>
        expect(
          offscreenRequests,
          "no thumbnail request for quotes outside the mounted range"
        ).toEqual([])
    );

    await publishMediaStates(
      page,
      { [SHARED_QUOTED_ID]: THUMBNAIL_URL },
      {
        [SHARED_QUOTED_ID]: ORIGINAL_SOURCE_REF
      }
    );
    for (const id of [REPLY_FIRST_ID, REPLY_SECOND_ID]) {
      await expect.poll(async () => (await quoteSlot(page, id))?.imageSrc).toBe(THUMBNAIL_URL);
    }
    const firstSlotBefore = (await quoteSlot(page, REPLY_FIRST_ID))!;
    const baseline = await resourceSnapshot(page);

    // ---------------------------------------------------------------------
    // Transition 1: the first reply leaves the viewport but stays mounted,
    // and the mounted range is the same before and after the scroll.
    // ---------------------------------------------------------------------
    const firstAvatar = page.locator(`[data-item-id="${REPLY_FIRST_ID}"] .avatar-content img`);
    await expect(firstAvatar).toHaveCount(1);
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
    await claims.check("overscan releases cached sender avatar", await firstAvatar.count(),
      () => expect(firstAvatar).toHaveCount(0, { timeout: 1500 }));
    const mountedAfter = await mountedRowIds(page);
    console.log(
      `lifetime_2545 transition=1 mounted_before=${mountedBefore.length}` +
        ` mounted_after=${mountedAfter.length}`
    );
    expect(mountedAfter, "transition 1 precondition: the mounted range is unchanged").toEqual(
      mountedBefore
    );
    const firstSlotInOverscan = await quoteSlot(page, REPLY_FIRST_ID);
    expect(firstSlotInOverscan, "the overscan row keeps a quote shell").not.toBeNull();
    await claims.check(
      "transition 1: the overscan shell keeps its size",
      {
        height: firstSlotInOverscan!.height,
        width: firstSlotInOverscan!.width
      },
      () => {
        expect(firstSlotInOverscan!.height, "height").toBeCloseTo(firstSlotBefore.height, 1);
        expect(firstSlotInOverscan!.width, "width").toBeCloseTo(firstSlotBefore.width, 1);
      }
    );
    await claims.check(
      "transition 1: the row that left the viewport released its thumbnail image",
      firstSlotInOverscan!.imageSrc,
      () => expect(firstSlotInOverscan!.imageSrc).toBeNull()
    );
    const secondSlotSrc = (await quoteSlot(page, REPLY_SECOND_ID))?.imageSrc ?? null;
    await claims.check("transition 1: the second reply keeps the thumbnail", secondSlotSrc, () =>
      expect(secondSlotSrc).toBe(THUMBNAIL_URL)
    );

    // ---------------------------------------------------------------------
    // Transition 2: open the original from the second reply and let the
    // viewer acquire its hold. Then scroll the reply out while the modal
    // viewer blocks background scrolling: the rows let go of the thumbnail,
    // the viewer keeps the hold it acquired.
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
    // The viewer's hold is acquired before the row leaves.
    await page.evaluate(
      (lease) => window.__harness.resolveDeferredCommand("hold_downloaded_media", 0, lease),
      VIEWER_LEASE_ID
    );
    await settleFrames(page, 2);
    expect(
      await invocationArgs(page, "release_downloaded_media"),
      "the open viewer has not released its acquired hold"
    ).toEqual([]);

    await scrollRowBelowViewport(page, REPLY_SECOND_ID);
    await expect(viewer).toBeVisible();
    expect(
      (await rowViewport(page, REPLY_SECOND_ID)).inViewport,
      "second reply left the viewport"
    ).toBe(false);
    for (const [id, label] of [
      [REPLY_FIRST_ID, "first"],
      [REPLY_SECOND_ID, "second"]
    ] as const) {
      const src = (await quoteSlot(page, id))?.imageSrc ?? null;
      await claims.check(
        `transition 2: the ${label} reply no longer holds the thumbnail`,
        src,
        () => expect(src).toBeNull()
      );
    }
    await settleFrames(page, 2);
    const releasesAfterExit = (await invocationArgs(page, "release_downloaded_media")).map(
      (args) => args.leaseId
    );
    await claims.check(
      "transition 2: the viewer keeps its acquired hold while the row is out of view",
      releasesAfterExit,
      () => expect(releasesAfterExit).not.toContain(VIEWER_LEASE_ID)
    );

    // The save is accepted separately while the viewer is open.
    await viewer.getByRole("button", { name: /^Download / }).click();
    await expect
      .poll(async () => (await invocationArgs(page, "hold_downloaded_media")).length)
      .toBe(2);
    await page.evaluate(
      (lease) => window.__harness.resolveDeferredCommand("hold_downloaded_media", 0, lease),
      SAVE_LEASE_ID
    );
    await expect
      .poll(async () => (await invocationArgs(page, "save_downloaded_media")).length)
      .toBe(1);

    // ---------------------------------------------------------------------
    // Transition 3: scroll into unseen history until both replies leave
    // overscan. No row DOM, observers, element refs, listeners or scheduled
    // callbacks survive for those instances. Pending frames are captured at
    // the instant each row leaves the document; nothing is drained.
    // ---------------------------------------------------------------------
    const remembered = await rememberRowInstances(page, [REPLY_FIRST_ID, REPLY_SECOND_ID]);
    expect(remembered, "the reply rows' elements are remembered").toBeGreaterThan(0);
    expect(await watchRowRemoval(page, [REPLY_FIRST_ID, REPLY_SECOND_ID])).toBe(2);
    await scrollIntoHistory(page);
    for (const id of [REPLY_FIRST_ID, REPLY_SECOND_ID]) {
      expect((await rowViewport(page, id)).mounted, `${id} left overscan`).toBe(false);
    }
    const inHistory = await resourceSnapshot(page);
    await claims.check(
      "transition 3: no listeners on removed rows",
      inHistory.detachedNodeListeners,
      () => expect(inHistory.detachedNodeListeners).toBe(0)
    );
    await claims.check(
      "transition 3: no observer targets on removed rows",
      inHistory.detachedObserverTargets,
      () => expect(inHistory.detachedObserverTargets).toBe(0)
    );
    const removalFrames = await capturedRemovalFrames(page);
    console.log(
      `lifetime_2545 transition=3 frames_pending_at_removal=${JSON.stringify(removalFrames)}`
    );
    const ownedByRemovedRows = framesOwnedByRemovedRows(removalFrames);
    await claims.check(
      "transition 3: no animation frame scheduled for a removed row outlives it",
      ownedByRemovedRows,
      () => expect(ownedByRemovedRows).toEqual([])
    );
    // Conservative bound: work queued by row modules outside any DOM context
    // (for example from a React effect). It cannot tell the removed rows from
    // the surviving ones, so it may over-count; it never filters a callback out.
    const rowModuleFrames = framesFromRowModules(removalFrames);
    await claims.check(
      "transition 3: no context-free animation frame from a row module is pending at removal",
      rowModuleFrames,
      () => expect(rowModuleFrames).toEqual([])
    );
    const survivors = await survivingRowInstances(page);
    console.log(
      `lifetime_2545 transition=3 surviving_row_elements=${survivors.length}/${remembered}` +
        ` sample=${JSON.stringify(survivors.slice(0, 8))}`
    );
    await claims.check(
      "transition 3: no element of the removed rows survives GC",
      survivors.length,
      () => expect(survivors).toEqual([])
    );

    // ---------------------------------------------------------------------
    // Transition 4: close the viewer. Its acquired hold is released; the
    // accepted save finishes after it and releases its own.
    // ---------------------------------------------------------------------
    await viewer.getByRole("button", { name: "Close media viewer" }).click();
    await expect(viewer).toBeHidden();
    await expect
      .poll(async () =>
        (await invocationArgs(page, "release_downloaded_media")).map((a) => a.leaseId)
      )
      .toContain(VIEWER_LEASE_ID);
    const releasesAfterClose = (await invocationArgs(page, "release_downloaded_media")).map(
      (a) => a.leaseId
    );
    await claims.check(
      "transition 4: closing the viewer does not end the accepted save",
      releasesAfterClose,
      () => expect(releasesAfterClose).not.toContain(SAVE_LEASE_ID)
    );
    await page.evaluate(() =>
      window.__harness.resolveDeferredCommand("save_downloaded_media", 0, null)
    );
    await expect
      .poll(async () =>
        (await invocationArgs(page, "release_downloaded_media")).map((a) => a.leaseId)
      )
      .toContain(SAVE_LEASE_ID);

    // Diagnostic only: whether the row instances outlive the viewer, too.
    const survivorsAfterClose = await survivingRowInstances(page);
    console.log(`lifetime_2545 transition=4 surviving_row_elements=${survivorsAfterClose.length}`);

    // A Ready thumbnail state for the shared quote is published while no row
    // consumes it. The wire state carries no demand identity, so this is not
    // the completion of a particular request: it is whatever the snapshot
    // holds when the rows mount again.
    await publishMediaStates(page, { [SHARED_QUOTED_ID]: STALE_THUMBNAIL_URL }, {});
    const sharedRequestsBeforeReturn = (await quoteRequests(page)).filter(
      (id) => id === SHARED_QUOTED_ID
    ).length;

    // ---------------------------------------------------------------------
    // Transition 5: return to the same rows. Renderer reattachment and a
    // fresh request only: the new instances do not show a state published
    // while no row consumed it, and they send a new thumbnail request.
    // Rejecting the late completion of the old demand and validating a cache
    // hit need a demand identity on the wire and are deferred to stage 2.
    // ---------------------------------------------------------------------
    await scrollToLiveEdge(page);
    for (const [id, label] of [
      [REPLY_FIRST_ID, "first"],
      [REPLY_SECOND_ID, "second"]
    ] as const) {
      expect(await rowViewport(page, id), `${id} is back on screen`).toEqual({
        mounted: true,
        inViewport: true
      });
      const src = (await quoteSlot(page, id))?.imageSrc ?? null;
      await claims.check(
        `transition 5: the ${label} reply does not reattach a thumbnail state published while it was unmounted`,
        src,
        () => expect(src).not.toBe(STALE_THUMBNAIL_URL)
      );
    }
    const sharedRequestsAfterReturn = (await quoteRequests(page)).filter(
      (id) => id === SHARED_QUOTED_ID
    ).length;
    await claims.check(
      "transition 5: the returning rows send a fresh thumbnail request",
      {
        beforeReturn: sharedRequestsBeforeReturn,
        afterReturn: sharedRequestsAfterReturn
      },
      () => expect(sharedRequestsAfterReturn).toBeGreaterThan(sharedRequestsBeforeReturn)
    );

    // A state published after the return is shown.
    await publishMediaStates(page, { [SHARED_QUOTED_ID]: THUMBNAIL_URL }, {});
    for (const id of [REPLY_FIRST_ID, REPLY_SECOND_ID]) {
      await expect.poll(async () => (await quoteSlot(page, id))?.imageSrc).toBe(THUMBNAIL_URL);
    }

    // Back at the same viewport the live resources match the first visit.
    const returned = await resourceSnapshot(page);
    console.log(
      `lifetime_2545 baseline=${JSON.stringify(baseline)} returned=${JSON.stringify(returned)}`
    );
    const resourceFields = [
      "resizeObservers",
      "intersectionObservers",
      "mutationObservers",
      "eventListeners",
      "detachedNodeListeners",
      "detachedObserverTargets",
      "objectUrls",
      "playingMedia"
    ] as const;
    await claims.check(
      "transition 5: live resources are back at the first-visit level",
      Object.fromEntries(resourceFields.map((field) => [field, returned[field]])),
      () => expectNoMoreThan("returned to the same viewport", returned, baseline, resourceFields)
    );

    // ---------------------------------------------------------------------
    // Late acquisition while the row is out of view. The viewer is opened
    // from the second reply and its hold stays pending; the reply then leaves
    // the viewport (the modal blocks wheel input, so by a scrollTop write)
    // and only then does the hold resolve. The acquisition belongs to the
    // viewer, not to the row: the open viewer keeps it, and closing the viewer
    // releases it.
    // ---------------------------------------------------------------------
    const openViewerWithPendingHold = async (holdCount: number) => {
      const releasesBefore = await releasedLeases(page);
      await page
        .locator(`[data-item-id="${REPLY_SECOND_ID}"]`)
        .getByRole("button", { name: "Open image from Harness Alice" })
        .click();
      await expect(viewer).toBeVisible();
      await expect
        .poll(async () => (await invocationArgs(page, "hold_downloaded_media")).length)
        .toBe(holdCount);
      await scrollRowBelowViewport(page, REPLY_SECOND_ID);
      await expect(viewer).toBeVisible();
      expect(
        await rowViewport(page, REPLY_SECOND_ID),
        "the reply left the viewport while the viewer's hold is pending"
      ).toMatchObject({ inViewport: false });
      expect(
        await releasedLeases(page),
        "nothing is released while the viewer's hold is pending"
      ).toEqual(releasesBefore);
    };

    await openViewerWithPendingHold(3);
    await page.evaluate(
      (lease) => window.__harness.resolveDeferredCommand("hold_downloaded_media", 0, lease),
      LATE_VIEWER_LEASE_ID
    );
    await settleFrames(page, 4);
    const releasesAfterLateHold = await releasedLeases(page);
    await claims.check(
      "late acquisition: a hold completing after the row left the viewport is kept by the open viewer",
      releasesAfterLateHold,
      () => expect(releasesAfterLateHold).not.toContain(LATE_VIEWER_LEASE_ID)
    );
    await viewer.getByRole("button", { name: "Close media viewer" }).click();
    await expect(viewer).toBeHidden();
    await settleFrames(page, 4);
    const releasesAfterLateClose = await releasedLeases(page, LATE_VIEWER_LEASE_ID);
    await claims.check(
      "late acquisition: closing the viewer releases the hold that completed after the row left",
      releasesAfterLateClose,
      () => expect(releasesAfterLateClose).toContain(LATE_VIEWER_LEASE_ID)
    );

    // The same exit while pending, but the viewer closes before the hold
    // resolves: the acquisition that lands after the close is released.
    await scrollToLiveEdge(page);
    await openViewerWithPendingHold(4);
    await viewer.getByRole("button", { name: "Close media viewer" }).click();
    await expect(viewer).toBeHidden();
    // Closing the viewer returns focus to its opener in the reply row, which
    // can scroll that row back into view; put it below the viewport again so
    // the hold below really completes with the row out of view.
    await scrollRowBelowViewport(page, REPLY_SECOND_ID);
    expect(
      await rowViewport(page, REPLY_SECOND_ID),
      "the reply is out of view when the hold completes after the close"
    ).toMatchObject({ inViewport: false });
    await page.evaluate(
      (lease) => window.__harness.resolveDeferredCommand("hold_downloaded_media", 0, lease),
      LATE_AFTER_CLOSE_LEASE_ID
    );
    await settleFrames(page, 4);
    const releasesAfterCloseThenHold = await releasedLeases(page, LATE_AFTER_CLOSE_LEASE_ID);
    await claims.check(
      "late acquisition: a hold completing after the viewer closed, with the row out of view, is released",
      releasesAfterCloseThenHold,
      () => expect(releasesAfterCloseThenHold).toContain(LATE_AFTER_CLOSE_LEASE_ID)
    );

    // Still one room, one shell: nothing above was proven by a teardown.
    await expect(page.getByRole("main", { name: "Conversation timeline" })).toBeVisible();
    claims.verify();
  });

  test("positive control: the removal capture attributes a queued callback to its evicted row only", async ({
    page,
    browserName
  }) => {
    test.skip(browserName !== "chromium", "kept to the same browser as the claim it controls");
    await page.evaluate(() => {
      window.__harness.clearInvocations();
      window.__resourceLedger.traceFrameOwners();
    });
    await seedTimelineItems(page, timelineItems());
    await settleFrames(page, 6);
    for (const id of [REPLY_FIRST_ID, REPLY_SECOND_ID]) {
      expect(await rowViewport(page, id), `${id} starts on screen`).toEqual({
        mounted: true,
        inViewport: true
      });
    }

    // Three self-rearming frame loops, so each always has exactly one callback
    // queued at the instant the rows leave the document:
    //  - "row": started from an event dispatched on the first reply row,
    //  - "surviving": started from an event on the timeline scroll container,
    //  - "bare": started outside any event or observer callback.
    // Only the first is owned by an evicted row.
    await page.evaluate(
      ({ rowId, key }) => {
        const ids: Record<"row" | "surviving" | "bare", number[]> = {
          row: [],
          surviving: [],
          bare: []
        };
        let stopped = false;
        const loop = (kind: keyof typeof ids) => {
          const tick = () => {
            if (stopped) return;
            ids[kind].push(requestAnimationFrame(tick));
          };
          return tick;
        };
        const row = document.querySelector<HTMLElement>(`[data-item-id="${CSS.escape(rowId)}"]`)!;
        const container = document.querySelector<HTMLElement>("[data-testid=timeline-view]")!;
        row.addEventListener("lifetime-2545-control", loop("row"), { once: true });
        container.addEventListener("lifetime-2545-control", loop("surviving"), { once: true });
        row.dispatchEvent(new Event("lifetime-2545-control"));
        container.dispatchEvent(new Event("lifetime-2545-control"));
        loop("bare")();
        (window as unknown as Record<string, unknown>)[key] = {
          ids,
          stop: () => {
            stopped = true;
          }
        };
      },
      { rowId: REPLY_FIRST_ID, key: CONTROL_LOOPS }
    );

    expect(await watchRowRemoval(page, [REPLY_FIRST_ID, REPLY_SECOND_ID])).toBe(2);
    await scrollIntoHistory(page);
    for (const id of [REPLY_FIRST_ID, REPLY_SECOND_ID]) {
      expect((await rowViewport(page, id)).mounted, `${id} left overscan`).toBe(false);
    }
    const frames = await capturedRemovalFrames(page);
    const loopIds = await page.evaluate((key) => {
      const control = (
        window as unknown as Record<string, { ids: Record<string, number[]>; stop(): void }>
      )[key]!;
      control.stop();
      return control.ids;
    }, CONTROL_LOOPS);
    const capturedFrom = (kind: string) =>
      frames.filter((frame) => loopIds[kind]!.includes(frame.id));

    // Each loop had a callback queued when the rows left the document.
    for (const kind of ["row", "surviving", "bare"]) {
      expect(
        capturedFrom(kind).length,
        `a ${kind} loop callback was queued at removal`
      ).toBeGreaterThan(0);
    }
    // The check the claim uses reports the row loop's callbacks…
    const owned = framesOwnedByRemovedRows(frames);
    expect(
      capturedFrom("row").every((frame) => owned.includes(frame)),
      "every captured row-loop callback is attributed to the evicted row"
    ).toBe(true);
    // …and nothing else: neither the surviving element's loop, nor the
    // context-free loop, nor any app callback pending at the same instant.
    expect(
      owned.filter((frame) => !loopIds.row!.includes(frame.id)),
      "no callback outside the evicted row's loop is attributed to it"
    ).toEqual([]);
    for (const kind of ["surviving", "bare"]) {
      expect(
        capturedFrom(kind).map((frame) => frame.context),
        `the ${kind} loop is not attributed to an evicted row`
      ).not.toContain("removed-row");
    }
  });

  test("ac2_first_committed_exit_detaches_departing_slot_while_ipc_ack_is_held", async ({
    page,
    browserName
  }) => {
    test.skip(browserName !== "chromium", "Chromium layout spec");
    const emojiMxc = "mxc://example.invalid/ac2-emoji";
    const gifUrl = "https://media.giphy.com/media/ac2/giphy.gif";
    const targetRowId = "$ac2-departing-row:example.invalid";

    // Build rows with a tall filler so scrolling the target row out of the
    // viewport keeps it mounted in overscan (layout shell retained).
    const rows = Array.from({ length: 40 }, (_, index) => {
      if (index === 39) {
        return {
          ...(layoutBudgetItem(targetRowId, index) as Record<string, unknown>),
          body: "AC2 target row",
          formatted: {
            html: `<p><img data-mx-emoticon src="${emojiMxc}" alt=":ac2:"></p>`,
            plain_text: ":ac2:",
            code_blocks: []
          },
          remote_gifs: [{ url: gifUrl, provider: "giphy", standalone: false }],
          reactions: [
            {
              key: emojiMxc,
              count: 1,
              reacted_by_me: false,
              my_reaction_event_id: null,
              sender_preview: []
            }
          ]
        };
      }
      return {
        ...(layoutBudgetItem(`$ac2-filler-${index}:example.invalid`, index) as Record<
          string,
          unknown
        >),
        body: `Filler ${index}\n`.repeat(12)
      };
    });

    await page.evaluate(
      ({ thumbUrl, gif, emoji }) => {
        const snap = window.__harness.currentSnapshot();
        window.__harness.setSnapshot({
          ...snap,
          state: {
            ...snap.state,
            domain: {
              ...snap.state.domain,
              settings: {
                ...snap.state.domain.settings,
                values: {
                  ...snap.state.domain.settings.values,
                  gif_picker: { ...snap.state.domain.settings.values.gif_picker, enabled: true }
                }
              }
            },
            ui: {
              ...snap.state.ui,
              timeline: {
                ...snap.state.ui.timeline,
                display_media: {
                  [`gif:${gif}`]: {
                    kind: "ready",
                    source_ref: thumbUrl,
                    width: 160,
                    height: 120,
                    mime_type: "image/gif"
                  },
                  [`emoji:${emoji}`]: {
                    kind: "ready",
                    source_ref: thumbUrl,
                    width: 16,
                    height: 16,
                    mime_type: "image/gif"
                  }
                } as never
              }
            }
          }
        });
        window.__harness.pushStateUpdate();
        window.__harness.clearInvocations();
      },
      { thumbUrl: THUMBNAIL_URL, gif: gifUrl, emoji: emojiMxc }
    );
    await seedTimelineItems(page, rows);
    await settleFrames(page, 8);

    // Positive control: while on screen and granted, target row renders GIF + emoji <img>s.
    const onScreen = await page.evaluate((id) => {
      const row = document.querySelector<HTMLElement>(`[data-item-id="${CSS.escape(id)}"]`);
      return {
        mounted: row !== null,
        imgs: Array.from(row?.querySelectorAll("img[src]") ?? []).map((img) =>
          img.getAttribute("src")
        )
      };
    }, targetRowId);
    expect(onScreen.mounted).toBe(true);
    expect(onScreen.imgs.length).toBeGreaterThanOrEqual(3);

    // Hold IPC acknowledgement of replace_display_demand BEFORE scrolling out!
    await page.evaluate(() => {
      window.__harness.clearInvocations();
      window.__harness.deferCommand("replace_display_demand");
    });

    // Scroll target row out of the measured viewport while keeping it mounted in overscan.
    await page.evaluate(() => {
      const container = document.querySelector<HTMLElement>("[data-testid=timeline-view]")!;
      container.scrollTop = Math.max(0, container.scrollTop - 1200);
      container.dispatchEvent(new Event("scroll"));
    });
    await settleFrames(page, 6);

    // BEFORE IPC ack resolves: row stays mounted (layout shell preserved), yet
    // has ZERO attached animated or still <img> sources, ZERO owned object URLs,
    // and ZERO unowned picker/pack fetches.
    const whileHeld = await page.evaluate((id) => {
      const row = document.querySelector<HTMLElement>(`[data-item-id="${CSS.escape(id)}"]`);
      const res = window.__resourceLedger.snapshot();
      return {
        mounted: row !== null,
        imgs: Array.from(row?.querySelectorAll("img[src]") ?? []).map((img) =>
          img.getAttribute("src")
        ),
        shellFramePresent: row?.querySelector(".timeline-remote-gif-frame") !== null,
        objectUrls: res.objectUrls,
        playingMedia: res.playingMedia,
        unownedGifFetches: window.__harness.invocationsOf("fetch_remote_gif_media").length,
        unownedEmojiFetches: window.__harness.invocationsOf("download_image_pack_thumbnail").length,
        pendingReplaces: window.__harness.invocationsOf("replace_display_demand").length
      };
    }, targetRowId);

    expect(whileHeld.mounted, "departing row remains mounted in overscan").toBe(true);
    expect(whileHeld.shellFramePresent, "layout shell preserved").toBe(true);
    expect(whileHeld.imgs, "first committed exit detaches every <img> before IPC ack").toEqual([]);
    expect(whileHeld.objectUrls).toBe(0);
    expect(whileHeld.playingMedia).toBe(0);
    expect(whileHeld.unownedGifFetches).toBe(0);
    expect(whileHeld.unownedEmojiFetches).toBe(0);
    expect(whileHeld.pendingReplaces).toBeGreaterThanOrEqual(1);

    // Resolve held IPC ack -> Core withdraws the departing row's grants.
    await page.evaluate(() => {
      const reqs = window.__harness.invocationsOf("replace_display_demand");
      const last = reqs[reqs.length - 1]?.args as { request?: { view: string; revision: string } } | undefined;
      window.__harness.resolveDeferredCommand("replace_display_demand", 0, {
        kind: "accepted",
        value: {
          view: last?.request?.view ?? "1",
          revision: last?.request?.revision ?? "2",
          replayed: false,
          refused: []
        }
      });
    });
    await settleFrames(page, 4);
    const afterAck = await page.evaluate((id) => {
      const row = document.querySelector<HTMLElement>(`[data-item-id="${CSS.escape(id)}"]`);
      return Array.from(row?.querySelectorAll("img[src]") ?? []).length;
    }, targetRowId);
    expect(afterAck).toBe(0);
  });
});
