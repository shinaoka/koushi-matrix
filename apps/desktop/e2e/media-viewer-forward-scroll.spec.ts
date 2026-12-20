/**
 * Headless spec: the image viewer's Forward list scrolls inside itself (#2209).
 *
 * The list used to be part of `.media-viewer`'s scrollable content, so with many
 * rooms the wheel scrolled the whole viewer: the picture, the toolbar and the
 * menu slid out of the window and a blank viewer was left. It is now the same
 * anchored list as the message row's Forward list (#2078): a viewport-placed
 * panel in the floating layer that bounds its own height and scrolls its rows.
 * Real layout is measured; all content is synthetic.
 */

import { expect, test, type Page } from "@playwright/test";

import { gotoReadyShell, seedTimelineItems } from "./support/basicOperations";

const ROOM_COUNT = 48;
const EVENT_ID = "$viewer-forward-scroll:example.invalid";
const PIXEL = "data:image/gif;base64,R0lGODlhAQABAAAAACH5BAEKAAEALAAAAAABAAEAAAICTAEAOw==";

async function seedRooms(page: Page): Promise<void> {
  await page.evaluate((count) => {
    const snapshot = window.__harness.currentSnapshot();
    const base = snapshot.state.domain.rooms[0];
    const rooms = Array.from({ length: count }, (_, index) => ({
      ...base,
      room_id: `!viewer-forward-${index}:example.invalid`,
      display_label: `Viewer destination ${String(index + 1).padStart(2, "0")}`,
      is_dm: false,
      parent_space_ids: []
    }));
    window.__harness.setSnapshot({
      ...snapshot,
      state: {
        ...snapshot.state,
        domain: { ...snapshot.state.domain, rooms: [...snapshot.state.domain.rooms, ...rooms] }
      }
    });
    window.__harness.pushStateUpdate();
  }, ROOM_COUNT);
}

function captionedImage(): Record<string, unknown> {
  return {
    id: { Event: { event_id: EVENT_ID } },
    sender: "@harness-user:example.invalid",
    sender_label: "Harness User",
    body: "Synthetic caption",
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
      source: { mxc_uri: "mxc://example.invalid/forward", encrypted: false, encryption_version: null },
      mimetype: "image/jpeg",
      size: 102400,
      width: 800,
      height: 600,
      thumbnail: null
    },
    actions: {
      can_copy: true,
      can_reply: true,
      can_permalink: false,
      permalink: null,
      can_view_source: false,
      can_forward: true
    }
  };
}

test("the viewer's Forward list scrolls by itself and the viewer stays put", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 });
  await gotoReadyShell(page);
  await seedRooms(page);
  await seedTimelineItems(page, [captionedImage()]);
  await page.evaluate(
    ([eventId, url]) => {
      const snap = window.__harness.currentSnapshot();
      window.__harness.setSnapshot({
        ...snap,
        state: {
          ...snap.state,
          ui: {
            ...(snap.state as any).ui,
            timeline: {
              ...(snap.state as any).ui.timeline,
              display_media: {
                [`${eventId}:0`]: {
                  kind: "ready",
                  source_ref: url,
                  width: 800,
                  height: 600,
                  mime_type: "image/jpeg"
                }
              },
              media_downloads: {
                ...(snap.state as any).ui.timeline.media_downloads,
                [eventId as string]: {
                  kind: "ready",
                  source_ref: url,
                  width: 800,
                  height: 600,
                  mime_type: "image/jpeg"
                }
              }
            }
          }
        }
      });
      window.__harness.pushStateUpdate();
    },
    [EVENT_ID, PIXEL]
  );

  await page
    .locator(`[data-event-id="${EVENT_ID}"]`)
    .getByRole("button", { name: "Open file" })
    .click({ force: true });
  const viewer = page.getByRole("dialog", { name: "Media viewer" });
  await expect(viewer).toBeVisible();
  await viewer.getByRole("button", { name: "Message actions" }).click();
  await page.getByRole("menuitem", { name: "Forward", exact: true }).click();

  const list = page.locator(".media-viewer-forward-menu");
  await expect(list).toBeVisible();
  const metrics = await list.evaluate((node) => ({
    overflowY: getComputedStyle(node).overflowY,
    client: node.clientHeight,
    scroll: node.scrollHeight,
    viewport: window.innerHeight,
    rect: node.getBoundingClientRect().toJSON()
  }));
  expect(metrics.overflowY).toBe("auto");
  expect(metrics.scroll).toBeGreaterThan(metrics.client);
  expect(metrics.rect.top).toBeGreaterThanOrEqual(0);
  expect(metrics.rect.bottom).toBeLessThanOrEqual(metrics.viewport);

  const viewerBox = viewer.locator(".media-viewer");
  const viewerTopBefore = await viewerBox.evaluate((node) => node.scrollTop);
  await list.hover();
  await page.mouse.wheel(0, 400);
  await expect.poll(() => list.evaluate((node) => node.scrollTop)).toBeGreaterThan(0);
  expect(await viewerBox.evaluate((node) => node.scrollTop)).toBe(viewerTopBefore);
  await expect(viewer.locator(".media-viewer-header")).toBeInViewport();
  console.log(`#2209 list client=${metrics.client} scroll=${metrics.scroll} viewerScrollTop=${viewerTopBefore}`);
});
