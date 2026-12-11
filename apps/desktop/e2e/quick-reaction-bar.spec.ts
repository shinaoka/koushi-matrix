/**
 * Headless spec: quick-reaction bar (#2013).
 *
 * Covers all four issue requirements without network calls:
 *  1. Clicking React opens a quick-reaction bar next to the pointer with the
 *     Rust-projected reactions (defaulting to frequently-used emoji from Rust);
 *     one click sends the reaction and closes the bar.
 *  2. Settings (App Settings -> Preferences) lets users reorder, remove, add
 *     (including custom text reactions), and reset to default via typed
 *     `update_settings` commands.
 *  3. The bar ends with a "…" button that opens the full emoji picker.
 *  4. Keyboard: reachable and operable via keyboard (Enter/Space, arrows,
 *     Home/End), Escape closes the bar and returns focus to the React button,
 *     and outside press dismisses without stealing focus.
 */

import { expect, test, type Page } from "@playwright/test";
import { gotoReadyShell, seedTimelineItems } from "./support/basicOperations";

const TARGET_EVENT_ID = "$quick-react-target:example.invalid";

async function seedReactableMessage(page: Page): Promise<void> {
  await seedTimelineItems(page, [
    {
      id: { Event: { event_id: TARGET_EVENT_ID } },
      sender: "@remote-user:example.invalid",
      sender_label: "Remote User",
      body: "Synthetic quick-reaction target",
      timestamp_ms: 1_800_000_000_000,
      in_reply_to_event_id: null,
      thread_root: null,
      thread_summary: null,
      can_react: true,
      is_redacted: false,
      is_hidden: false,
      can_redact: false,
      is_edited: false,
      can_edit: false,
      reactions: []
    }
  ]);
}

test("clicking React opens quick-reaction bar next to pointer; one click reacts and closes (#2013)", async ({
  page
}) => {
  await gotoReadyShell(page);
  await page.evaluate(() => {
    const next = structuredClone(window.__harness.currentSnapshot());
    next.state.domain.settings.values.composer.recent_emojis = ["🚀", "🔥"];
    next.state.domain.quick_reactions_profile = {
      reactions: ["🚀", "🔥", "👍\uFE0F", "✅\uFE0F", "😂", "❤️"],
      is_customized: false
    };
    window.__harness.setSnapshot(next);
    window.__harness.pushStateUpdate();
  });
  await seedReactableMessage(page);
  await page.evaluate(() => window.__harness.clearInvocations());

  const row = page.locator(`[data-event-id="${TARGET_EVENT_ID}"]`);
  await row.hover();
  const trigger = row.getByRole("button", { name: "Add reaction", exact: true });
  const triggerBox = (await trigger.boundingBox())!;
  const clickX = triggerBox.x + triggerBox.width / 2;
  const clickY = triggerBox.y + triggerBox.height / 2;

  await trigger.click();

  const bar = page.getByRole("toolbar", { name: "Quick reactions", exact: true });
  await expect(bar).toBeVisible();
  // Full emoji picker must not open yet.
  await expect(page.getByRole("dialog", { name: "Emoji", exact: true })).toHaveCount(0);

  // Bar appears near the pointer and stays inside the viewport.
  const barBox = (await bar.boundingBox())!;
  expect(Math.abs(barBox.x + barBox.width / 2 - clickX)).toBeLessThan(260);
  expect(Math.abs(barBox.y + barBox.height / 2 - clickY)).toBeLessThan(120);

  // First button reflects the Rust-projected frequently-used emoji; trailing button is "…".
  const items = bar.locator("button");
  await expect(items).toHaveCount(7);
  await expect(items.first()).toContainText("🚀");
  await expect(items.last()).toHaveText("…");

  await items.first().click();

  await expect(bar).toHaveCount(0);
  await expect
    .poll(() => page.evaluate(() => window.__harness.invocationsOf("send_reaction").at(-1)?.args))
    .toEqual({
      roomId: "!harness-room:example.invalid",
      eventId: TARGET_EVENT_ID,
      reactionKey: "🚀"
    });
});

test("trailing … button opens the full emoji picker (#2013)", async ({ page }) => {
  await gotoReadyShell(page);
  await seedReactableMessage(page);

  const row = page.locator(`[data-event-id="${TARGET_EVENT_ID}"]`);
  await row.hover();
  await row.getByRole("button", { name: "Add reaction", exact: true }).click();

  const bar = page.getByRole("toolbar", { name: "Quick reactions", exact: true });
  await expect(bar).toBeVisible();
  await bar.getByRole("button", { name: "More reactions", exact: true }).click();

  await expect(bar).toHaveCount(0);
  const fullPicker = page.getByRole("dialog", { name: "Emoji", exact: true });
  await expect(fullPicker).toBeVisible();
  await expect(fullPicker.getByRole("searchbox")).toBeFocused();
});

test("keyboard navigation operates the bar and Escape closes it returning focus (#2013)", async ({
  page
}) => {
  await gotoReadyShell(page);
  await page.evaluate(() => {
    const next = structuredClone(window.__harness.currentSnapshot());
    next.state.domain.settings.values.quick_reactions = { reactions: ["LGTM", "+1"] };
    next.state.domain.quick_reactions_profile = {
      reactions: ["LGTM", "+1"],
      is_customized: true
    };
    window.__harness.setSnapshot(next);
    window.__harness.pushStateUpdate();
  });
  await seedReactableMessage(page);
  await page.evaluate(() => window.__harness.clearInvocations());

  const row = page.locator(`[data-event-id="${TARGET_EVENT_ID}"]`);
  await row.hover();
  const trigger = row.getByRole("button", { name: "Add reaction", exact: true });
  await trigger.focus();
  await page.keyboard.press("Enter");

  const bar = page.getByRole("toolbar", { name: "Quick reactions", exact: true });
  await expect(bar).toBeVisible();

  const firstReaction = bar.locator("button").nth(0);
  const secondReaction = bar.locator("button").nth(1);
  const moreButton = bar.getByRole("button", { name: "More reactions", exact: true });

  await expect(firstReaction).toBeFocused();
  await page.keyboard.press("ArrowRight");
  await expect(secondReaction).toBeFocused();
  await page.keyboard.press("End");
  await expect(moreButton).toBeFocused();
  await page.keyboard.press("Home");
  await expect(firstReaction).toBeFocused();

  // Escape closes the bar and returns focus to the trigger.
  await page.keyboard.press("Escape");
  await expect(bar).toHaveCount(0);
  await expect(trigger).toBeFocused();

  // Reopen via keyboard, move to "+1", press Enter to send custom text reaction.
  await page.keyboard.press("Enter");
  await expect(bar).toBeVisible();
  await page.keyboard.press("ArrowRight");
  await expect(secondReaction).toBeFocused();
  await page.keyboard.press("Enter");

  await expect(bar).toHaveCount(0);
  await expect
    .poll(() => page.evaluate(() => window.__harness.invocationsOf("send_reaction").at(-1)?.args))
    .toEqual({
      roomId: "!harness-room:example.invalid",
      eventId: TARGET_EVENT_ID,
      reactionKey: "+1"
    });

  // Outside press dismisses the bar without returning focus to the trigger.
  await trigger.focus();
  await page.keyboard.press("Enter");
  await expect(bar).toBeVisible();
  await page.locator(".sidebar").click();
  await expect(bar).toHaveCount(0);
  await expect(trigger).not.toBeFocused();
});

test("App Settings -> Preferences configures quick reactions: add custom text, reorder, remove, reset (#2013)", async ({
  page
}) => {
  await gotoReadyShell(page);
  await page.evaluate(() => window.__harness.clearInvocations());

  await page.getByRole("button", { name: "App Settings", exact: true }).click();
  const dialog = page.getByRole("dialog", { name: "App Settings", exact: true });
  await dialog.getByRole("tab", { name: "Preferences", exact: true }).click();

  const section = dialog.locator("#settings-quick-reactions");
  await expect(section).toBeVisible();

  const initialReactions = ["👍\uFE0F", "✅\uFE0F", "😂", "❤️", "🎉", "👀"];
  const afterAdd = [...initialReactions, "LGTM"];
  const afterMoveUp = ["👍\uFE0F", "✅\uFE0F", "😂", "❤️", "🎉", "LGTM", "👀"];
  expect(afterMoveUp).not.toEqual(afterAdd);

  // Add a custom text reaction "LGTM".
  const input = section.getByRole("textbox", { name: "Add quick reaction", exact: true });
  await input.fill("LGTM");
  await section.getByRole("button", { name: "Add", exact: true }).click();

  await expect
    .poll(() => page.evaluate(() => window.__harness.invocationsOf("update_settings").at(-1)?.args))
    .toEqual({
      patch: {
        scope: "app",
        quick_reactions: {
          reactions: afterAdd
        }
      }
    });
  await expect
    .poll(() =>
      page.evaluate(
        () => window.__harness.currentSnapshot().state.domain.quick_reactions_profile.reactions
      )
    )
    .toEqual(afterAdd);

  // Move "LGTM" up one slot.
  await section.getByRole("button", { name: "Move LGTM up", exact: true }).click();
  await expect
    .poll(() => page.evaluate(() => window.__harness.invocationsOf("update_settings").at(-1)?.args))
    .toEqual({
      patch: {
        scope: "app",
        quick_reactions: {
          reactions: afterMoveUp
        }
      }
    });
  await expect
    .poll(() =>
      page.evaluate(
        () => window.__harness.currentSnapshot().state.domain.quick_reactions_profile.reactions
      )
    )
    .toEqual(afterMoveUp);

  // Remove "LGTM".
  await section.getByRole("button", { name: "Remove LGTM", exact: true }).click();
  await expect
    .poll(() => page.evaluate(() => window.__harness.invocationsOf("update_settings").at(-1)?.args))
    .toEqual({
      patch: {
        scope: "app",
        quick_reactions: {
          reactions: initialReactions
        }
      }
    });
  await expect
    .poll(() =>
      page.evaluate(
        () => window.__harness.currentSnapshot().state.domain.quick_reactions_profile.reactions
      )
    )
    .toEqual(initialReactions);

  // Reset to default sets quick_reactions.reactions to null.
  await section.getByRole("button", { name: "Reset to default", exact: true }).click();
  await expect
    .poll(() => page.evaluate(() => window.__harness.invocationsOf("update_settings").at(-1)?.args))
    .toEqual({
      patch: {
        scope: "app",
        quick_reactions: { reactions: null }
      }
    });
});
