/**
 * Headless spec: the Pinned messages panel scrolls inside itself (#2207).
 *
 * With more pins than fit, the list used to overflow the panel's bounded row:
 * the wheel did nothing, and Tab to a hidden pin scrolled the window's
 * overflow-hidden ancestors, sliding the whole shell up. The fix reuses the
 * Threads/Files pattern (a clipped panel around an overflow-y: auto list).
 * Real layout is measured; all content is synthetic.
 */

import { expect, test } from "@playwright/test";

import { HARNESS_ROOM_ID, gotoReadyShell } from "./support/basicOperations";

const PIN_COUNT = 30;

test("many pins scroll inside the list and Tab never scrolls the window", async ({ page }) => {
  await page.setViewportSize({ width: 1400, height: 800 });
  await gotoReadyShell(page);
  await page.evaluate(
    ([roomId, count]) => {
      const snapshot = window.__harness.currentSnapshot();
      window.__harness.setSnapshot({
        ...snapshot,
        state: {
          ...snapshot.state,
          domain: {
            ...snapshot.state.domain,
            room_interactions: {
              ...snapshot.state.domain.room_interactions,
              [roomId as string]: {
                pinned_events: Array.from({ length: count as number }, (_, index) => ({
                  event_id: `$pin-${index}:example.invalid`,
                  sender: "@harness-user:example.invalid",
                  body_preview: `Synthetic pinned message ${index}\nsecond line ${index}`,
                  redacted: false
                })),
                pin_operation: { kind: "idle" }
              }
            }
          }
        }
      });
      window.__harness.pushStateUpdate();
    },
    [HARNESS_ROOM_ID, PIN_COUNT]
  );
  await page.getByRole("button", { name: `Pinned · ${PIN_COUNT}`, exact: true }).click();

  const list = page.locator(".thread-pane .pinned-events-list");
  await expect(list).toBeVisible();
  const metrics = await list.evaluate((node) => ({
    overflowY: getComputedStyle(node).overflowY,
    client: node.clientHeight,
    scroll: node.scrollHeight,
    viewport: window.innerHeight
  }));
  expect(metrics.overflowY).toBe("auto");
  expect(metrics.scroll).toBeGreaterThan(metrics.client);
  expect(metrics.client).toBeLessThan(metrics.viewport);

  await list.hover();
  await page.mouse.wheel(0, 400);
  await expect.poll(() => list.evaluate((node) => node.scrollTop)).toBeGreaterThan(0);

  const firstPin = list.locator(".pinned-event-open").first();
  await firstPin.focus();
  const paneTopBefore = await page.evaluate(
    () => document.querySelector(".thread-pane")?.getBoundingClientRect().top ?? 0
  );
  for (let index = 0; index < 40; index += 1) {
    await page.keyboard.press("Tab");
  }
  // The shell is the ancestor that used to scroll: `.desktop` is overflow:
  // hidden, which still lets focus scroll it, so before the fix the pane slid
  // up by 452px here while document.scrollingElement stayed at 0.
  const scrolled = await page.evaluate(() => ({
    docTop: document.scrollingElement?.scrollTop ?? 0,
    shellTop: (document.querySelector(".desktop") as HTMLElement | null)?.scrollTop ?? -1,
    paneTop: document.querySelector(".thread-pane")?.getBoundingClientRect().top ?? 0
  }));
  expect(scrolled.docTop).toBe(0);
  expect(scrolled.shellTop).toBe(0);
  expect(scrolled.paneTop).toBe(paneTopBefore);
  expect(scrolled.paneTop).toBeGreaterThanOrEqual(0);
});
