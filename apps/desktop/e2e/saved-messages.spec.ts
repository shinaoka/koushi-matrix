/**
 * Headless DOM-tier spec: personal saved messages / bookmarks (#60 Phase B).
 *
 * Drives the mounted desktop App through the typed Tauri transport mock:
 *  - Save from the message actions menu dispatches `save_message` and never
 *    mutates saved state locally before Rust publishes the updated slice,
 *  - Saved view lists saved messages in Rust's newest-first order with room
 *    label, saved timestamp, and jump-to-source navigation,
 *  - Unsave from the Saved view or message actions menu dispatches
 *    `unsave_message` and removes the item once Rust publishes the update,
 *  - Reloading the page retains the saved item hydrated from Rust state while
 *    keeping the unsaved item removed.
 */

import { expect, test, type Page } from "@playwright/test";
import {
  gotoReadyShell,
  HARNESS_ROOM_ID,
  seedTimelineItems
} from "./support/basicOperations";

const OLDER_EVENT_ID = "$saved-older:example.invalid";
const NEWER_EVENT_ID = "$saved-newer:example.invalid";
const OLDER_TS = 1_760_000_000_000;
const NEWER_TS = 1_760_000_120_000;

function makeMessageItem(eventId: string, body: string, timestampMs: number) {
  return {
    id: { Event: { event_id: eventId } },
    sender: "@alice:example.invalid",
    sender_label: "Alice",
    body,
    timestamp_ms: timestampMs,
    edited: false,
    reactions: [],
    can_edit: false,
    can_redact: false,
    can_react: true,
    actions: {
      can_copy: true,
      can_forward: false,
      can_reply: true,
      can_pin: false,
      can_permalink: true,
      permalink: `https://matrix.to/#/${HARNESS_ROOM_ID}/${eventId}`,
      can_view_source: true
    }
  };
}

async function seedTwoMessages(page: Page): Promise<void> {
  await seedTimelineItems(page, [
    makeMessageItem(OLDER_EVENT_ID, "Older bookmarkable message", OLDER_TS),
    makeMessageItem(NEWER_EVENT_ID, "Newer bookmarkable message", NEWER_TS)
  ]);
}

async function openMessageActionsFor(page: Page, eventId: string): Promise<void> {
  const row = page.locator(`[data-item-id="${eventId}"]`);
  await expect(row).toBeVisible();
  await row.hover();
  const trigger = row.getByRole("button", { name: "Message actions" });
  await expect(trigger).toBeVisible();
  await trigger.click();
  await expect(page.getByRole("menu", { name: "Message actions" })).toBeVisible();
}

async function pushSavedMessagesState(
  page: Page,
  savedMessages: Record<string, unknown>
): Promise<void> {
  await page.evaluate((nextSaved) => {
    const current = window.__harness.currentSnapshot();
    const nextGeneration = (current.state_generation ?? 0) + 1;
    const nextSnapshot = {
      ...current,
      state_generation: nextGeneration,
      state: {
        ...current.state,
        domain: {
          ...current.state.domain,
          saved_messages: nextSaved
        }
      }
    };
    window.__harness.setSnapshot(nextSnapshot);
    window.__harness.pushStateUpdate({
      protocol_version: 1,
      kind: "delta",
      generation: nextGeneration,
      changed: {
        state: {
          schema_version: current.state.schema_version,
          domain: {
            saved_messages: nextSaved
          }
        }
      }
    } as never);
  }, savedMessages);
}

test("save from message menu, list newest-first with jump-to-source, unsave, and keep across reload", async ({
  page
}) => {
  await gotoReadyShell(page);
  await seedTwoMessages(page);

  // 1. Save older message from the message actions menu.
  await page.evaluate(() => {
    window.__harness.clearInvocations();
  });
  await openMessageActionsFor(page, OLDER_EVENT_ID);
  const saveMenuItem = page.getByRole("menuitem", { name: "Save message" });
  await expect(saveMenuItem).toBeVisible();
  await saveMenuItem.click();

  await expect
    .poll(() =>
      page.evaluate(() => window.__harness.invocationsOf("save_message"))
    )
    .toEqual([
      {
        command: "save_message",
        args: {
          roomId: HARNESS_ROOM_ID,
          eventId: OLDER_EVENT_ID
        }
      }
    ]);

  // No optimistic local mutation before Rust publishes the updated slice.
  await openMessageActionsFor(page, OLDER_EVENT_ID);
  await expect(page.getByRole("menuitem", { name: "Save message" })).toBeVisible();
  await page.keyboard.press("Escape");

  // Rust settles Save with the older item.
  await pushSavedMessagesState(page, {
    load: { kind: "loaded" },
    items: [{ room_id: HARNESS_ROOM_ID, event_id: OLDER_EVENT_ID, ts: OLDER_TS }],
    operation: { kind: "succeeded", request_id: 1, operation: "save" },
    pending_mutations: []
  });

  // Re-opening the message menu now offers Remove from saved.
  await openMessageActionsFor(page, OLDER_EVENT_ID);
  await expect(page.getByRole("menuitem", { name: "Remove from saved" })).toBeVisible();
  await page.keyboard.press("Escape");

  // 2. Save newer message and verify Saved view lists newest-first.
  await openMessageActionsFor(page, NEWER_EVENT_ID);
  await page.getByRole("menuitem", { name: "Save message" }).click();
  await pushSavedMessagesState(page, {
    load: { kind: "loaded" },
    items: [
      { room_id: HARNESS_ROOM_ID, event_id: NEWER_EVENT_ID, ts: NEWER_TS },
      { room_id: HARNESS_ROOM_ID, event_id: OLDER_EVENT_ID, ts: OLDER_TS }
    ],
    operation: { kind: "succeeded", request_id: 2, operation: "save" },
    pending_mutations: []
  });

  const savedRailButton = page.getByRole("button", { name: "Saved messages" });
  await expect(savedRailButton).toBeVisible();
  await savedRailButton.click();

  await expect
    .poll(() =>
      page.evaluate(() => window.__harness.invocationsOf("list_saved_messages").length)
    )
    .toBeGreaterThanOrEqual(1);

  const savedList = page.getByRole("list", { name: "Saved messages" });
  await expect(savedList).toBeVisible();
  const rows = savedList.locator("[data-saved-event-id]");
  await expect(rows).toHaveCount(2);
  await expect(rows.nth(0)).toHaveAttribute("data-saved-event-id", NEWER_EVENT_ID);
  await expect(rows.nth(1)).toHaveAttribute("data-saved-event-id", OLDER_EVENT_ID);

  // Jump-to-source from Saved view invokes event navigation for the target.
  await page.evaluate(() => {
    window.__harness.clearInvocations();
  });
  await rows.nth(1).getByRole("button", { name: /Jump to message/i }).click();
  await expect
    .poll(() =>
      page.evaluate(() => window.__harness.invocationsOf("open_activity_event"))
    )
    .toEqual([
      {
        command: "open_activity_event",
        args: {
          roomId: HARNESS_ROOM_ID,
          eventId: OLDER_EVENT_ID
        }
      }
    ]);

  // 3. Reopen Saved view and unsave the older item.
  await savedRailButton.click();
  await expect(rows).toHaveCount(2);
  await page.evaluate(() => {
    window.__harness.clearInvocations();
  });
  await rows.nth(1).getByRole("button", { name: "Remove from saved" }).click();
  await expect
    .poll(() =>
      page.evaluate(() => window.__harness.invocationsOf("unsave_message"))
    )
    .toEqual([
      {
        command: "unsave_message",
        args: {
          roomId: HARNESS_ROOM_ID,
          eventId: OLDER_EVENT_ID
        }
      }
    ]);

  await pushSavedMessagesState(page, {
    load: { kind: "loaded" },
    items: [{ room_id: HARNESS_ROOM_ID, event_id: NEWER_EVENT_ID, ts: NEWER_TS }],
    operation: { kind: "succeeded", request_id: 3, operation: "unsave" },
    pending_mutations: []
  });

  await expect(rows).toHaveCount(1);
  await expect(rows.nth(0)).toHaveAttribute("data-saved-event-id", NEWER_EVENT_ID);

  // 4. Reload keeps the persisted saved item (hydrated by Rust) and keeps the unsaved item absent.
  await page.reload();
  await expect(page.getByRole("main", { name: "Conversation timeline" })).toBeVisible();
  await seedTwoMessages(page);
  await pushSavedMessagesState(page, {
    load: { kind: "loaded" },
    items: [{ room_id: HARNESS_ROOM_ID, event_id: NEWER_EVENT_ID, ts: NEWER_TS }],
    operation: { kind: "idle" },
    pending_mutations: []
  });

  await page.getByRole("button", { name: "Saved messages" }).click();
  const reloadedRows = page
    .getByRole("list", { name: "Saved messages" })
    .locator("[data-saved-event-id]");
  await expect(reloadedRows).toHaveCount(1);
  await expect(reloadedRows.nth(0)).toHaveAttribute("data-saved-event-id", NEWER_EVENT_ID);

  await openMessageActionsFor(page, NEWER_EVENT_ID);
  await expect(page.getByRole("menuitem", { name: "Remove from saved" })).toBeVisible();
  await page.keyboard.press("Escape");

  await openMessageActionsFor(page, OLDER_EVENT_ID);
  await expect(page.getByRole("menuitem", { name: "Save message" })).toBeVisible();
});
