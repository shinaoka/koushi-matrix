/**
 * Headless spec: row popups choose their side from the room each side leaves
 * and are drawn above every later row (#2212).
 *
 * The row's "…" menu and the who-reacted list were positioned from inside the
 * row. A row is `contain: layout`, so each is its own stacking context: a popup
 * that opened downwards was painted under the next rows, which also took the
 * pointer. Both now render in the body-level floating layer through
 * `useFloatingPlacement`, which opens upwards when it fits there, downwards when
 * it fits there, and otherwise on the roomier side at a reduced height with its
 * own scroll. Real layout is measured; all content is synthetic.
 */

import { expect, test, type Page } from "@playwright/test";

import { gotoReadyShell, seedTimelineItems } from "./support/basicOperations";

const ROWS = 14;

function row(index: number): Record<string, unknown> {
  return {
    id: { Event: { event_id: `$edge-${index}:example.invalid` } },
    sender: "@harness-user:example.invalid",
    sender_label: "Harness User",
    body: `Synthetic row ${index}\nsecond line ${index}`,
    timestamp_ms: 1_800_000_100_000 + index * 1000,
    in_reply_to_event_id: null,
    thread_root: null,
    thread_summary: null,
    reactions:
      index === 0
        ? [
            {
              key: "🎉",
              count: 80,
              reacted_by_me: false,
              my_reaction_event_id: null,
              sender_preview: Array.from({ length: 80 }, (_, person) => ({
                user_id: `@reactor-${person}:example.invalid`,
                display_label: `Reactor ${person}`
              }))
            }
          ]
        : [],
    can_react: true,
    is_redacted: false,
    is_hidden: false,
    can_redact: true,
    is_edited: false,
    can_edit: true,
    actions: {
      can_copy: true,
      can_forward: true,
      can_reply: true,
      can_permalink: true,
      permalink: "https://matrix.to/#/!harness-room:example.invalid/$x",
      can_view_source: true
    }
  };
}

async function seedRows(page: Page): Promise<void> {
  await gotoReadyShell(page);
  await seedTimelineItems(page, Array.from({ length: ROWS }, (_, index) => row(index)));
}

async function scrollTimeline(page: Page, to: "top" | "bottom"): Promise<void> {
  const timeline = page.getByTestId("timeline-view");
  await timeline.hover();
  // The list is virtualised: real wheel travel renders the rows it reaches.
  for (let step = 0; step < 12; step += 1) {
    await page.mouse.wheel(0, to === "top" ? -600 : 600);
    await page.waitForTimeout(40);
  }
}

async function menuGeometry(page: Page, rowId: string) {
  const article = page.locator(`[data-event-id="${rowId}"]`);
  await article.hover();
  await article.getByRole("button", { name: "Message actions" }).click();
  const menu = page.getByRole("menu", { name: "Message actions" });
  await expect(menu).toBeVisible();
  return {
    article,
    menu,
    ...(await page.evaluate(
      ([id]) => {
        const rowRect = document.querySelector(`[data-event-id="${id}"]`)!.getBoundingClientRect();
        const menuNode = document.querySelector<HTMLElement>('[role="menu"][aria-label="Message actions"]')!;
        const rect = menuNode.getBoundingClientRect();
        return {
          rowTop: rowRect.top,
          rowBottom: rowRect.bottom,
          menuTop: rect.top,
          menuBottom: rect.bottom,
          client: menuNode.clientHeight,
          scroll: menuNode.scrollHeight,
          viewport: window.innerHeight,
          docTop: document.scrollingElement?.scrollTop ?? 0,
          topmost:
            document.elementFromPoint(rect.left + rect.width / 2, rect.top + 12)?.closest('[role="menu"]') !==
            null
        };
      },
      [rowId]
    ))
  };
}

test("a row near the bottom edge opens its menu upwards and the page does not scroll", async ({
  page
}) => {
  await page.setViewportSize({ width: 1280, height: 800 });
  await seedRows(page);
  await scrollTimeline(page, "bottom");
  const geometry = await menuGeometry(page, `$edge-${ROWS - 1}:example.invalid`);
  expect(geometry.menuBottom).toBeLessThanOrEqual(geometry.rowTop + 1);
  expect(geometry.docTop).toBe(0);
  console.log(`#2212 bottom row: menu ${geometry.menuTop}..${geometry.menuBottom} row top ${geometry.rowTop}`);
});

test("a row near the top edge opens its menu downwards, drawn over the rows after it", async ({
  page
}) => {
  await page.setViewportSize({ width: 1280, height: 800 });
  await seedRows(page);
  await scrollTimeline(page, "top");
  const geometry = await menuGeometry(page, "$edge-0:example.invalid");
  expect(geometry.menuTop).toBeGreaterThanOrEqual(geometry.rowTop);
  expect(geometry.topmost).toBe(true);
  // An item that lies over a later row is still the topmost thing there, so a
  // click reaches the action and not the row underneath.
  await geometry.menu.getByRole("menuitem", { name: "View source" }).click();
  await expect(page.getByRole("menu", { name: "Message actions" })).toHaveCount(0);
  expect(geometry.docTop).toBe(0);
  console.log(`#2212 top row: menu ${geometry.menuTop}..${geometry.menuBottom} row bottom ${geometry.rowBottom}`);
});

test("a menu taller than either side scrolls itself inside the window", async ({ page }) => {
  await page.setViewportSize({ width: 1000, height: 280 });
  await seedRows(page);
  await scrollTimeline(page, "top");
  const geometry = await menuGeometry(page, "$edge-0:example.invalid");
  expect(geometry.menuTop).toBeGreaterThanOrEqual(0);
  expect(geometry.menuBottom).toBeLessThanOrEqual(geometry.viewport);
  expect(geometry.scroll).toBeGreaterThan(geometry.client);
  expect(geometry.docTop).toBe(0);
  const scrolled = await geometry.menu.evaluate((node) => {
    node.scrollTop = 40;
    return node.scrollTop;
  });
  expect(scrolled).toBeGreaterThan(0);
  console.log(`#2212 short window: menu client=${geometry.client} scroll=${geometry.scroll}`);
});

test("the who-reacted list below a top chip is drawn over later rows and can be entered", async ({
  page
}) => {
  await page.setViewportSize({ width: 1280, height: 800 });
  await seedRows(page);
  await scrollTimeline(page, "top");
  const chip = page.locator("[data-testid=timeline-view] .reaction-pill").first();
  await chip.hover();
  const tooltip = page.locator("body .reaction-tooltip");
  await expect(tooltip).toBeVisible();
  const geometry = await tooltip.evaluate((node) => {
    const rect = node.getBoundingClientRect();
    const chipRect = document.querySelector(".reaction-pill")!.getBoundingClientRect();
    return {
      top: rect.top,
      chipBottom: chipRect.bottom,
      client: node.clientHeight,
      scroll: node.scrollHeight,
      topmost: document.elementFromPoint(rect.left + rect.width / 2, rect.top + 10) === node ||
        node.contains(document.elementFromPoint(rect.left + rect.width / 2, rect.top + 10))
    };
  });
  expect(geometry.top).toBeGreaterThanOrEqual(geometry.chipBottom);
  expect(geometry.topmost).toBe(true);
  expect(geometry.scroll).toBeGreaterThan(geometry.client);
  // Moving the pointer down into the list keeps it open and the wheel scrolls it.
  const box = (await tooltip.boundingBox())!;
  await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2, { steps: 8 });
  await page.mouse.wheel(0, 120);
  await expect(tooltip).toBeVisible();
  await expect.poll(() => tooltip.evaluate((node) => node.scrollTop)).toBeGreaterThan(0);
  console.log(`#2212 tooltip: top ${geometry.top} chip bottom ${geometry.chipBottom} client=${geometry.client} scroll=${geometry.scroll}`);
});
