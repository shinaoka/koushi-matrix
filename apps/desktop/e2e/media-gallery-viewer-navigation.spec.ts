/**
 * Headless spec: image viewer navigation opened from an Images-panel click
 * (#2317, #2321).
 *
 * #2321 routed Images-panel clicks through TimelineView's shared MediaViewer
 * mount instead of a separate panel-owned viewer. This spec drives the real
 * app harness from the Room media gallery panel and pins:
 *  - opening in the live image sequence in gallery order (skipping non-images),
 *  - stepping with the Previous/Next arrow buttons and ArrowLeft/ArrowRight
 *    keys without wrapping past either end,
 *  - single-item fallback when the viewed image is removed from the panel or
 *    absent from the panel at open time (hiding navigation and suppressing
 *    near-oldest paging),
 *  - near-oldest paging (`paginate_media_gallery`) when navigating to
 *    `items.length - 2` with idle pagination, live sequence growth when older
 *    images arrive, and no auto-retry once pagination is failed or reachedStart.
 *
 * Every image is a synthetic canvas PNG data URL; nothing external is contacted.
 */

import { expect, test, type Page } from "@playwright/test";

import type { MediaGalleryPagination } from "../src/domain/types";
import { t } from "../src/i18n/messages";
import {
  HARNESS_ROOM_ID,
  gotoReadyShell,
  invocationCount,
  seedTimelineItems
} from "./support/basicOperations";

interface GalleryImageSpec {
  id: string;
  filename: string;
  width: number;
  height: number;
  timestampMs: number;
}

type GalleryEntrySpec =
  | { kind: "Image"; image: GalleryImageSpec }
  | { kind: "File"; id: string; filename: string; mimetype: string; timestampMs: number };

/** Distinct intrinsic widths identify which image the viewer stage shows. */
const IMAGES: GalleryImageSpec[] = [
  {
    id: "$panel-nav-0:example.invalid",
    filename: "panel-1.png",
    width: 320,
    height: 200,
    timestampMs: 1_900_000_005_000
  },
  {
    id: "$panel-nav-1:example.invalid",
    filename: "panel-2.png",
    width: 420,
    height: 200,
    timestampMs: 1_900_000_004_000
  },
  {
    id: "$panel-nav-2:example.invalid",
    filename: "panel-3.png",
    width: 520,
    height: 200,
    timestampMs: 1_900_000_003_000
  },
  {
    id: "$panel-nav-3:example.invalid",
    filename: "panel-4.png",
    width: 620,
    height: 200,
    timestampMs: 1_900_000_002_000
  },
  {
    id: "$panel-nav-4:example.invalid",
    filename: "panel-5.png",
    width: 720,
    height: 200,
    timestampMs: 1_900_000_001_000
  }
];

const PDF_ENTRY: GalleryEntrySpec = {
  kind: "File",
  id: "$panel-nav-doc:example.invalid",
  filename: "notes.pdf",
  mimetype: "application/pdf",
  timestampMs: 1_900_000_004_500
};

function imageEntry(image: GalleryImageSpec): GalleryEntrySpec {
  return { kind: "Image", image };
}

function timelineImageItem(image: GalleryImageSpec): Record<string, unknown> {
  return {
    id: { Event: { event_id: image.id } },
    sender: "@harness-user:example.invalid",
    sender_label: "Harness User",
    body: null,
    timestamp_ms: image.timestampMs,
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
      filename: image.filename,
      source: {
        mxc_uri: `mxc://example.invalid/${image.filename}`,
        encrypted: false,
        encryption_version: null
      },
      mimetype: "image/png",
      size: 4096,
      width: image.width,
      height: image.height,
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

/**
 * Seeds `ui.timeline.media_gallery`, `media_gallery_pagination`, and ready
 * synthetic PNG data URLs for the specified downloads. Returns the pushed
 * snapshot generation so callers can verify the store applied it.
 */
async function pushGallerySnapshot(
  page: Page,
  entries: GalleryEntrySpec[],
  options: {
    pagination?: MediaGalleryPagination;
    extraDownloads?: GalleryImageSpec[];
  } = {}
): Promise<number> {
  const { pagination = "reachedStart", extraDownloads = [] } = options;
  const generation = await page.evaluate(
    ({ roomId, galleryEntries, nextPagination, extraImages }) => {
      const makePngUrl = (width: number, height: number): string => {
        const canvas = document.createElement("canvas");
        canvas.width = width;
        canvas.height = height;
        const context = canvas.getContext("2d")!;
        context.fillStyle = "#000";
        context.fillRect(0, 0, width, height);
        context.fillStyle = "#1e6fd9";
        context.fillRect(0, 0, width / 2, height);
        return canvas.toDataURL("image/png");
      };

      const mediaGallery = galleryEntries.map((entry) =>
        entry.kind === "Image"
          ? {
              event_id: entry.image.id,
              room_id: roomId,
              sender: "@harness-user:example.invalid",
              sender_label: "Harness User",
              timestamp_ms: entry.image.timestampMs,
              media: {
                kind: "Image",
                filename: entry.image.filename,
                source: {
                  mxc_uri: `mxc://example.invalid/${entry.image.filename}`,
                  encrypted: false,
                  encryption_version: null
                },
                mimetype: "image/png",
                size: 4096,
                width: entry.image.width,
                height: entry.image.height,
                thumbnail: null
              }
            }
          : {
              event_id: entry.id,
              room_id: roomId,
              sender: "@harness-user:example.invalid",
              sender_label: "Harness User",
              timestamp_ms: entry.timestampMs,
              media: {
                kind: "File",
                filename: entry.filename,
                source: {
                  mxc_uri: `mxc://example.invalid/${entry.filename}`,
                  encrypted: false,
                  encryption_version: null
                },
                mimetype: entry.mimetype,
                size: 8192,
                width: null,
                height: null,
                thumbnail: null
              }
            }
      );

      const downloadableImages = [
        ...galleryEntries
          .filter((entry): entry is { kind: "Image"; image: GalleryImageSpec } => entry.kind === "Image")
          .map((entry) => entry.image),
        ...extraImages
      ];
      const snapshot = window.__harness.currentSnapshot();
      const mediaDownloads = {
        ...snapshot.state.ui.timeline.media_downloads,
        ...Object.fromEntries(
          downloadableImages.map((image) => [
            image.id,
            {
              kind: "ready",
              source_ref: makePngUrl(image.width, image.height),
              width: image.width,
              height: image.height,
              mime_type: "image/png"
            }
          ])
        )
      };

      window.__harness.setSnapshot({
        ...snapshot,
        state: {
          ...snapshot.state,
          ui: {
            ...snapshot.state.ui,
            timeline: {
              ...snapshot.state.ui.timeline,
              media_gallery: mediaGallery,
              media_gallery_pagination: nextPagination,
              display_media: Object.fromEntries(
                Object.entries(mediaDownloads).map(([id, state]) => [`${id}:0`, state])
              ),
              // eslint-disable-next-line @typescript-eslint/no-explicit-any
              media_downloads: mediaDownloads as any
            }
          }
        }
      });
      window.__harness.pushStateUpdate();
      return window.__harness.currentSnapshot().state_generation ?? 0;
    },
    {
      roomId: HARNESS_ROOM_ID,
      galleryEntries: entries,
      nextPagination: pagination,
      extraImages: extraDownloads
    }
  );
  await expect
    .poll(() => page.evaluate(() => window.__harness.appStoreGeneration() ?? 0))
    .toBeGreaterThanOrEqual(generation);
  return generation;
}

const viewer = (page: Page) => page.getByRole("dialog", { name: t("mediaGallery.viewerTitle") });
const gallery = (page: Page) => page.getByRole("region", { name: t("mediaGallery.region") });
const counter = (page: Page) => page.locator(".media-viewer-counter");
const stage = (page: Page) => page.locator(".media-viewer-stage");
const previousButton = (page: Page) => viewer(page).getByRole("button", { name: t("mediaGallery.previous") });
const nextButton = (page: Page) => viewer(page).getByRole("button", { name: t("mediaGallery.next") });

async function shownImageWidth(page: Page): Promise<number> {
  return page.evaluate(
    () => document.querySelector<HTMLImageElement>(".media-viewer-image")?.naturalWidth ?? 0
  );
}

async function openImagesPanel(page: Page): Promise<void> {
  await page.getByRole("button", { name: t("mediaGallery.open") }).click();
  await expect(gallery(page)).toBeVisible();
}

async function openPanelImage(page: Page, image: GalleryImageSpec): Promise<void> {
  await gallery(page)
    .getByRole("button", { name: t("mediaGallery.openItem", { filename: image.filename }) })
    .click();
  await expect(viewer(page)).toBeVisible();
  await expect(viewer(page).getByRole("heading", { name: image.filename })).toBeVisible();
  await expect.poll(() => shownImageWidth(page)).toBe(image.width);
}

async function settleFrame(page: Page): Promise<void> {
  await page.evaluate(
    () => new Promise<void>((resolve) => requestAnimationFrame(() => resolve()))
  );
}

test("clicking an image in the Images panel opens at its position in the image-only sequence (#2317)", async ({
  page
}) => {
  await gotoReadyShell(page);
  await pushGallerySnapshot(page, [
    imageEntry(IMAGES[0]),
    PDF_ENTRY,
    imageEntry(IMAGES[1]),
    imageEntry(IMAGES[2])
  ]);

  await openImagesPanel(page);
  await expect(
    gallery(page).getByRole("button", { name: t("mediaGallery.openItem", { filename: PDF_ENTRY.filename }) })
  ).toBeVisible();

  // `panel-2.png` is at index 2 in the mixed gallery (after `notes.pdf`), but
  // index 1 (2/3) in the viewer's image-only sequence.
  await openPanelImage(page, IMAGES[1]);
  await expect(counter(page)).toHaveText("2/3");
  await expect(previousButton(page)).toBeEnabled();
  await expect(nextButton(page)).toBeEnabled();
});

test("arrow buttons and keyboard arrows walk the panel sequence and stop at both ends (#2317)", async ({
  page
}) => {
  await gotoReadyShell(page);
  await pushGallerySnapshot(page, [
    imageEntry(IMAGES[0]),
    PDF_ENTRY,
    imageEntry(IMAGES[1]),
    imageEntry(IMAGES[2])
  ]);

  await openImagesPanel(page);
  await openPanelImage(page, IMAGES[0]);

  await expect(counter(page)).toHaveText("1/3");
  await expect(previousButton(page)).toBeDisabled();
  await expect(nextButton(page)).toBeEnabled();

  // Previous/Next buttons skip the interleaved PDF and stop at both ends.
  await nextButton(page).click();
  await expect.poll(() => shownImageWidth(page)).toBe(IMAGES[1].width);
  await expect(viewer(page).getByRole("heading", { name: IMAGES[1].filename })).toBeVisible();
  await expect(counter(page)).toHaveText("2/3");
  await expect(previousButton(page)).toBeEnabled();
  await expect(nextButton(page)).toBeEnabled();

  await nextButton(page).click();
  await expect.poll(() => shownImageWidth(page)).toBe(IMAGES[2].width);
  await expect(viewer(page).getByRole("heading", { name: IMAGES[2].filename })).toBeVisible();
  await expect(counter(page)).toHaveText("3/3");
  await expect(previousButton(page)).toBeEnabled();
  await expect(nextButton(page)).toBeDisabled();

  await nextButton(page).click({ force: true });
  await expect(counter(page)).toHaveText("3/3");
  await expect.poll(() => shownImageWidth(page)).toBe(IMAGES[2].width);

  await previousButton(page).click();
  await expect.poll(() => shownImageWidth(page)).toBe(IMAGES[1].width);
  await expect(counter(page)).toHaveText("2/3");

  await previousButton(page).click();
  await expect.poll(() => shownImageWidth(page)).toBe(IMAGES[0].width);
  await expect(counter(page)).toHaveText("1/3");
  await expect(previousButton(page)).toBeDisabled();

  await previousButton(page).click({ force: true });
  await expect(counter(page)).toHaveText("1/3");
  await expect.poll(() => shownImageWidth(page)).toBe(IMAGES[0].width);

  // ArrowRight / ArrowLeft keys walk the same sequence without wrapping.
  await stage(page).click();
  await page.keyboard.press("ArrowRight");
  await expect.poll(() => shownImageWidth(page)).toBe(IMAGES[1].width);
  await expect(counter(page)).toHaveText("2/3");

  await page.keyboard.press("ArrowRight");
  await expect.poll(() => shownImageWidth(page)).toBe(IMAGES[2].width);
  await expect(counter(page)).toHaveText("3/3");

  await page.keyboard.press("ArrowRight");
  await expect.poll(() => shownImageWidth(page)).toBe(IMAGES[2].width);
  await expect(counter(page)).toHaveText("3/3");

  await page.keyboard.press("ArrowLeft");
  await expect.poll(() => shownImageWidth(page)).toBe(IMAGES[1].width);
  await expect(counter(page)).toHaveText("2/3");

  await page.keyboard.press("ArrowLeft");
  await expect.poll(() => shownImageWidth(page)).toBe(IMAGES[0].width);
  await expect(counter(page)).toHaveText("1/3");

  await page.keyboard.press("ArrowLeft");
  await expect.poll(() => shownImageWidth(page)).toBe(IMAGES[0].width);
  await expect(counter(page)).toHaveText("1/3");
});

test("dropping the viewed image from the panel falls back to a single item without paging (#2317)", async ({
  page
}) => {
  await gotoReadyShell(page);
  await pushGallerySnapshot(
    page,
    [imageEntry(IMAGES[0]), imageEntry(IMAGES[1]), imageEntry(IMAGES[2]), imageEntry(IMAGES[3])],
    { pagination: "idle" }
  );

  await openImagesPanel(page);
  // Wait for the gallery's own end-of-list IntersectionObserver trigger so we
  // isolate viewer-initiated paging after clearing invocations.
  await expect
    .poll(() => invocationCount(page, "paginate_media_gallery"))
    .toBeGreaterThanOrEqual(1);
  await page.evaluate(() => window.__harness.clearInvocations());

  // Open `panel-2.png` (index 1 of 4: not near the oldest end).
  await openPanelImage(page, IMAGES[1]);
  await expect(counter(page)).toHaveText("2/4");
  await expect(previousButton(page)).toBeEnabled();
  await expect(nextButton(page)).toBeEnabled();
  await settleFrame(page);
  expect(await invocationCount(page, "paginate_media_gallery")).toBe(0);

  // Remove the viewed image from `media_gallery` while keeping pagination idle.
  await pushGallerySnapshot(
    page,
    [imageEntry(IMAGES[0]), imageEntry(IMAGES[2]), imageEntry(IMAGES[3])],
    { pagination: "idle", extraDownloads: [IMAGES[1]] }
  );

  // Viewer stays open on the fallback single entry, hides navigation, and does
  // not pass `onNearOldest` to trigger pagination.
  await expect(viewer(page)).toBeVisible();
  await expect(viewer(page).getByRole("heading", { name: IMAGES[1].filename })).toBeVisible();
  await expect.poll(() => shownImageWidth(page)).toBe(IMAGES[1].width);
  await expect(counter(page)).toHaveCount(0);
  await expect(previousButton(page)).toHaveCount(0);
  await expect(nextButton(page)).toHaveCount(0);

  await stage(page).click();
  await page.keyboard.press("ArrowRight");
  await page.keyboard.press("ArrowLeft");
  await expect.poll(() => shownImageWidth(page)).toBe(IMAGES[1].width);

  await settleFrame(page);
  expect(await invocationCount(page, "paginate_media_gallery")).toBe(0);
});

test("opening an image absent from the panel falls back to a single item without paging (#2317)", async ({
  page
}) => {
  await gotoReadyShell(page);
  await seedTimelineItems(page, [timelineImageItem(IMAGES[1])]);
  // The panel holds other images, not `IMAGES[1]`.
  await pushGallerySnapshot(page, [imageEntry(IMAGES[0]), imageEntry(IMAGES[2])], {
    pagination: "idle",
    extraDownloads: [IMAGES[1]]
  });
  await page.evaluate(() => window.__harness.clearInvocations());

  const row = page.locator(`[data-event-id="${IMAGES[1].id}"]`);
  await row.getByRole("button", { name: t("timeline.mediaOpenFile") }).click();

  await expect(viewer(page)).toBeVisible();
  await expect(viewer(page).getByRole("heading", { name: IMAGES[1].filename })).toBeVisible();
  await expect.poll(() => shownImageWidth(page)).toBe(IMAGES[1].width);
  await expect(counter(page)).toHaveCount(0);
  await expect(previousButton(page)).toHaveCount(0);
  await expect(nextButton(page)).toHaveCount(0);

  await stage(page).click();
  await page.keyboard.press("ArrowRight");
  await page.keyboard.press("ArrowLeft");
  await expect.poll(() => shownImageWidth(page)).toBe(IMAGES[1].width);

  await settleFrame(page);
  expect(await invocationCount(page, "paginate_media_gallery")).toBe(0);
});

test("stepping near the oldest image from a panel click pages older media into the live sequence (#2317, #1969)", async ({
  page
}) => {
  await gotoReadyShell(page);
  await pushGallerySnapshot(
    page,
    [imageEntry(IMAGES[0]), imageEntry(IMAGES[1]), imageEntry(IMAGES[2]), imageEntry(IMAGES[3])],
    { pagination: "idle" }
  );

  await openImagesPanel(page);
  await expect
    .poll(() => invocationCount(page, "paginate_media_gallery"))
    .toBeGreaterThanOrEqual(1);
  await page.evaluate(() => window.__harness.clearInvocations());

  // 1/4 (index 0) and 2/4 (index 1) are not within 2 of the oldest end (length 4).
  await openPanelImage(page, IMAGES[0]);
  await expect(counter(page)).toHaveText("1/4");
  await settleFrame(page);
  expect(await invocationCount(page, "paginate_media_gallery")).toBe(0);

  await nextButton(page).click();
  await expect.poll(() => shownImageWidth(page)).toBe(IMAGES[1].width);
  await expect(counter(page)).toHaveText("2/4");
  await settleFrame(page);
  expect(await invocationCount(page, "paginate_media_gallery")).toBe(0);

  // 3/4 (index 2 === length - 2) is near the oldest end and triggers paging.
  await nextButton(page).click();
  await expect.poll(() => shownImageWidth(page)).toBe(IMAGES[2].width);
  await expect(counter(page)).toHaveText("3/4");
  await expect.poll(() => invocationCount(page, "paginate_media_gallery")).toBe(1);

  const paginateArgs = await page.evaluate(
    () => window.__harness.invocationsOf("paginate_media_gallery")[0]?.args ?? null
  );
  expect(paginateArgs).toEqual({ roomId: HARNESS_ROOM_ID });

  // Older page arrives and marks the start of room history reached: the viewer
  // stays on `panel-3.png` (now 3/5) and can walk into the newly loaded image.
  await page.evaluate(() => window.__harness.clearInvocations());
  await pushGallerySnapshot(
    page,
    [
      imageEntry(IMAGES[0]),
      imageEntry(IMAGES[1]),
      imageEntry(IMAGES[2]),
      imageEntry(IMAGES[3]),
      imageEntry(IMAGES[4])
    ],
    { pagination: "reachedStart" }
  );

  await expect(counter(page)).toHaveText("3/5");
  await expect.poll(() => shownImageWidth(page)).toBe(IMAGES[2].width);

  await nextButton(page).click();
  await expect.poll(() => shownImageWidth(page)).toBe(IMAGES[3].width);
  await expect(counter(page)).toHaveText("4/5");

  await nextButton(page).click();
  await expect.poll(() => shownImageWidth(page)).toBe(IMAGES[4].width);
  await expect(viewer(page).getByRole("heading", { name: IMAGES[4].filename })).toBeVisible();
  await expect(counter(page)).toHaveText("5/5");
  await expect(nextButton(page)).toBeDisabled();

  await settleFrame(page);
  expect(await invocationCount(page, "paginate_media_gallery")).toBe(0);
});

test("failed pagination does not auto-retry when opening the oldest image from the panel (#1971)", async ({
  page
}) => {
  await gotoReadyShell(page);
  await pushGallerySnapshot(
    page,
    [imageEntry(IMAGES[0]), imageEntry(IMAGES[1]), imageEntry(IMAGES[2]), imageEntry(IMAGES[3])],
    { pagination: "failed" }
  );

  await openImagesPanel(page);
  await page.evaluate(() => window.__harness.clearInvocations());

  await openPanelImage(page, IMAGES[3]);
  await expect(counter(page)).toHaveText("4/4");
  await expect(nextButton(page)).toBeDisabled();

  await settleFrame(page);
  expect(await invocationCount(page, "paginate_media_gallery")).toBe(0);
});
