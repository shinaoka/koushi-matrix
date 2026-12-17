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
 * consumed it. Every #2545 assertion is a named claim; preconditions are
 * ordinary assertions. By default the test requires that exactly the claims in
 * `FAILING_ON_CURRENT_MAIN` fail (TODO(#2545)) and every other assertion holds,
 * so an unrelated failure is never absorbed and a claim that starts to hold
 * turns the job red until stage 2 removes it from the list.
 * `KOUSHI_2545_UNSKIP=1` instead requires every claim to hold and prints the
 * ones that do not. One run reports every claim, not only the first failure.
 */

const UNSKIP = process.env.KOUSHI_2545_UNSKIP === "1";

/** TODO(#2545): the claims the current implementation fails, in check order. */
const FAILING_ON_CURRENT_MAIN = [
  "setup: no thumbnail request for quotes outside the mounted range",
  "transition 1: the row that left the viewport released its thumbnail image",
  "transition 2: the first reply no longer holds the thumbnail",
  "transition 2: the second reply no longer holds the thumbnail",
  "transition 3: no element of the removed rows survives GC",
  "transition 5: the first reply does not reattach a completion from before it was mounted",
  "transition 5: the second reply does not reattach a completion from before it was mounted",
  "transition 5: the returning rows issue a fresh demand to validate the thumbnail"
] as const;

/**
 * Records named #2545 claims. Only an assertion error is recorded as a claim
 * failure; anything else (a crash, a closed page) is rethrown.
 */
class Claims {
  private readonly outcomes: { id: string; error: string | null }[] = [];

  async check(id: string, assertion: () => void | Promise<void>): Promise<void> {
    if (this.outcomes.some((outcome) => outcome.id === id)) {
      throw new Error(`duplicate #2545 claim: ${id}`);
    }
    try {
      await assertion();
      this.outcomes.push({ id, error: null });
    } catch (error) {
      if ((error as { matcherResult?: unknown }).matcherResult === undefined) throw error;
      const message = String((error as Error).message)
        // eslint-disable-next-line no-control-regex
        .replace(/\u001b\[[0-9;]*m/g, "")
        .split("\n")
        .filter((line) => line.trim() !== "")
        .slice(0, 4)
        .join(" | ");
      this.outcomes.push({ id, error: message });
    }
  }

  verify(): void {
    for (const outcome of this.outcomes) {
      console.log(
        `lifetime_2545 claim ${outcome.error === null ? "holds" : "fails"}: ${outcome.id}` +
          (outcome.error === null ? "" : ` -- ${outcome.error}`)
      );
    }
    const failing = this.outcomes.filter((outcome) => outcome.error !== null);
    if (UNSKIP) {
      expect(failing, "#2545 claims that do not hold").toEqual([]);
      return;
    }
    expect(
      failing.map((outcome) => outcome.id),
      "TODO(#2545): exactly these claims fail on the current implementation; " +
        "remove a claim from FAILING_ON_CURRENT_MAIN once it holds"
    ).toEqual([...FAILING_ON_CURRENT_MAIN]);
  }
}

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
 * The second reply sits directly above the first, which is the newest row; a
 * tall filler sits above both. At the measured 1280x800 window both replies
 * start on screen, and the second stays visible after the first one leaves
 * the viewport. The tall filler spans the top edge of the overscan both
 * before and after that scroll, so the mounted range does not change.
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
const LATE_VIEWER_LEASE_ID = 2547;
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
    if (index === TALL_FILLER_INDEX) {
      return {
        ...(layoutBudgetItem(`$lifetime-filler-${index}:example.invalid`, index) as Record<
          string,
          unknown
        >),
        body: Array.from({ length: TALL_FILLER_LINES }, (_, line) => `Tall filler line ${line}`).join(
          "\n"
        )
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
    await claims.check("setup: no thumbnail request for quotes outside the mounted range", () =>
      expect(
        initialRequests.filter((id) => (OFFSCREEN_QUOTED_IDS as readonly string[]).includes(id)),
        "no thumbnail request for quotes outside the mounted range"
      ).toEqual([])
    );

    await publishMediaStates(page, { [SHARED_QUOTED_ID]: THUMBNAIL_URL }, {
      [SHARED_QUOTED_ID]: ORIGINAL_SOURCE_REF
    });
    for (const id of [REPLY_FIRST_ID, REPLY_SECOND_ID]) {
      await expect.poll(async () => (await quoteSlot(page, id))?.imageSrc).toBe(THUMBNAIL_URL);
    }
    const firstSlotBefore = (await quoteSlot(page, REPLY_FIRST_ID))!;
    const baseline = await resourceSnapshot(page);

    // ---------------------------------------------------------------------
    // Transition 1: the first reply leaves the viewport but stays mounted,
    // and the mounted range is the same before and after the scroll.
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
        ` mounted_after=${mountedAfter.length}`
    );
    expect(mountedAfter, "transition 1 precondition: the mounted range is unchanged").toEqual(
      mountedBefore
    );
    const firstSlotInOverscan = await quoteSlot(page, REPLY_FIRST_ID);
    expect(firstSlotInOverscan, "the overscan row keeps a quote shell").not.toBeNull();
    await claims.check("transition 1: the overscan shell keeps its size", () => {
      expect(firstSlotInOverscan!.height, "height").toBeCloseTo(firstSlotBefore.height, 1);
      expect(firstSlotInOverscan!.width, "width").toBeCloseTo(firstSlotBefore.width, 1);
    });
    await claims.check("transition 1: the row that left the viewport released its thumbnail image", () =>
      expect(firstSlotInOverscan!.imageSrc).toBeNull()
    );
    const secondSlotSrc = (await quoteSlot(page, REPLY_SECOND_ID))?.imageSrc;
    await claims.check("transition 1: the second reply keeps the thumbnail", () =>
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
      await claims.check(`transition 2: the ${label} reply no longer holds the thumbnail`, () =>
        expect(src).toBeNull()
      );
    }
    await settleFrames(page, 2);
    const releasesAfterExit = (await invocationArgs(page, "release_downloaded_media")).map(
      (args) => args.leaseId
    );
    await claims.check(
      "transition 2: the viewer keeps its acquired hold while the row is out of view",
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
    await rememberRowInstances(page, [REPLY_FIRST_ID, REPLY_SECOND_ID]);
    const watchedRows = await page.evaluate((ids) => {
      const rows = ids.flatMap((id) => {
        const row = document.querySelector(`[data-item-id="${CSS.escape(id)}"]`);
        return row ? [row] : [];
      });
      window.__resourceLedger.watchRemoval(rows);
      return rows.length;
    }, [REPLY_FIRST_ID, REPLY_SECOND_ID]);
    expect(watchedRows, "both reply rows are watched for removal").toBe(2);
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
    const inHistory = await resourceSnapshot(page);
    await claims.check("transition 3: no listeners on removed rows", () =>
      expect(inHistory.detachedNodeListeners).toBe(0)
    );
    await claims.check("transition 3: no observer targets on removed rows", () =>
      expect(inHistory.detachedObserverTargets).toBe(0)
    );
    // Precondition: the frame capture saw both rows leave the document, so an
    // empty capture below cannot come from a removal the ledger missed.
    expect(
      await page.evaluate(() => window.__resourceLedger.unobservedRemovals()),
      "the ledger observed the removal of both reply rows"
    ).toBe(0);
    const removalFrames = await page.evaluate(() => window.__resourceLedger.removalFrames());
    const rowFrames = removalFrames.filter(
      (frame) =>
        frame.owner !== null && !SHELL_FRAME_OWNERS.some((pattern) => pattern.test(frame.owner!))
    );
    console.log(
      `lifetime_2545 transition=3 frames_pending_at_removal=${JSON.stringify(removalFrames)}`
    );
    await claims.check(
      "transition 3: no animation frame scheduled by row code outlives the removed rows",
      () => expect(rowFrames).toEqual([])
    );
    const survivors = await survivingRowInstances(page);
    console.log(
      `lifetime_2545 transition=3 surviving_row_elements=${survivors.length}` +
        ` sample=${JSON.stringify(survivors.slice(0, 8))}`
    );
    await claims.check("transition 3: no element of the removed rows survives GC", () =>
      expect(survivors).toEqual([])
    );

    // ---------------------------------------------------------------------
    // Transition 4: close the viewer. Its acquired hold is released; the
    // accepted save finishes after it and releases its own.
    // ---------------------------------------------------------------------
    await viewer.getByRole("button", { name: "Close media viewer" }).click();
    await expect(viewer).toBeHidden();
    await expect
      .poll(async () => (await invocationArgs(page, "release_downloaded_media")).map((a) => a.leaseId))
      .toContain(VIEWER_LEASE_ID);
    const releasesAfterClose = (await invocationArgs(page, "release_downloaded_media")).map(
      (a) => a.leaseId
    );
    await claims.check("transition 4: closing the viewer does not end the accepted save", () =>
      expect(releasesAfterClose).not.toContain(SAVE_LEASE_ID)
    );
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

    // A thumbnail state for the shared quote lands while no row consumes it.
    await publishMediaStates(page, { [SHARED_QUOTED_ID]: STALE_THUMBNAIL_URL }, {});
    const sharedRequestsBeforeReturn = (await quoteRequests(page)).filter(
      (id) => id === SHARED_QUOTED_ID
    ).length;

    // ---------------------------------------------------------------------
    // Transition 5: return to the same rows. The state that landed while no
    // row consumed it does not reattach to the new instances; a fresh demand
    // is issued, and a state published after it is shown.
    // ---------------------------------------------------------------------
    for (let step = 0; step < 400; step += 1) {
      const target = await rowViewport(page, REPLY_FIRST_ID);
      if (target.inViewport) break;
      await scrollTimelineBy(page, 400);
    }
    await scrollTimelineBy(page, 100_000);
    await settleFrames(page, 4);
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
        `transition 5: the ${label} reply does not reattach a completion from before it was mounted`,
        () => expect(src).not.toBe(STALE_THUMBNAIL_URL)
      );
    }
    const sharedRequestsAfterReturn = (await quoteRequests(page)).filter(
      (id) => id === SHARED_QUOTED_ID
    ).length;
    await claims.check(
      "transition 5: the returning rows issue a fresh demand to validate the thumbnail",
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
    await claims.check("transition 5: live resources are back at the first-visit level", () =>
      expectNoMoreThan("returned to the same viewport", returned, baseline, [
        "resizeObservers",
        "intersectionObservers",
        "mutationObservers",
        "eventListeners",
        "detachedNodeListeners",
        "detachedObserverTargets",
        "objectUrls",
        "playingMedia"
      ])
    );

    // ---------------------------------------------------------------------
    // Late acquisition, checked on its own: the viewer is closed before its
    // hold resolves, and the hold that lands late is released.
    // ---------------------------------------------------------------------
    await page
      .locator(`[data-item-id="${REPLY_SECOND_ID}"]`)
      .getByRole("button", { name: "Open image from Harness Alice" })
      .click();
    await expect(viewer).toBeVisible();
    await expect
      .poll(async () => (await invocationArgs(page, "hold_downloaded_media")).length)
      .toBe(3);
    await viewer.getByRole("button", { name: "Close media viewer" }).click();
    await expect(viewer).toBeHidden();
    await page.evaluate(
      (lease) => window.__harness.resolveDeferredCommand("hold_downloaded_media", 0, lease),
      LATE_VIEWER_LEASE_ID
    );
    await expect
      .poll(async () => (await invocationArgs(page, "release_downloaded_media")).map((a) => a.leaseId))
      .toContain(LATE_VIEWER_LEASE_ID);

    // Still one room, one shell: nothing above was proven by a teardown.
    await expect(page.getByRole("main", { name: "Conversation timeline" })).toBeVisible();
    claims.verify();
  });
});
