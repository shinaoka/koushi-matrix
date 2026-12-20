/**
 * Headless spec: media attachment download progress and viewer (#78 + #80).
 *
 * Proves that the MediaAttachment component renders Rust-owned state correctly
 * and that download dispatch deduplication works:
 *
 *  1. Media row renders filename, icon, and Download button in notRequested state.
 *  2. Download button dispatches download_media and row transitions to pending.
 *  3. Progress bar renders when progress bytes/total are available.
 *  4. Indeterminate state when progress is null (pending with no bytes/total).
 *  5. Dedupe: a second click while pending does NOT dispatch a second
 *     download_media command.
 *  6. Ready image state renders <img> preview (the browser harness supplies a
 *     data URL; Rust emits an opaque download ref in production);
 *     hover/focus reveals image-scoped details + download controls.
 *  7. Ready non-image state renders a transport-safe download button (not img),
 *     and repeated clicks keep ready state without re-dispatching download_media.
 *  8. Failed state renders error label and retry button.
 *  9. Retry dispatches download_media again after failure.
 */

import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

import { expect, test, type Locator, type Page } from "@playwright/test";
import { t } from "../src/i18n/messages";
import { roomTimelineKey, threadTimelineKey } from "../src/domain/coreEvents";
import { currentDisplayEntries } from "./support/displayDemand";
import { dragResizer } from "./support/panelGeometry";

const HARNESS_ACCOUNT_KEY = "@harness-user:example.invalid";
const HARNESS_ROOM_ID = "!harness-room:example.invalid";
const HARNESS_THREAD_ROOT_ID = "$seed-event:example.invalid";
const HARNESS_ROOM_KEY = roomTimelineKey(HARNESS_ACCOUNT_KEY, HARNESS_ROOM_ID);
const HARNESS_THREAD_KEY = threadTimelineKey(
  HARNESS_ACCOUNT_KEY,
  HARNESS_ROOM_ID,
  HARNESS_THREAD_ROOT_ID
);

async function gotoReadyShell(page: import("@playwright/test").Page): Promise<void> {
  await page.goto("/appHarness.html");
  await expect(page.getByRole("main", { name: "Conversation timeline" })).toBeVisible();
  await expect(page.getByRole("button", { name: "Reply to message" }).first()).toBeVisible();
}

async function seedTimelineItems(
  page: import("@playwright/test").Page,
  items: unknown[],
  generation = 2,
  key: unknown = HARNESS_ROOM_KEY
): Promise<void> {
  await expect
    .poll(
      async () =>
        page.evaluate(
          async ({ key, nextItems, nextGeneration }) => {
            const itemDomIds = nextItems.map((item) => {
              if ("Transaction" in (item as { id: Record<string, unknown> }).id) {
                return `txn:${(item as { id: { Transaction: { transaction_id: string } } }).id.Transaction.transaction_id}`;
              }
              if ("Event" in (item as { id: Record<string, unknown> }).id) {
                return (item as { id: { Event: { event_id: string } } }).id.Event.event_id;
              }
              return `syn:${(item as { id: { Synthetic: { synthetic_id: string } } }).id.Synthetic.synthetic_id}`;
            });
            await window.__harness.pushCoreEvent({
              kind: "Timeline",
              event: {
                InitialItems: {
                  request_id: null,
                  key,
                  generation: nextGeneration,
                  items: nextItems
                }
              }
              // eslint-disable-next-line @typescript-eslint/no-explicit-any
            } as any);
            await new Promise((resolve) => setTimeout(resolve, 25));
            return itemDomIds.every((id) =>
              document.querySelector(`[data-item-id="${CSS.escape(id)}"]`)
            );
          },
          { key, nextItems: items, nextGeneration: generation }
        ),
      { timeout: 10_000, intervals: [25, 50, 100, 250] }
    )
    .toBe(true);
}

async function openThreadPane(page: import("@playwright/test").Page): Promise<void> {
  await page.getByRole("button", { name: /2 replies/ }).click();
  await expect(page.getByText(t("panel.thread"), { exact: true })).toBeVisible();
}

async function expectFileDemand(page: Page, eventId: string) {
  await expect.poll(async () => (await currentDisplayEntries(page))
    .filter((entry) => entry.purpose === "filePreview" && entry.source_event_id === eventId)
  ).toHaveLength(1);
  expect(await page.evaluate(() => window.__harness.invocationsOf("download_media").length)).toBe(0);
}

async function pushMediaDownloadState(
  page: import("@playwright/test").Page,
  eventId: string,
  downloadState: unknown
): Promise<void> {
  await page.evaluate(
    ({ evId, state }) => {
      const snap = window.__harness.currentSnapshot();
      window.__harness.setSnapshot({
        ...snap,
        state: {
          ...snap.state,
          ui: {
            ...(snap.state as any).ui,
            timeline: {
              ...(snap.state as any).ui.timeline,
              // Seed both the revision-zero row preview and the independent viewer original.
              display_media: {
                ...(snap.state as any).ui.timeline.display_media,
                [`${evId}:0`]: state
              },
              media_downloads: {
                ...(snap.state as any).ui.timeline.media_downloads,
                [evId]: state
              }
            }
          }
        }
      });
      window.__harness.pushStateUpdate();
    },
    { evId: eventId, state: downloadState }
  );
}

function makeImageItem(eventId: string): Record<string, unknown> {
  return {
    id: { Event: { event_id: eventId } },
    sender: "@harness-user:example.invalid",
    sender_label: "Harness User",
    body: null,
    timestamp_ms: 1_800_000_300_000,
    in_reply_to_event_id: null,
    thread_root: null,
    thread_summary: null,
    reactions: [],
    can_react: false,
    is_redacted: false,
    is_hidden: false,
    can_redact: false,
    is_edited: false,
    can_edit: false,
    media: {
      kind: "Image",
      filename: "photo.jpg",
      source: { mxc_uri: "mxc://example.invalid/abc", encrypted: false, encryption_version: null },
      mimetype: "image/jpeg",
      size: 102400,
      width: 800,
      height: 600,
      thumbnail: null
    },
    actions: {
      can_copy: false,
      can_reply: true,
      can_permalink: false,
      permalink: null,
      can_view_source: false,
      can_forward: false
    }
  };
}

function makeFileItem(eventId: string): Record<string, unknown> {
  return {
    id: { Event: { event_id: eventId } },
    sender: "@harness-user:example.invalid",
    sender_label: "Harness User",
    body: null,
    timestamp_ms: 1_800_000_400_000,
    in_reply_to_event_id: null,
    thread_root: null,
    thread_summary: null,
    reactions: [],
    can_react: false,
    is_redacted: false,
    is_hidden: false,
    can_redact: false,
    is_edited: false,
    can_edit: false,
    media: {
      kind: "File",
      filename: "document.pdf",
      source: { mxc_uri: "mxc://example.invalid/def", encrypted: false, encryption_version: null },
      mimetype: "application/pdf",
      size: 204800,
      width: null,
      height: null,
      thumbnail: null
    },
    actions: {
      can_copy: false,
      can_reply: true,
      can_permalink: false,
      permalink: null,
      can_view_source: false,
      can_forward: false
    }
  };
}

// ---------------------------------------------------------------------------
// 1. notRequested state — filename and download button
// ---------------------------------------------------------------------------

test("media row shows filename and Download button in notRequested state", async ({ page }) => {
  await gotoReadyShell(page);
  const eventId = "$media-notreq:example.invalid";
  await seedTimelineItems(page, [makeImageItem(eventId)]);

  const article = page.locator(`[data-event-id="${eventId}"]`);
  await expect(article).toBeVisible();
  const mediaCard = article.locator(".message-media");
  await expect(mediaCard).toBeVisible();
  await expect(mediaCard.getByText("photo.jpg")).toBeVisible();
  await expect(
    mediaCard.getByRole("button", { name: t("timeline.downloadMedia", { filename: "photo.jpg" }) })
  ).toBeVisible();
});

// ---------------------------------------------------------------------------
// 2. Download dispatch and pending transition
// ---------------------------------------------------------------------------

test("clicking Download dispatches download_media and row shows pending state", async ({ page }) => {
  await gotoReadyShell(page);
  const eventId = "$media-dispatch:example.invalid";
  await seedTimelineItems(page, [makeImageItem(eventId)]);
  await page.evaluate(() => window.__harness.clearInvocations());

  const article = page.locator(`[data-event-id="${eventId}"]`);
  const downloadBtn = article.locator(
    `button[aria-label="${t("timeline.downloadMedia", { filename: "photo.jpg" })}"]`
  );
  await expect(downloadBtn).toBeVisible();
  await downloadBtn.click();

  await expect
    .poll(() => page.evaluate(() => window.__harness.invocationsOf("download_media").length))
    .toBeGreaterThanOrEqual(1);

  // Push pending state from harness (Rust would do this after the command).
  await pushMediaDownloadState(page, eventId, { kind: "pending", progress: null });

  const mediaCard = article.locator(".message-media");
  await expect(mediaCard).toHaveAttribute("data-download-state", "pending");
  await expect(mediaCard.getByText(t("timeline.mediaDownloadPending"))).toBeVisible();
});

// ---------------------------------------------------------------------------
// 3. Progress bar renders for known bytes/total
// ---------------------------------------------------------------------------

test("progress bar is shown when progress bytes/total are available", async ({ page }) => {
  await gotoReadyShell(page);
  const eventId = "$media-progress:example.invalid";
  await seedTimelineItems(page, [makeImageItem(eventId)]);

  await pushMediaDownloadState(page, eventId, {
    kind: "pending",
    progress: { current: 50000, total: 100000 }
  });

  const article = page.locator(`[data-event-id="${eventId}"]`);
  const progressBar = article.locator('[role="progressbar"]');
  await expect(progressBar).toBeVisible();
  // 50% progress.
  await expect(progressBar).toHaveAttribute("aria-valuenow", "50");
  await expect(article.getByText(/50%/)).toBeVisible();
});

// ---------------------------------------------------------------------------
// 4. Indeterminate — no progress bar when progress is null
// ---------------------------------------------------------------------------

test("no progress bar when progress is null (indeterminate)", async ({ page }) => {
  await gotoReadyShell(page);
  const eventId = "$media-indet:example.invalid";
  await seedTimelineItems(page, [makeImageItem(eventId)]);

  await pushMediaDownloadState(page, eventId, { kind: "pending", progress: null });

  const article = page.locator(`[data-event-id="${eventId}"]`);
  await expect(article.locator('[role="progressbar"]')).toHaveCount(0);
  // Pending text label is still shown.
  await expect(article.getByText(t("timeline.mediaDownloadPending"))).toBeVisible();
});

// ---------------------------------------------------------------------------
// 5. Dedupe — no second download_media while pending
// ---------------------------------------------------------------------------

test("download button is disabled while pending, preventing duplicate dispatch", async ({
  page
}) => {
  await gotoReadyShell(page);
  const eventId = "$media-dedupe:example.invalid";
  await seedTimelineItems(page, [makeImageItem(eventId)]);

  // Set pending state without first clicking (simulates Rust-initiated download).
  await pushMediaDownloadState(page, eventId, { kind: "pending", progress: null });
  await page.evaluate(() => window.__harness.clearInvocations());

  const article = page.locator(`[data-event-id="${eventId}"]`);
  const mediaCard = article.locator(".message-media");
  // The download button (not retry) must be disabled while pending.
  const disabledBtn = mediaCard.locator(
    `button[aria-label="${t("timeline.downloadMedia", { filename: "photo.jpg" })}"]`
  );
  await expect(disabledBtn).toBeDisabled();
  // No invocation even if somehow triggered.
  await expect
    .poll(() => page.evaluate(() => window.__harness.invocationsOf("download_media").length))
    .toBe(0);
});

// ---------------------------------------------------------------------------
// 6. Ready image — img preview rendered
// ---------------------------------------------------------------------------

test("ready image state renders an img preview", async ({ page }) => {
  await gotoReadyShell(page);
  const eventId = "$media-ready-img:example.invalid";
  await seedTimelineItems(page, [makeImageItem(eventId)]);

  // Push ready state with a synthetic data-URL as source.
  const syntheticUrl = "data:image/gif;base64,R0lGODlhAQABAAAAACH5BAEKAAEALAAAAAABAAEAAAICTAEAOw==";
  await pushMediaDownloadState(page, eventId, {
    kind: "ready",
    source_ref: syntheticUrl,
    width: 800,
    height: 600,
    mime_type: "image/jpeg"
  });

  const article = page.locator(`[data-event-id="${eventId}"]`);
  // The ready+Image variant renders an <img>.
  const img = article.locator("img.message-media-image");
  await expect(img).toBeVisible();
  // #163: image-first layout — filename/mimetype/size are not persistent row
  // text, and hover/focus reveals image-scoped controls over the image.
  await expect(article.getByText("photo.jpg")).toHaveCount(0);
  await expect(article.getByText("image/jpeg")).toHaveCount(0);
  const hoverActions = article.locator(".message-media-hover-actions");
  await expect(hoverActions).toHaveCSS("opacity", "0");
  await img.hover();
  await expect(hoverActions).toHaveCSS("opacity", "1");
  await page.keyboard.press("Tab");
  await expect(hoverActions).toHaveCSS("opacity", "1");
  await expect(
    article.getByRole("button", { name: "Show media details for photo.jpg" })
  ).toBeVisible();
  await expect(
    article.getByRole("button", { name: t("timeline.downloadMedia", { filename: "photo.jpg" }) })
  ).toBeVisible();
});

test("ready image details action exposes metadata and click opens viewer without scroll loss", async ({
  page
}) => {
  await gotoReadyShell(page);
  const eventId = "$media-ready-img-viewer:example.invalid";
  await seedTimelineItems(page, [makeImageItem(eventId)]);

  const syntheticUrl = "data:image/gif;base64,R0lGODlhAQABAAAAACH5BAEKAAEALAAAAAABAAEAAAICTAEAOw==";
  await pushMediaDownloadState(page, eventId, {
    kind: "ready",
    source_ref: syntheticUrl,
    width: 800,
    height: 600,
    mime_type: "image/jpeg"
  });

  const article = page.locator(`[data-event-id="${eventId}"]`);
  await article.locator("img.message-media-image").hover();
  await article.getByRole("button", { name: "Show media details for photo.jpg" }).click();
  const details = page.getByRole("dialog", { name: "Media details" });
  await expect(details).toBeVisible();
  await expect(details.getByText("photo.jpg")).toBeVisible();
  await expect(details.getByText("image/jpeg")).toBeVisible();
  await expect(details.getByText("100 KB")).toBeVisible();
  await expect(details.getByText("800x600")).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(details).toHaveCount(0);

  const timeline = page.getByTestId("timeline-view");
  const beforeScrollTop = await timeline.evaluate((element) => element.scrollTop);
  await article.getByRole("button", { name: t("timeline.mediaOpenFile") }).click();
  const viewer = page.getByRole("dialog", { name: t("mediaGallery.viewerTitle") });
  await expect(viewer).toBeVisible();
  await expect(viewer.getByRole("img", { name: "photo.jpg" })).toBeVisible();
  await expect(viewer.getByRole("button", { name: "Close media viewer" })).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(viewer).toHaveCount(0);
  await expect
    .poll(() => timeline.evaluate((element) => element.scrollTop))
    .toBe(beforeScrollTop);
});

test("timeline media viewer keeps image inside the visible stage", async ({ page }) => {
  await page.setViewportSize({ width: 900, height: 520 });
  await gotoReadyShell(page);
  const eventId = "$media-ready-img-centered-viewer:example.invalid";
  await seedTimelineItems(page, [makeImageItem(eventId)]);

  const syntheticUrl = "data:image/gif;base64,R0lGODlhAQABAAAAACH5BAEKAAEALAAAAAABAAEAAAICTAEAOw==";
  await pushMediaDownloadState(page, eventId, {
    kind: "ready",
    source_ref: syntheticUrl,
    width: 4800,
    height: 3600,
    mime_type: "image/jpeg"
  });

  const article = page.locator(`[data-event-id="${eventId}"]`);
  await article.getByRole("button", { name: t("timeline.mediaOpenFile") }).click({ force: true });

  const viewer = page.getByRole("dialog", { name: t("mediaGallery.viewerTitle") });
  await expect(viewer).toBeVisible();
  const stage = page.locator(".media-viewer-stage");
  const image = page.locator(".media-viewer-image");
  await expect(stage).toBeVisible();
  await expect(image).toBeVisible();

  const [stageBox, imageBox, viewport] = await Promise.all([
    stage.boundingBox(),
    image.boundingBox(),
    page.viewportSize()
  ]);
  expect(stageBox).not.toBeNull();
  expect(imageBox).not.toBeNull();
  expect(viewport).not.toBeNull();
  if (!stageBox || !imageBox || !viewport) {
    return;
  }

  expect(imageBox.x).toBeGreaterThanOrEqual(stageBox.x - 0.5);
  expect(imageBox.y).toBeGreaterThanOrEqual(stageBox.y - 0.5);
  expect(imageBox.x + imageBox.width).toBeLessThanOrEqual(stageBox.x + stageBox.width + 0.5);
  expect(imageBox.y + imageBox.height).toBeLessThanOrEqual(stageBox.y + stageBox.height + 0.5);
  expect(imageBox.y + imageBox.height).toBeLessThanOrEqual(viewport.height + 0.5);

  const stageCenterX = stageBox.x + stageBox.width / 2;
  const stageCenterY = stageBox.y + stageBox.height / 2;
  const imageCenterX = imageBox.x + imageBox.width / 2;
  const imageCenterY = imageBox.y + imageBox.height / 2;
  expect(Math.abs(imageCenterX - stageCenterX)).toBeLessThanOrEqual(2);
  expect(Math.abs(imageCenterY - stageCenterY)).toBeLessThanOrEqual(2);
});

test("thread panel ready image preview fits inside the panel width", async ({
  page
}) => {
  await page.setViewportSize({ width: 900, height: 720 });
  await gotoReadyShell(page);
  await openThreadPane(page);
  const eventId = "$thread-media-ready-img:example.invalid";
  await seedTimelineItems(
    page,
    [
      {
        ...makeImageItem(eventId),
        in_reply_to_event_id: HARNESS_THREAD_ROOT_ID,
        thread_root: HARNESS_THREAD_ROOT_ID
      }
    ],
    3,
    HARNESS_THREAD_KEY
  );

  const syntheticUrl = "data:image/gif;base64,R0lGODlhAQABAAAAACH5BAEKAAEALAAAAAABAAEAAAICTAEAOw==";
  await pushMediaDownloadState(page, eventId, {
    kind: "ready",
    source_ref: syntheticUrl,
    width: 2048,
    height: 1188,
    mime_type: "image/jpeg"
  });

  const pane = page.locator('aside[aria-label="Context panel"]');
  const media = pane.locator(`[data-event-id="${eventId}"] .message-media`);
  const figure = media.locator(".message-media-figure");
  const image = media.locator("img.message-media-image");
  await expect(media).toHaveAttribute("data-download-state", "ready");
  await expect(image).toBeVisible();

  const [paneBox, mediaBox, figureBox, imageBox] = await Promise.all([
    pane.boundingBox(),
    media.boundingBox(),
    figure.boundingBox(),
    image.boundingBox()
  ]);
  expect(paneBox).not.toBeNull();
  expect(mediaBox).not.toBeNull();
  expect(figureBox).not.toBeNull();
  expect(imageBox).not.toBeNull();
  if (!paneBox || !mediaBox || !figureBox || !imageBox) {
    return;
  }

  const panelRight = paneBox.x + paneBox.width;
  for (const box of [mediaBox, figureBox, imageBox]) {
    expect(box.x).toBeGreaterThanOrEqual(paneBox.x - 0.5);
    expect(box.x + box.width).toBeLessThanOrEqual(panelRight + 0.5);
  }
  expect(figureBox.width / figureBox.height).toBeCloseTo(800 / 600, 1);
  await expect
    .poll(() => figure.evaluate((element) => getComputedStyle(element).overflow))
    .toBe("hidden");
});

// ---------------------------------------------------------------------------
// 6b. Panel resize keeps image and frame in step (#1594)
// ---------------------------------------------------------------------------

test("panel resize keeps image frames in step with their images", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 820 });
  await gotoReadyShell(page);

  const roomEventId = "$media-resize-room:example.invalid";
  const threadEventId = "$media-resize-thread:example.invalid";
  const syntheticUrl =
    "data:image/gif;base64,R0lGODlhAQABAAAAACH5BAEKAAEALAAAAAABAAEAAAICTAEAOw==";

  await openThreadPane(page);
  await seedTimelineItems(
    page,
    [
      {
        ...makeImageItem(threadEventId),
        in_reply_to_event_id: HARNESS_THREAD_ROOT_ID,
        thread_root: HARNESS_THREAD_ROOT_ID
      }
    ],
    3,
    HARNESS_THREAD_KEY
  );
  await pushMediaDownloadState(page, threadEventId, {
    kind: "ready",
    source_ref: syntheticUrl,
    width: 800,
    height: 600,
    mime_type: "image/jpeg"
  });

  await seedTimelineItems(page, [makeImageItem(roomEventId)]);
  await pushMediaDownloadState(page, roomEventId, {
    kind: "ready",
    source_ref: syntheticUrl,
    width: 800,
    height: 600,
    mime_type: "image/jpeg"
  });

  const pane = page.locator('aside[aria-label="Context panel"]');
  const roomMedia = page.locator(`[data-event-id="${roomEventId}"] .message-media`);
  const threadMedia = pane.locator(`[data-event-id="${threadEventId}"] .message-media`);
  const roomRow = page.locator(`[data-event-id="${roomEventId}"]`);
  const threadRow = pane.locator(`[data-event-id="${threadEventId}"]`);
  await expect(roomMedia.locator("img.message-media-image")).toBeVisible();
  await expect(threadMedia.locator("img.message-media-image")).toBeVisible();

  const boxes = async (media: Locator, row: Locator) => {
    const [rowBox, cardBox, figureBox, imageBox] = await Promise.all([
      row.boundingBox(),
      media.boundingBox(),
      media.locator(".message-media-figure").boundingBox(),
      media.locator("img.message-media-image").boundingBox()
    ]);
    if (!rowBox || !cardBox || !figureBox || !imageBox) {
      throw new Error("media row has no rendered box");
    }
    return { row: rowBox, card: cardBox, figure: figureBox, image: imageBox };
  };

  // Layout after a mount or a width change settles asynchronously in WebKit, so
  // the geometry is polled until it is consistent instead of sampled once.
  const expectInStep = async (media: Locator, row: Locator, ratio: number) => {
    let figureBox: Awaited<ReturnType<typeof boxes>>["figure"] | null = null;
    await expect
      .poll(
        async () => {
          const { row: rowBox, card, figure, image } = await boxes(media, row);
          figureBox = figure;
          const problems: string[] = [];
          // The image fills exactly the metadata-derived frame.
          if (Math.abs(image.width - figure.width) > 1) {
            problems.push(`image width ${image.width} != frame ${figure.width}`);
          }
          if (Math.abs(image.height - figure.height) > 1) {
            problems.push(`image height ${image.height} != frame ${figure.height}`);
          }
          if (Math.abs(figure.width / figure.height - ratio) > 0.05) {
            problems.push(`frame ratio ${figure.width / figure.height} != ${ratio}`);
          }
          // The frame stays inside its card and the card inside its own row: a
          // widened panel cannot spill the image over the sender line, and a
          // narrowed one cannot leave a taller box behind.
          if (figure.x < card.x - 0.5 || figure.y < card.y - 0.5) {
            problems.push("frame starts outside its card");
          }
          if (
            figure.x + figure.width > card.x + card.width + 0.5 ||
            figure.y + figure.height > card.y + card.height + 0.5
          ) {
            problems.push("frame overflows its card");
          }
          if (card.y + card.height > rowBox.y + rowBox.height + 0.5) {
            problems.push("card overflows its row");
          }
          return problems.join("; ");
        },
        { timeout: 5_000 }
      )
      .toBe("");
    if (!figureBox) {
      throw new Error("media frame never rendered");
    }
    return figureBox;
  };

  const initialThreadFigure = await expectInStep(threadMedia, threadRow, 800 / 600);
  const initialRoomFigure = await expectInStep(roomMedia, roomRow, 800 / 600);

  // Widen the panel past its starting width: the thread frame grows and its row
  // must grow with it, while the main timeline narrows.
  await dragResizer(page, t("workspace.resizeRightPanel"), -160);
  await expect
    .poll(() => pane.evaluate((element) => element.getBoundingClientRect().width))
    .toBeGreaterThan(390);
  const widenedThreadFigure = await expectInStep(threadMedia, threadRow, 800 / 600);
  const widenedRoomFigure = await expectInStep(roomMedia, roomRow, 800 / 600);
  expect(widenedThreadFigure.width).toBeGreaterThan(initialThreadFigure.width);
  expect(widenedRoomFigure.width).toBeLessThan(initialRoomFigure.width);

  // Narrow it below the starting width: both frames shrink with their cards.
  await dragResizer(page, t("workspace.resizeRightPanel"), 300);
  await expect
    .poll(() => pane.evaluate((element) => element.getBoundingClientRect().width))
    .toBe(320);
  const narrowedThreadFigure = await expectInStep(threadMedia, threadRow, 800 / 600);
  expect(narrowedThreadFigure.width).toBeLessThan(widenedThreadFigure.width);
  await expectInStep(roomMedia, roomRow, 800 / 600);
});

// ---------------------------------------------------------------------------
// 7. Ready file — download button (no img preview for non-image kind)
// ---------------------------------------------------------------------------

test("ready file state shows download button, not img element", async ({ page }) => {
  await gotoReadyShell(page);
  const eventId = "$media-ready-file:example.invalid";
  await seedTimelineItems(page, [makeFileItem(eventId)]);

  const syntheticUrl = "data:application/pdf;base64,JVBERi0=";
  await pushMediaDownloadState(page, eventId, {
    kind: "ready",
    source_ref: syntheticUrl,
    width: null,
    height: null,
    mime_type: "application/pdf"
  });

  const article = page.locator(`[data-event-id="${eventId}"]`);
  await expect(article.locator("img.message-media-image")).toHaveCount(0);
  await expect(
    article.getByRole("button", { name: t("timeline.downloadMedia", { filename: "document.pdf" }) })
  ).toBeVisible();
  await expect(article.locator("a.message-media-download")).toHaveCount(0);
});

test("ready file download button is repeatable without redispatching download_media", async ({
  page
}) => {
  await gotoReadyShell(page);
  const eventId = "$media-ready-file-download:example.invalid";
  await seedTimelineItems(page, [makeFileItem(eventId)]);

  const syntheticUrl = "data:application/pdf;base64,JVBERi0=";
  await pushMediaDownloadState(page, eventId, {
    kind: "ready",
    source_ref: syntheticUrl,
    width: null,
    height: null,
    mime_type: "application/pdf"
  });
  await page.evaluate(() => window.__harness.clearInvocations());

  const article = page.locator(`[data-event-id="${eventId}"]`);
  const mediaCard = article.locator(".message-media");
  const downloadButton = article.getByRole("button", {
    name: t("timeline.downloadMedia", { filename: "document.pdf" })
  });
  await expect(downloadButton).toBeVisible();
  await expect(downloadButton).toHaveClass(/message-media-download/);
  await expect(mediaCard).toHaveAttribute("data-download-state", "ready");

  await downloadButton.click();
  await downloadButton.click();
  await expect(mediaCard).toHaveAttribute("data-download-state", "ready");
  await expect(downloadButton).toBeVisible();
  expect(
    await page.evaluate(() => window.__harness.invocationsOf("download_media").length)
  ).toBe(0);
});

// ---------------------------------------------------------------------------
// 8. Failed state — error label and retry button
// ---------------------------------------------------------------------------

test("failed state renders error message and retry button", async ({ page }) => {
  await gotoReadyShell(page);
  const eventId = "$media-failed:example.invalid";
  await seedTimelineItems(page, [makeImageItem(eventId)]);

  await pushMediaDownloadState(page, eventId, { kind: "failed", failure_kind: "network" });

  const article = page.locator(`[data-event-id="${eventId}"]`);
  const mediaCard = article.locator(".message-media");
  await expect(mediaCard).toHaveAttribute("data-download-state", "failed");
  await expect(article.getByText(t("timeline.mediaDownloadFailed"))).toBeVisible();
  // Retry button replaces the standard download button.
  await expect(
    article.getByRole("button", { name: t("timeline.mediaDownloadRetry") })
  ).toBeVisible();
});

// ---------------------------------------------------------------------------
// 9. Retry dispatch after failure
// ---------------------------------------------------------------------------

test("retry button dispatches download_media after failure", async ({ page }) => {
  await gotoReadyShell(page);
  const eventId = "$media-retry:example.invalid";
  await seedTimelineItems(page, [makeImageItem(eventId)]);

  await pushMediaDownloadState(page, eventId, { kind: "failed", failure_kind: "sdk" });
  await page.evaluate(() => window.__harness.clearInvocations());

  const article = page.locator(`[data-event-id="${eventId}"]`);
  await article
    .getByRole("button", { name: t("timeline.mediaDownloadRetry") })
    .click();

  await expect
    .poll(() => page.evaluate(() => window.__harness.invocationsOf("download_media").length))
    .toBeGreaterThanOrEqual(1);
});

test("macOS media viewer leaves the native window buttons above its toolbar", async ({ page }) => {
  await page.setViewportSize({ width: 900, height: 520 });
  await gotoReadyShell(page);
  await page.evaluate(() => {
    // A Rust snapshot is always a fresh object; editing the live one in place
    // only reached the shell through an unrelated render.
    const snapshot = structuredClone(window.__harness.currentSnapshot());
    snapshot.state.domain.locale_profile.platform = "macos";
    window.__harness.setSnapshot(snapshot);
    window.__harness.pushStateUpdate();
  });
  const titlebar = page.locator('.titlebar[data-platform="macos"]');
  await expect(titlebar).toBeVisible();
  const titlebarBottom = await titlebar.evaluate((element) => element.getBoundingClientRect().bottom);
  const eventId = "$media-native-titlebar:example.invalid";
  await seedTimelineItems(page, [makeImageItem(eventId)]);
  await pushMediaDownloadState(page, eventId, {
    kind: "ready",
    source_ref: "data:image/gif;base64,R0lGODlhAQABAAAAACH5BAEKAAEALAAAAAABAAEAAAICTAEAOw==",
    width: 800, height: 600, mime_type: "image/jpeg"
  });
  await page.locator(`[data-event-id="${eventId}"]`).getByRole("button", { name: t("timeline.mediaOpenFile") }).click();
  const viewer = page.getByRole("dialog", { name: t("mediaGallery.viewerTitle") });
  await expect(viewer).toBeVisible();
  const toolbar = await viewer.locator(".media-viewer-header").boundingBox();
  expect(toolbar!.y).toBeGreaterThanOrEqual(titlebarBottom);
  const bounds = (await viewer.boundingBox())!;
  expect(bounds.y + bounds.height).toBeLessThanOrEqual(520);
  await expect(viewer.getByRole("button", { name: "Close media viewer" })).toBeInViewport();
  await expect(viewer.locator(".media-viewer-image")).toBeInViewport();
  await page.keyboard.press("Escape");
  await expect(viewer).toHaveCount(0);
});

test("short encrypted image keeps both controls and encryption badge inside its frame (#1574)", async ({ page }) => {
  await gotoReadyShell(page);
  const eventId = "$media-ready-img:example.invalid";
  const item = makeImageItem(eventId);
  item.media = {
    ...(item.media as Record<string, unknown>),
    width: 4000,
    height: 50,
    source: { mxc_uri: "mxc://example.invalid/abc", encrypted: true, encryption_version: null }
  };
  await seedTimelineItems(page, [item]);

  // Push ready state with a synthetic data-URL as source.
  const syntheticUrl = "data:image/gif;base64,R0lGODlhAQABAAAAACH5BAEKAAEALAAAAAABAAEAAAICTAEAOw==";
  await pushMediaDownloadState(page, eventId, {
    kind: "ready",
    source_ref: syntheticUrl,
    width: 4000,
    height: 50,
    mime_type: "image/jpeg"
  });

  const article = page.locator(`[data-event-id="${eventId}"]`);
  // The ready+Image variant renders an <img>.
  const img = article.locator("img.message-media-image");
  await expect(img).toBeVisible();
  // #163: image-first layout — filename/mimetype/size are not persistent row
  // text, and hover/focus reveals image-scoped controls over the image.
  await expect(article.getByText("photo.jpg")).toHaveCount(0);
  await expect(article.getByText("image/jpeg")).toHaveCount(0);
  const hoverActions = article.locator(".message-media-hover-actions");
  await expect(hoverActions).toHaveCSS("opacity", "0");
  const frame = await article.locator(".message-media-figure").boundingBox();
  expect(frame).not.toBeNull();
  for (const control of await article.locator(".message-media-hover-action, .message-media-image-badge").all()) {
    const box = await control.boundingBox();
    expect(box).not.toBeNull();
    expect(box!.y).toBeGreaterThanOrEqual(frame!.y);
    expect(box!.y + box!.height).toBeLessThanOrEqual(frame!.y + frame!.height + 1);
    expect(box!.x).toBeGreaterThanOrEqual(frame!.x);
    expect(box!.x + box!.width).toBeLessThanOrEqual(frame!.x + frame!.width + 1);
  }
  await img.hover();
  await expect(hoverActions).toHaveCSS("opacity", "1");
  await page.keyboard.press("Tab");
  await expect(hoverActions).toHaveCSS("opacity", "1");
  await expect(
    article.getByRole("button", { name: "Show media details for photo.jpg" })
  ).toBeVisible();
  await expect(
    article.getByRole("button", { name: t("timeline.downloadMedia", { filename: "photo.jpg" }) })
  ).toBeVisible();
});

// ---------------------------------------------------------------------------
// #2096: inline previews read Core's media cache, never the Downloads folder.
// ---------------------------------------------------------------------------

function makeAttachmentItem(
  eventId: string,
  attachment: {
    filename: string;
    mimetype: string | null;
    size: number;
    kind?: string;
  }
): Record<string, unknown> {
  return {
    id: { Event: { event_id: eventId } },
    sender: "@harness-user:example.invalid",
    sender_label: "Harness User",
    body: null,
    timestamp_ms: 1_800_000_500_000,
    in_reply_to_event_id: null,
    thread_root: null,
    thread_summary: null,
    reactions: [],
    can_react: false,
    is_redacted: false,
    is_hidden: false,
    can_redact: false,
    is_edited: false,
    can_edit: false,
    media: {
      kind: attachment.kind ?? "File",
      filename: attachment.filename,
      source: { mxc_uri: "mxc://example.invalid/preview", encrypted: false, encryption_version: null },
      mimetype: attachment.mimetype,
      size: attachment.size,
      width: null,
      height: null,
      thumbnail: null
    },
    actions: {
      can_copy: false,
      can_reply: true,
      can_permalink: false,
      permalink: null,
      can_view_source: false,
      can_forward: false
    }
  };
}

const PREVIEW_SOURCE_REF = "download/1234567890123456/6543210987654321";

function readyPreviewState(mimeType: string): unknown {
  return {
    kind: "ready",
    source_ref: PREVIEW_SOURCE_REF,
    width: null,
    height: null,
    mime_type: mimeType
  };
}

type SeenVideoPlayer = { src: string | null; label: string | null; controls: boolean };

/**
 * #2350: a playable source for the inline player, so the media stack does not
 * report the format as unsupported. 0.1 s of 8 kHz mono 8-bit unsigned PCM.
 */
function silentWavBytes(): number[] {
  const sampleCount = 800;
  const bytes = new Uint8Array(44 + sampleCount);
  const view = new DataView(bytes.buffer);
  const ascii = (offset: number, text: string) => {
    for (let index = 0; index < text.length; index += 1) {
      bytes[offset + index] = text.charCodeAt(index);
    }
  };
  ascii(0, "RIFF");
  view.setUint32(4, 36 + sampleCount, true);
  ascii(8, "WAVEfmt ");
  view.setUint32(16, 16, true); // fmt chunk size
  view.setUint16(20, 1, true); // PCM
  view.setUint16(22, 1, true); // mono
  view.setUint32(24, 8000, true); // sample rate
  view.setUint32(28, 8000, true); // byte rate
  view.setUint16(32, 1, true); // block align
  view.setUint16(34, 8, true); // bits per sample
  ascii(36, "data");
  view.setUint32(40, sampleCount, true);
  bytes.fill(128, 44); // unsigned 8-bit silence
  return Array.from(bytes);
}

test("a small text attachment previews its first lines without writing to Downloads", async ({
  page
}) => {
  await gotoReadyShell(page);
  const eventId = "$media-text-preview:example.invalid";
  const fullText = Array.from({ length: 40 }, (_, index) => `line ${index} of the log`).join("\n");
  await page.evaluate((text) => {
    window.__harness.setCommandResponse("read_downloaded_media_text", text);
  }, fullText);
  await seedTimelineItems(page, [
    makeAttachmentItem(eventId, { filename: "server.log", mimetype: "text/plain", size: 2048 })
  ]);
  const article = page.locator(`[data-event-id="${eventId}"]`);
  const mediaCard = article.locator(".message-media");

  // The card fetches a small text file itself: no click, and no save dialog.
  await expectFileDemand(page, eventId);
  await expect(mediaCard.locator(".message-media-text-preview")).toHaveCount(0);

  await pushMediaDownloadState(page, eventId, readyPreviewState("text/plain"));

  const preview = mediaCard.locator(".message-media-text-preview");
  await expect(preview).toBeVisible();
  await expect(preview).toContainText("line 0 of the log");
  await expect(preview).not.toContainText("line 30 of the log");

  // Clicking the card opens the whole file; the tile keeps saving to Downloads.
  await mediaCard.locator(".message-media-title").click();
  // The dialog is named after the file, and its header repeats the name.
  const dialog = page.getByRole("dialog", { name: "server.log" });
  await expect(dialog).toBeVisible();
  await expect(dialog.getByRole("heading", { name: "server.log" })).toBeVisible();
  await expect(dialog.locator(".media-text-preview-body")).toHaveText(fullText);

  expect(
    await page.evaluate(() => window.__harness.invocationsOf("read_downloaded_media_text").length)
  ).toBe(1);
  expect(
    await page.evaluate(() => window.__harness.invocationsOf("save_downloaded_media").length)
  ).toBe(0);
  expect(
    await page.evaluate(() => window.__harness.invocationsOf("default_media_save_path").length)
  ).toBe(0);
});

test("a text attachment above the preview limit is neither fetched nor previewed", async ({
  page
}) => {
  await gotoReadyShell(page);
  const eventId = "$media-text-too-large:example.invalid";
  await page.evaluate(() => {
    window.__harness.setCommandResponse("read_downloaded_media_text", "should not be read");
  });
  await seedTimelineItems(page, [
    makeAttachmentItem(eventId, {
      filename: "dump.log",
      mimetype: "text/plain",
      size: 256 * 1024 + 1
    })
  ]);
  const mediaCard = page.locator(`[data-event-id="${eventId}"]`).locator(".message-media");
  await expect(mediaCard).toBeVisible();
  await expect(
    mediaCard.getByRole("button", { name: t("timeline.downloadMedia", { filename: "dump.log" }) })
  ).toBeVisible();

  await page.waitForTimeout(300);
  expect(await page.evaluate(() => window.__harness.invocationsOf("download_media").length)).toBe(0);
  expect(
    await page.evaluate(() => window.__harness.invocationsOf("read_downloaded_media_text").length)
  ).toBe(0);
  await expect(mediaCard.locator(".message-media-text-preview")).toHaveCount(0);
});

const THREE_PAGE_PDF = Array.from(
  readFileSync(fileURLToPath(new URL("../src/test/fixtures/three-pages.pdf", import.meta.url)))
);

const CJK_UNEMBEDDED_PDF = Array.from(
  readFileSync(
    fileURLToPath(new URL("../src/test/fixtures/cjk-unembedded-font.pdf", import.meta.url))
  )
);

async function saveCallCount(page: Page): Promise<number> {
  return page.evaluate(
    () =>
      window.__harness.invocationsOf("save_downloaded_media").length +
      window.__harness.invocationsOf("default_media_save_path").length
  );
}

test("a downloaded PDF shows page 1, opens in the viewer and pages without saving", async ({
  page
}) => {
  const mediaRequests: string[] = [];
  page.on("request", (request) => {
    if (request.url().includes("koushi-media")) {
      mediaRequests.push(request.url());
    }
  });
  await gotoReadyShell(page);
  const eventId = "$media-pdf-preview:example.invalid";
  await page.evaluate((bytes) => {
    window.__harness.setCommandResponse("read_downloaded_media_pdf", () => bytes);
  }, THREE_PAGE_PDF);
  await seedTimelineItems(page, [
    makeAttachmentItem(eventId, {
      filename: "report.pdf",
      mimetype: "application/pdf",
      size: THREE_PAGE_PDF.length
    })
  ]);
  const mediaCard = page.locator(`[data-event-id="${eventId}"]`).locator(".message-media");

  await expectFileDemand(page, eventId);
  await pushMediaDownloadState(page, eventId, readyPreviewState("application/pdf"));

  // The thumbnail is page 1 drawn by the bundled pdf.js worker (no network).
  const thumbnail = mediaCard.locator(".message-media-pdf-thumbnail");
  await expect(thumbnail).toBeVisible();
  await expect
    .poll(() => thumbnail.evaluate((image: HTMLImageElement) => image.naturalWidth))
    .toBeGreaterThan(0);

  await thumbnail.click();
  const dialog = page.getByRole("dialog", { name: "report.pdf" });
  await expect(dialog).toBeVisible();
  await expect(dialog.getByText(t("timeline.pdfViewerPage", { page: 1, count: 3 }))).toBeVisible();
  const canvas = dialog.locator("canvas");
  await expect(canvas).toBeVisible();
  const paintedPixels = () =>
    canvas.evaluate((element: HTMLCanvasElement) => {
      const data = element.getContext("2d")?.getImageData(0, 0, element.width, element.height).data;
      let dark = 0;
      for (let index = 0; data && index < data.length; index += 4) {
        if (data[index] < 128) dark += 1;
      }
      return dark;
    });
  await expect.poll(paintedPixels).toBeGreaterThan(0);

  // It opens fitted to the body's width: the page neither overflows nor leaves
  // the dialog's width unused.
  const body = dialog.locator(".media-pdf-viewer-body");
  const fitted = () =>
    body.evaluate((element: HTMLElement) => {
      const canvasElement = element.querySelector("canvas");
      const style = getComputedStyle(element);
      const room =
        element.clientWidth - parseFloat(style.paddingInlineStart) - parseFloat(style.paddingInlineEnd);
      return {
        overflows: element.scrollWidth > element.clientWidth,
        gap: room - (canvasElement?.getBoundingClientRect().width ?? 0)
      };
    });
  await expect.poll(async () => (await fitted()).gap).toBeLessThan(2);
  expect((await fitted()).overflows).toBe(false);
  await expect(dialog.getByRole("button", { name: t("timeline.pdfViewerFitWidth") })).toHaveAttribute(
    "aria-pressed",
    "true"
  );

  await dialog.getByRole("button", { name: t("timeline.pdfViewerNext") }).click();
  await expect(dialog.getByText(t("timeline.pdfViewerPage", { page: 2, count: 3 }))).toBeVisible();
  const zoomLevel = dialog.locator(".media-pdf-viewer-zoom");
  const fittedLevel = await zoomLevel.textContent();
  // The fixture's 200pt page fits above the largest step, so zoom steps down.
  await dialog.getByRole("button", { name: t("timeline.pdfViewerZoomOut") }).click();
  await expect(zoomLevel).not.toHaveText(fittedLevel ?? "");
  await expect(zoomLevel).toHaveText(/^(50|75|100|125|150|200|300)%$/);
  await expect.poll(paintedPixels).toBeGreaterThan(0);

  // Zooming several steps at once must not strand a stale page or an error.
  const zoomOut = dialog.getByRole("button", { name: t("timeline.pdfViewerZoomOut") });
  await zoomOut.click();
  await zoomOut.click();
  await dialog.getByRole("button", { name: t("timeline.pdfViewerNext") }).click();
  await expect(dialog.getByText(t("timeline.pdfViewerPage", { page: 3, count: 3 }))).toBeVisible();
  await expect.poll(paintedPixels).toBeGreaterThan(0);
  await expect(dialog.getByText(t("timeline.mediaPdfPreviewFailed"))).toHaveCount(0);
  // A PDF whose fonts are all drawable is not reported as partial.
  await expect(dialog.getByText(t("timeline.pdfContentPartial"))).toHaveCount(0);
  await expect(mediaCard.getByText(t("timeline.pdfContentPartial"))).toHaveCount(0);

  expect(await saveCallCount(page)).toBe(0);
  expect(mediaRequests).toEqual([]);
});

test("a PDF with a font that cannot be loaded says some content could not be displayed", async ({
  page
}) => {
  await gotoReadyShell(page);
  const eventId = "$media-pdf-partial:example.invalid";
  await page.evaluate((bytes) => {
    window.__harness.setCommandResponse("read_downloaded_media_pdf", () => bytes);
  }, CJK_UNEMBEDDED_PDF);
  await seedTimelineItems(page, [
    makeAttachmentItem(eventId, {
      filename: "japanese.pdf",
      mimetype: "application/pdf",
      size: CJK_UNEMBEDDED_PDF.length
    })
  ]);
  const mediaCard = page.locator(`[data-event-id="${eventId}"]`).locator(".message-media");
  await expectFileDemand(page, eventId);
  await pushMediaDownloadState(page, eventId, readyPreviewState("application/pdf"));
  await expect(mediaCard.locator(".message-media-pdf-thumbnail")).toBeVisible();
  await expect(mediaCard.getByText(t("timeline.pdfContentPartial"))).toBeVisible();

  await mediaCard.locator(".message-media-pdf-thumbnail").click();
  const dialog = page.getByRole("dialog", { name: "japanese.pdf" });
  await expect(dialog.getByText(t("timeline.pdfContentPartial"))).toBeVisible();
});

test("a PDF above the byte cap is neither fetched nor previewed", async ({ page }) => {
  await gotoReadyShell(page);
  const eventId = "$media-pdf-too-large:example.invalid";
  await page.evaluate(() => {
    window.__harness.setCommandResponse("read_downloaded_media_pdf", () => []);
  });
  await seedTimelineItems(page, [
    makeAttachmentItem(eventId, {
      filename: "huge.pdf",
      mimetype: "application/pdf",
      size: 32 * 1024 * 1024 + 1
    })
  ]);
  const mediaCard = page.locator(`[data-event-id="${eventId}"]`).locator(".message-media");
  await expect(mediaCard).toContainText(t("timeline.mediaPdfTooLarge"));
  await page.waitForTimeout(300);
  expect(await page.evaluate(() => window.__harness.invocationsOf("download_media").length)).toBe(0);
  expect(
    await page.evaluate(() => window.__harness.invocationsOf("read_downloaded_media_pdf").length)
  ).toBe(0);
  await expect(mediaCard.locator(".message-media-pdf-thumbnail")).toHaveCount(0);
  expect(await saveCallCount(page)).toBe(0);
});

test("a downloaded audio attachment plays inline from the media cache", async ({ page }) => {
  await gotoReadyShell(page);
  const eventId = "$media-audio:example.invalid";
  // #2350: the element must be able to decode these bytes, otherwise the
  // media stack's error legitimately replaces the player with the format note.
  const bytes = silentWavBytes();
  await page.evaluate((wav) => {
    window.__harness.setCommandResponse("read_downloaded_media_bytes", () => wav);
  }, bytes);
  await seedTimelineItems(page, [
    makeAttachmentItem(eventId, { filename: "voice.wav", mimetype: "audio/wav", size: bytes.length })
  ]);
  const mediaCard = page.locator(`[data-event-id="${eventId}"]`).locator(".message-media");
  await expect(mediaCard).toBeVisible();
  await expect(mediaCard.locator("audio")).toHaveCount(0);

  await pushMediaDownloadState(page, eventId, readyPreviewState("audio/wav"));

  const player = mediaCard.locator("audio");
  await expect(player).toBeVisible();
  await expect(player).toHaveAttribute("controls", "");
  // #2315: the player plays a `blob:` URL built from IPC bytes, not the custom scheme.
  await expect(player).toHaveAttribute("src", /^blob:/);
  expect(
    await page.evaluate(() => window.__harness.invocationsOf("read_downloaded_media_bytes").length)
  ).toBe(1);
  await expect(player).toHaveAttribute(
    "aria-label",
    t("timeline.mediaAudioPlayer", { filename: "voice.wav" })
  );
  // #2350: a supported source keeps the player and shows no format note;
  // readyState > 0 (HAVE_METADATA) under preload="metadata" proves the media
  // stack accepted the container and metadata without erroring.
  await expect
    .poll(() => player.evaluate((element) => (element as HTMLMediaElement).readyState))
    .toBeGreaterThan(0);
  await expect(mediaCard).not.toContainText(t("timeline.mediaPlayerUnsupportedFormat"));
  // An audio attachment never fetches itself, and nothing was saved.
  expect(await page.evaluate(() => window.__harness.invocationsOf("download_media").length)).toBe(0);
  expect(
    await page.evaluate(() => window.__harness.invocationsOf("save_downloaded_media").length)
  ).toBe(0);
  expect(
    await page.evaluate(() => window.__harness.invocationsOf("default_media_save_path").length)
  ).toBe(0);
  // The tile is still the save control.
  await expect(
    mediaCard.getByRole("button", { name: t("timeline.downloadMedia", { filename: "voice.wav" }) })
  ).toBeVisible();
});

test("a downloaded video attachment the decoder cannot play says so and keeps the save action (#2350)", async ({
  page
}) => {
  await gotoReadyShell(page);
  const eventId = "$media-video:example.invalid";
  await page.evaluate(() => {
    window.__harness.setCommandResponse("read_downloaded_media_bytes", () => [0, 1, 2, 3]);
  });
  await seedTimelineItems(page, [
    makeAttachmentItem(eventId, { filename: "clip.mp4", mimetype: "video/mp4", size: 900000 })
  ]);
  const mediaCard = page.locator(`[data-event-id="${eventId}"]`).locator(".message-media");
  await expect(mediaCard.locator("video")).toHaveCount(0);
  // #2315: the player mounts from the IPC bytes over a `blob:` URL. These four
  // bytes decode to nothing, so #2350 then replaces it; record the element as
  // it appears, before the media stack reports the error.
  await page.evaluate(() => {
    const seen: SeenVideoPlayer = { src: null, label: null, controls: false };
    (window as Window & { __seenVideoPlayer?: SeenVideoPlayer }).__seenVideoPlayer = seen;
    const observer = new MutationObserver(() => {
      const video = document.querySelector<HTMLVideoElement>(".message-media video");
      if (video === null) {
        return;
      }
      seen.src = video.getAttribute("src");
      seen.label = video.getAttribute("aria-label");
      seen.controls = video.hasAttribute("controls");
      observer.disconnect();
    });
    observer.observe(document.body, { childList: true, subtree: true });
  });
  await pushMediaDownloadState(page, eventId, readyPreviewState("video/mp4"));

  await expect(mediaCard).toContainText(t("timeline.mediaPlayerUnsupportedFormat"));
  await expect(mediaCard.locator("video, audio")).toHaveCount(0);
  const seen = await page.evaluate(
    () => (window as Window & { __seenVideoPlayer?: SeenVideoPlayer }).__seenVideoPlayer ?? null
  );
  expect(seen).not.toBeNull();
  expect(seen?.src).toMatch(/^blob:/);
  expect(seen?.controls).toBe(true);
  expect(seen?.label).toBe(t("timeline.mediaVideoPlayer", { filename: "clip.mp4" }));
  expect(
    await page.evaluate(() => window.__harness.invocationsOf("read_downloaded_media_bytes").length)
  ).toBe(1);
  expect(await saveCallCount(page)).toBe(0);
  // The card's save action stays available next to the note.
  await expect(
    mediaCard.getByRole("button", { name: t("timeline.downloadMedia", { filename: "clip.mp4" }) })
  ).toBeVisible();
});

test("a media file above the player cap shows the too-large note and no player (#2315)", async ({ page }) => {
  await gotoReadyShell(page);
  const eventId = "$media-video-too-large:example.invalid";
  await page.evaluate(() => {
    window.__harness.setCommandResponse("read_downloaded_media_bytes", () => {
      throw "media-player:too-large";
    });
  });
  await seedTimelineItems(page, [
    makeAttachmentItem(eventId, { filename: "big.mp4", mimetype: "video/mp4", size: 900000 })
  ]);
  await pushMediaDownloadState(page, eventId, readyPreviewState("video/mp4"));
  const mediaCard = page.locator(`[data-event-id="${eventId}"]`).locator(".message-media");
  await expect(mediaCard).toContainText(t("timeline.mediaPlayerTooLarge"));
  await expect(mediaCard.locator("video")).toHaveCount(0);
  await expect(
    mediaCard.getByRole("button", { name: t("timeline.downloadMedia", { filename: "big.mp4" }) })
  ).toBeVisible();
});

// #2097: what Core's `read_downloaded_media_markdown` answers for the fixture
// document below. The Rust tests prove the rendering and the sanitizing; these
// tests prove what the shell draws from that DTO.
const FILLER = Array.from({ length: 60 }, (_, index) => `<p>Filler paragraph ${index}.</p>`).join("");
const MARKDOWN_DOCUMENT_DTO = {
  html:
    '<h1 id="md-h0">Release plan</h1><p>Intro with <strong>bold</strong> and <code>code</code>.</p>' +
    '<h2 id="md-h1">Details</h2><table><thead><tr><th>Step</th><th>Owner</th></tr></thead>' +
    '<tbody><tr><td>Build</td><td>Ana</td></tr></tbody></table>' +
    '<pre><code class="language-rust">fn main() {}\n</code></pre>' +
    FILLER +
    '<h3 id="md-h2">Closing notes</h3><p>&lt;script&gt;alert(1)&lt;/script&gt;</p>',
  plain_text: "Release plan\nIntro with bold and code.\nDetails\n<script>alert(1)</script>",
  code_blocks: [{ language: "rust", body: "fn main() {}\n" }]
};

async function openMarkdownCard(
  page: Page,
  eventId: string,
  dto: unknown,
  attachment: { filename: string; mimetype: string | null; size: number }
) {
  await gotoReadyShell(page);
  await page.evaluate((response) => {
    window.__harness.setCommandResponse("read_downloaded_media_markdown", response);
  }, dto);
  await seedTimelineItems(page, [makeAttachmentItem(eventId, attachment)]);
  await expectFileDemand(page, eventId);
  await pushMediaDownloadState(page, eventId, readyPreviewState(attachment.mimetype ?? "text/markdown"));
  return page.locator(`[data-event-id="${eventId}"]`).locator(".message-media");
}

test("a .md attachment shows its first blocks rendered, not as raw Markdown (#2097)", async ({
  page
}) => {
  const card = await openMarkdownCard(page, "$md-card:example.invalid", MARKDOWN_DOCUMENT_DTO, {
    filename: "plan.md",
    mimetype: "text/markdown",
    size: 4096
  });
  const preview = card.locator(".message-media-doc-preview");
  await expect(preview.getByRole("heading", { name: "Release plan" })).toBeVisible();
  await expect(preview.locator("strong")).toHaveText("bold");
  await expect(preview).not.toContainText("Closing notes");
  for (const raw of ["# ", "**", "`"]) {
    expect(await preview.innerText()).not.toContain(raw);
  }
  // The plain-text preview is not drawn for a document.
  await expect(card.locator(".message-media-text-preview")).toHaveCount(0);
});

test("clicking a .md card opens the whole document in the right panel with a working table of contents (#2097)", async ({
  page
}) => {
  const card = await openMarkdownCard(page, "$md-open:example.invalid", MARKDOWN_DOCUMENT_DTO, {
    filename: "plan.md",
    mimetype: "text/markdown",
    size: 4096
  });
  await card.locator(".message-media-doc-preview").click();

  const document = page.getByTestId("markdown-document");
  await expect(document).toBeVisible();
  await expect(document.getByRole("heading", { name: "Closing notes" })).toBeAttached();
  await expect(document.getByRole("cell", { name: "Ana" })).toBeVisible();
  expect(
    await page.evaluate(() => window.__harness.invocationsOf("save_downloaded_media").length)
  ).toBe(0);

  // (d) A fenced block is drawn as the message body draws it: a code block with
  // the language class. Messages have no syntax highlighter, so neither does this.
  await expect(document.locator(".message-code-block-pre code.language-rust")).toHaveText(
    "fn main() {}"
  );

  // (c) The table of contents lists h1-h3 and an entry moves to its heading.
  const toc = document.getByRole("navigation", { name: t("timeline.mediaDocumentContents") });
  await expect(toc.getByRole("button")).toHaveText(["Release plan", "Details", "Closing notes"]);
  await expect(document.getByRole("heading", { name: "Closing notes" })).not.toBeInViewport();
  await toc.getByRole("button", { name: "Closing notes" }).click();
  await expect(document.getByRole("heading", { name: "Closing notes" })).toBeInViewport();
});

test("a .md without headings has no table of contents (#2097)", async ({ page }) => {
  const card = await openMarkdownCard(
    page,
    "$md-flat:example.invalid",
    { html: "<p>Just a paragraph.</p>", plain_text: "Just a paragraph.", code_blocks: [] },
    { filename: "note.md", mimetype: "text/markdown", size: 64 }
  );
  await card.locator(".message-media-doc-preview").click();
  await expect(page.getByTestId("markdown-document")).toContainText("Just a paragraph.");
  await expect(page.getByRole("navigation", { name: t("timeline.mediaDocumentContents") })).toHaveCount(0);
});

test("markup in a document is shown literally and never runs (#2097)", async ({ page }) => {
  // Core turns raw HTML into text; this also feeds the renderer markup Core would
  // never send, to prove the shell does not execute or mount it either.
  const card = await openMarkdownCard(
    page,
    "$md-script:example.invalid",
    {
      html:
        "<p>&lt;script&gt;alert(1)&lt;/script&gt;</p>" +
        "<script>window.__markdownXss = true</script><p>after</p>",
      plain_text: "<script>alert(1)</script>after",
      code_blocks: []
    },
    { filename: "evil.md", mimetype: "text/markdown", size: 128 }
  );
  await card.locator(".message-media-doc-preview").click();
  const document = page.getByTestId("markdown-document");
  await expect(document).toContainText("<script>alert(1)</script>");
  await expect(document.locator("script")).toHaveCount(0);
  expect(await page.evaluate(() => (window as unknown as { __markdownXss?: boolean }).__markdownXss)).toBeUndefined();
});

// #2119: a client or homeserver that sends no useful MIME type for a
// `.markdown` file must not hide the document path the extension promises; the
// extension decides when the type names no format.
test("a .markdown attachment with a generic MIME type still shows its document (#2119)", async ({
  page
}) => {
  const card = await openMarkdownCard(
    page,
    "$md-generic-mime:example.invalid",
    MARKDOWN_DOCUMENT_DTO,
    { filename: "notes.markdown", mimetype: "application/octet-stream", size: 4096 }
  );
  const preview = card.locator(".message-media-doc-preview");
  await expect(preview.getByRole("heading", { name: "Release plan" })).toBeVisible();
  await expect(card.locator(".message-media-text-preview")).toHaveCount(0);
  expect(
    await page.evaluate(() => window.__harness.invocationsOf("read_downloaded_media_markdown").length)
  ).toBe(1);
  expect(
    await page.evaluate(() => window.__harness.invocationsOf("read_downloaded_media_text").length)
  ).toBe(0);
});

test("a .md above the preview limit keeps the plain card and is not fetched (#2097)", async ({
  page
}) => {
  await gotoReadyShell(page);
  const eventId = "$md-too-large:example.invalid";
  await page.evaluate((response) => {
    window.__harness.setCommandResponse("read_downloaded_media_markdown", response);
  }, MARKDOWN_DOCUMENT_DTO);
  await seedTimelineItems(page, [
    makeAttachmentItem(eventId, {
      filename: "huge.md",
      mimetype: "text/markdown",
      size: 256 * 1024 + 1
    })
  ]);
  const card = page.locator(`[data-event-id="${eventId}"]`).locator(".message-media");
  await expect(
    card.getByRole("button", { name: t("timeline.downloadMedia", { filename: "huge.md" }) })
  ).toBeVisible();
  await page.waitForTimeout(300);
  expect(await page.evaluate(() => window.__harness.invocationsOf("download_media").length)).toBe(0);
  expect(
    await page.evaluate(() => window.__harness.invocationsOf("read_downloaded_media_markdown").length)
  ).toBe(0);
  await expect(card.locator(".message-media-doc-preview")).toHaveCount(0);
});

test("a .txt attachment keeps the plain-text preview (#2097)", async ({ page }) => {
  await gotoReadyShell(page);
  const eventId = "$txt-plain:example.invalid";
  await page.evaluate(() => {
    window.__harness.setCommandResponse("read_downloaded_media_text", "# not a heading\nsecond");
  });
  await seedTimelineItems(page, [
    makeAttachmentItem(eventId, { filename: "notes.txt", mimetype: "text/plain", size: 64 })
  ]);
  await expectFileDemand(page, eventId);
  await pushMediaDownloadState(page, eventId, readyPreviewState("text/plain"));
  const card = page.locator(`[data-event-id="${eventId}"]`).locator(".message-media");
  await expect(card.locator(".message-media-text-preview")).toContainText("# not a heading");
  await expect(card.locator(".message-media-doc-preview")).toHaveCount(0);
  expect(
    await page.evaluate(() => window.__harness.invocationsOf("read_downloaded_media_markdown").length)
  ).toBe(0);
});

const QUOTABLE_MARKDOWN_DOCUMENT_DTO = {
  html:
    '<h1 id="md-h0">Release plan</h1>' +
    "<p>Intro with <strong>bold</strong> and <code>code</code>.</p>" +
    '<h2 id="md-h1">Details</h2>' +
    "<table><thead><tr><th>Step</th><th>Owner</th></tr></thead>" +
    "<tbody><tr><td>Build</td><td>Ana</td></tr></tbody></table>" +
    '<pre><code class="language-rust">fn main() {}\n</code></pre>',
  plain_text: "Release plan\nIntro with bold and code.\nDetails\nStep Owner\nBuild Ana\nfn main() {}",
  code_blocks: [{ language: "rust", body: "fn main() {}\n" }],
  blocks: [
    { index: 0, heading_path: [], quote_text: "Release plan" },
    { index: 1, heading_path: ["Release plan"], quote_text: "Intro with bold and code." },
    { index: 2, heading_path: ["Release plan"], quote_text: "Details" },
    { index: 3, heading_path: ["Release plan", "Details"], quote_text: "Step" },
    { index: 4, heading_path: ["Release plan", "Details"], quote_text: "Owner" },
    { index: 5, heading_path: ["Release plan", "Details"], quote_text: "Build" },
    { index: 6, heading_path: ["Release plan", "Details"], quote_text: "Ana" },
    { index: 7, heading_path: ["Release plan", "Details"], quote_text: "fn main() {}" }
  ]
};

test("selecting one block in a .md document offers Reply and prefills the file thread composer (#2097)", async ({
  page
}) => {
  const eventId = "$md-quote-reply:example.invalid";
  const card = await openMarkdownCard(page, eventId, QUOTABLE_MARKDOWN_DOCUMENT_DTO, {
    filename: "plan.md",
    mimetype: "text/markdown",
    size: 2048
  });

  await page.evaluate((rootEventId) => {
    window.__harness.setCommandResponse("open_thread", () => {
      const snapshot = window.__harness.currentSnapshot();
      const next = {
        ...snapshot,
        state: {
          ...snapshot.state,
          ui: {
            ...snapshot.state.ui,
            thread: {
              kind: "open",
              room_id: "!harness-room:example.invalid",
              root_event_id: rootEventId,
              intent: "newThreadDraft",
              is_subscribed: true,
              staged_uploads: [],
              composer: {
                ...snapshot.state.ui.timeline.composer,
                mode: "Plain",
                draft: "",
                document: { version: 2, inlines: [] }
              }
            }
          }
        }
      };
      window.__harness.setSnapshot(next);
      return next;
    });
    window.__harness.setCommandResponse("set_thread_composer_reply_target", (args) => {
      const snapshot = window.__harness.currentSnapshot();
      const targetId = (args as { eventId?: string } | undefined)?.eventId ?? rootEventId;
      const thread = snapshot.state.ui.thread;
      const next = {
        ...snapshot,
        state: {
          ...snapshot.state,
          ui: {
            ...snapshot.state.ui,
            thread:
              thread.kind === "open"
                ? {
                    ...thread,
                    composer: {
                      ...thread.composer,
                      mode: { Reply: { in_reply_to_event_id: targetId } }
                    }
                  }
                : thread
          }
        }
      };
      window.__harness.setSnapshot(next);
      return next;
    });
  }, eventId);

  await card.locator(".message-media-doc-preview").click();
  const doc = page.getByTestId("markdown-document");
  await expect(doc).toBeVisible();

  // Selecting nothing shows no Reply affordance.
  await expect(
    doc.getByRole("button", { name: t("timeline.mediaDocumentReplyBlock") })
  ).toHaveCount(0);

  // Select inside one table cell under Details.
  await page.evaluate(() => {
    const cell = document.querySelector('[data-testid="markdown-document"] td');
    const selection = window.getSelection();
    if (!cell?.firstChild || !selection) throw new Error("missing cell");
    const range = document.createRange();
    range.setStart(cell.firstChild, 0);
    range.setEnd(cell.firstChild, cell.textContent?.length ?? 0);
    selection.removeAllRanges();
    selection.addRange(range);
    document.dispatchEvent(new Event("selectionchange"));
  });

  const replyButton = doc.getByRole("button", { name: t("timeline.mediaDocumentReplyBlock") });
  await expect(replyButton).toBeVisible();
  await replyButton.click();

  await expect
    .poll(() => page.evaluate(() => window.__harness.invocationsOf("open_thread").at(-1)?.args))
    .toMatchObject({
      roomId: "!harness-room:example.invalid",
      rootEventId: eventId,
      intent: "newThreadDraft"
    });
  await expect
    .poll(() =>
      page.evaluate(
        () => window.__harness.invocationsOf("set_thread_composer_reply_target").at(-1)?.args
      )
    )
    .toMatchObject({
      roomId: "!harness-room:example.invalid",
      rootEventId: eventId,
      eventId
    });

  const panel = page.getByRole("complementary", { name: t("panel.context") });
  const threadComposer = panel.getByRole("textbox", { name: t("timeline.threadComposer") });
  await expect(threadComposer).toContainText("> plan.md — Release plan › Details");
  await expect(threadComposer).toContainText("> Build");
});

test("falls back to a plain room reply when opening a thread for a .md document fails (#2097)", async ({
  page
}) => {
  const eventId = "$md-quote-fallback:example.invalid";
  const card = await openMarkdownCard(page, eventId, QUOTABLE_MARKDOWN_DOCUMENT_DTO, {
    filename: "plan.md",
    mimetype: "text/markdown",
    size: 2048
  });

  await page.evaluate(() => {
    window.__harness.setCommandResponse("open_thread", () => {
      throw new Error("threads unsupported");
    });
  });

  await card.locator(".message-media-doc-preview").click();
  const doc = page.getByTestId("markdown-document");
  await expect(doc).toBeVisible();

  await page.evaluate(() => {
    const paragraph = document.querySelector('[data-testid="markdown-document"] p');
    const selection = window.getSelection();
    if (!paragraph?.firstChild || !selection) throw new Error("missing paragraph");
    const range = document.createRange();
    range.setStart(paragraph.firstChild, 0);
    range.setEnd(paragraph.firstChild, 5);
    selection.removeAllRanges();
    selection.addRange(range);
    document.dispatchEvent(new Event("selectionchange"));
  });

  await doc.getByRole("button", { name: t("timeline.mediaDocumentReplyBlock") }).click();

  await expect
    .poll(() =>
      page.evaluate(
        () => window.__harness.invocationsOf("set_composer_reply_target").at(-1)?.args
      )
    )
    .toMatchObject({
      roomId: "!harness-room:example.invalid",
      eventId
    });

  const roomComposer = page.getByRole("textbox", { name: t("composer.messageComposer") });
  await expect(roomComposer).toContainText("> plan.md — Release plan");
  await expect(roomComposer).toContainText("> Intro with bold and code.");
});

test("falls back once to a plain room reply when open_thread settles in the failed thread state (#2097)", async ({
  page
}) => {
  const eventId = "$md-quote-failed-state:example.invalid";
  const card = await openMarkdownCard(page, eventId, QUOTABLE_MARKDOWN_DOCUMENT_DTO, {
    filename: "plan.md",
    mimetype: "text/markdown",
    size: 2048
  });

  await page.evaluate((rootEventId) => {
    window.__harness.setCommandResponse("open_thread", () => {
      const snapshot = window.__harness.currentSnapshot();
      const next = {
        ...snapshot,
        state: {
          ...snapshot.state,
          ui: {
            ...snapshot.state.ui,
            thread: {
              kind: "failed",
              room_id: "!harness-room:example.invalid",
              root_event_id: rootEventId,
              intent: "newThreadDraft",
              error_kind: "sdk"
            }
          }
        }
      };
      window.__harness.setSnapshot(next);
      return next;
    });
  }, eventId);

  await card.locator(".message-media-doc-preview").click();
  const doc = page.getByTestId("markdown-document");
  await expect(doc).toBeVisible();

  await page.evaluate(() => {
    const paragraph = document.querySelector('[data-testid="markdown-document"] p');
    const selection = window.getSelection();
    if (!paragraph?.firstChild || !selection) throw new Error("missing paragraph");
    const range = document.createRange();
    range.setStart(paragraph.firstChild, 0);
    range.setEnd(paragraph.firstChild, 5);
    selection.removeAllRanges();
    selection.addRange(range);
    document.dispatchEvent(new Event("selectionchange"));
  });

  await doc.getByRole("button", { name: t("timeline.mediaDocumentReplyBlock") }).click();

  await expect
    .poll(() =>
      page.evaluate(
        () => window.__harness.invocationsOf("set_composer_reply_target").at(-1)?.args
      )
    )
    .toMatchObject({
      roomId: "!harness-room:example.invalid",
      eventId
    });

  const roomComposer = page.getByRole("textbox", { name: t("composer.messageComposer") });
  await expect(roomComposer).toContainText("> plan.md — Release plan");
  await expect(roomComposer).toContainText("> Intro with bold and code.");
  const composerText = await roomComposer.innerText();
  expect(composerText.match(/> plan\.md — Release plan/g)).toHaveLength(1);
});

const MARKDOWN_DOCUMENT_DIFF_DTO = {
  added_lines: 2,
  removed_lines: 1,
  hunks: [
    {
      old_start: 1,
      old_count: 3,
      new_start: 1,
      new_count: 4,
      lines: [
        { kind: "context", old_line: 1, new_line: 1, text: "# Release plan" },
        { kind: "removed", old_line: 2, new_line: null, text: "Old **status**" },
        { kind: "added", old_line: null, new_line: 2, text: "New **status**" },
        { kind: "added", old_line: null, new_line: 3, text: "<script>window.__diffXss = true</script>" },
        { kind: "context", old_line: 3, new_line: 4, text: "End" }
      ]
    }
  ]
};

test("versioned .md attachment shows version label and opens plain-text diff with ± counts (#2097)", async ({
  page
}) => {
  await gotoReadyShell(page);
  const v1EventId = "$md-diff-v1:example.invalid";
  const v2EventId = "$md-diff-v2:example.invalid";
  const v1Ref = "download/1234567890123456/1111111111111111";
  const v2Ref = "download/1234567890123456/2222222222222222";

  await page.evaluate(
    ({ docDto, diffDto }) => {
      window.__harness.setCommandResponse("read_downloaded_media_markdown", docDto);
      window.__harness.setCommandResponse("read_downloaded_media_markdown_diff", diffDto);
    },
    { docDto: MARKDOWN_DOCUMENT_DTO, diffDto: MARKDOWN_DOCUMENT_DIFF_DTO }
  );

  const v1Item = makeAttachmentItem(v1EventId, {
    filename: "plan.md",
    mimetype: "text/markdown",
    size: 512
  });
  (v1Item.media as Record<string, unknown>).document_version = {
    version: 1,
    previous_event_id: null
  };
  const v2Item = makeAttachmentItem(v2EventId, {
    filename: "plan.md",
    mimetype: "text/markdown",
    size: 640
  });
  v2Item.thread_root = v1EventId;
  (v2Item.media as Record<string, unknown>).document_version = {
    version: 2,
    previous_event_id: v1EventId
  };

  await seedTimelineItems(page, [v1Item, v2Item]);
  await pushMediaDownloadState(page, v1EventId, {
    kind: "ready",
    source_ref: v1Ref,
    width: null,
    height: null,
    mime_type: "text/markdown"
  });
  await pushMediaDownloadState(page, v2EventId, {
    kind: "ready",
    source_ref: v2Ref,
    width: null,
    height: null,
    mime_type: "text/markdown"
  });

  const v1Card = page.locator(`[data-event-id="${v1EventId}"] .message-media`);
  const v2Card = page.locator(`[data-event-id="${v2EventId}"] .message-media`);
  await expect(v1Card.locator(".message-media-version-badge")).toHaveText("v1");
  await expect(v1Card.getByRole("button", { name: /Diff with/ })).toHaveCount(0);
  await expect(v2Card.locator(".message-media-version-badge")).toHaveText("v2");

  const diffButton = v2Card.getByRole("button", { name: "Diff with v1" });
  await expect(diffButton).toBeVisible();
  await diffButton.click();

  await expect
    .poll(() =>
      page.evaluate(() =>
        window.__harness.invocationsOf("read_downloaded_media_markdown_diff").at(-1)?.args
      )
    )
    .toMatchObject({
      previousSourceRef: v1Ref,
      currentSourceRef: v2Ref
    });

  const diffPanel = page.getByTestId("markdown-document-diff");
  await expect(diffPanel).toBeVisible();
  await expect(diffPanel).toContainText("+2");
  await expect(diffPanel).toContainText("-1");
  await expect(diffPanel).toContainText("Old **status**");
  await expect(diffPanel).toContainText("New **status**");
  await expect(diffPanel).toContainText("<script>window.__diffXss = true</script>");
  // Diff lines must be plain text: no HTML injection and no Markdown re-render.
  await expect(diffPanel.locator("script")).toHaveCount(0);
  await expect(diffPanel.locator("strong")).toHaveCount(0);
  expect(
    await page.evaluate(() => (window as unknown as { __diffXss?: boolean }).__diffXss)
  ).toBeUndefined();
});

// ---------------------------------------------------------------------------
// #2357: undecodable images fall back to the placeholder card, and the startup
// AVIF probe gates image/avif inline rendering when the webview lacks a decoder.
// ---------------------------------------------------------------------------

const VALID_1X1_AVIF_DATA_URL =
  "data:image/avif;base64,AAAAIGZ0eXBhdmlmAAAAAGF2aWZtaWYxbWlhZk1BMUIAAAEcbWV0YQAAAAAAAABIaGRscgAAAAAAAAAAcGljdAAAAAAAAAAAAAAAAGNhdmlmIC0gaHR0cHM6Ly9naXRodWIuY29tL2xpbmstdS9jYXZpZgAAAAAeaWxvYwAAAAAEQAABAAEAAAAAAUQAAQAAABcAAAAqaWluZgEAAAAAAAABAAAAGmluZmUCAAAAAAEAAGF2MDFJbWFnZQAAAAAOcGl0bQAAAAAAAQAAAHJpcHJwAAAAUmlwY28AAAAQcGFzcAAAAAEAAAABAAAAFGlzcGUAAAAAAAAAAQAAAAEAAAAQcGl4aQAAAAADCAgIAAAAFmF2MUOBAAwACggYAAYICGgIIAAAABhpcG1hAAAAAAAAAAEAAQUBAoMDhAAAAB9tZGF0CggYAAYICGgIIBoFHiAAAEQiBACwDoA=";

test("undecodable image falls back to the placeholder card with Save (#2357)", async ({
  page
}) => {
  await gotoReadyShell(page);
  const eventId = "$media-broken-img:example.invalid";
  await seedTimelineItems(page, [makeImageItem(eventId)]);

  // Malformed bytes trigger a real browser <img> error event.
  await pushMediaDownloadState(page, eventId, {
    kind: "ready",
    source_ref: "data:image/jpeg;base64,AAAA",
    width: 800,
    height: 600,
    mime_type: "image/jpeg"
  });

  const article = page.locator(`[data-event-id="${eventId}"]`);
  const placeholder = article.locator(".message-media-image-placeholder");
  await expect(placeholder).toBeVisible();
  await expect(article.locator("img")).toHaveCount(0);
  await expect(placeholder).toContainText("photo.jpg");
  await expect(placeholder).toContainText("image/jpeg");
  await expect(placeholder).toContainText("100 KB");
  await expect(
    placeholder.getByRole("button", { name: t("timeline.downloadMedia", { filename: "photo.jpg" }) })
  ).toBeVisible();
});

test("startup AVIF probe renders AVIF inline when supported and falls back when AVIF decoding is unavailable (#2357)", async ({
  page,
  context,
  browserName
}) => {
  await gotoReadyShell(page);
  // Chromium always decodes AVIF; WebKit builds may or may not ship libavif, so
  // check the engine's real createImageBitmap capability before asserting inline
  // rendering on non-Chromium engines.
  const nativeAvifSupported =
    browserName === "chromium"
      ? true
      : await page.evaluate(async (dataUrl) => {
          try {
            const response = await fetch(dataUrl);
            const blob = await response.blob();
            const bitmap = await createImageBitmap(blob);
            const ok = bitmap.width > 0 && bitmap.height > 0;
            bitmap.close?.();
            return ok;
          } catch {
            return false;
          }
        }, VALID_1X1_AVIF_DATA_URL);

  const okEventId = "$media-avif-ok:example.invalid";
  const okItem = makeImageItem(okEventId);
  okItem.media = {
    ...(okItem.media as Record<string, unknown>),
    filename: "pic-labelled-avif.avif",
    mimetype: "image/avif",
    size: 12 * 1024,
    width: 320,
    height: 200
  };
  await seedTimelineItems(page, [okItem]);
  await pushMediaDownloadState(page, okEventId, {
    kind: "ready",
    source_ref: VALID_1X1_AVIF_DATA_URL,
    width: 320,
    height: 200,
    mime_type: "image/avif"
  });

  const okArticle = page.locator(`[data-event-id="${okEventId}"]`);
  if (nativeAvifSupported) {
    const okImg = okArticle.locator("img.message-media-image");
    await expect(okImg).toBeVisible();
    await expect
      .poll(() => okImg.evaluate((el) => (el as HTMLImageElement).naturalWidth))
      .toBe(1);
  } else {
    await expect(okArticle.locator(".message-media-image-placeholder")).toBeVisible();
    await expect(okArticle.locator("img")).toHaveCount(0);
  }

  // Second page with createImageBitmap rejecting AVIF (simulating WebKitGTK without libavif).
  const noAvifPage = await context.newPage();
  await noAvifPage.addInitScript(() => {
    const original = globalThis.createImageBitmap;
    globalThis.createImageBitmap = ((source: ImageBitmapSource, ...rest: unknown[]) => {
      if (source instanceof Blob && source.type === "image/avif") {
        return Promise.reject(new DOMException("AVIF unsupported", "InvalidStateError"));
      }
      return (original as (...args: unknown[]) => Promise<ImageBitmap>)(source, ...rest);
    }) as typeof createImageBitmap;
  });
  try {
    await gotoReadyShell(noAvifPage);
    const blockedEventId = "$media-avif-blocked:example.invalid";
    const blockedItem = makeImageItem(blockedEventId);
    blockedItem.media = {
      ...(blockedItem.media as Record<string, unknown>),
      filename: "pic-labelled-avif.avif",
      mimetype: "image/avif",
      size: 12 * 1024,
      width: 320,
      height: 200
    };
    await seedTimelineItems(noAvifPage, [blockedItem]);
    await pushMediaDownloadState(noAvifPage, blockedEventId, {
      kind: "ready",
      source_ref: "download/1234567890123456/6543210987654321",
      width: 320,
      height: 200,
      mime_type: "image/avif"
    });

    const blockedArticle = noAvifPage.locator(`[data-event-id="${blockedEventId}"]`);
    const placeholder = blockedArticle.locator(".message-media-image-placeholder");
    await expect(placeholder).toBeVisible();
    await expect(blockedArticle.locator("img")).toHaveCount(0);
    await expect(placeholder).toContainText("pic-labelled-avif.avif");
    await expect(placeholder).toContainText("image/avif");
    await expect(placeholder).toContainText("12 KB");
    await expect(
      placeholder.getByRole("button", {
        name: t("timeline.downloadMedia", { filename: "pic-labelled-avif.avif" })
      })
    ).toBeVisible();
  } finally {
    await noAvifPage.close();
  }
});
