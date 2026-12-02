/**
 * #2216: the room menu's "Mark all as read" is the room-wide action. It must be
 * offered from thread-only unread even when the room summary's latest event is
 * the thread reply itself, and one command must clear both the main-timeline
 * aggregate and the known thread's unread chip.
 */

import { expect, test, type Page } from "@playwright/test";
import type { DesktopSnapshot, RoomListItem } from "../src/domain/types";
import {
  HARNESS_ROOM_ID,
  gotoReadyShell,
  invocationCount,
  seedTimelineItems
} from "./support/basicOperations";
import { pushSnapshot } from "./support/stateUpdates";

const ROOT_ID = "$mark-all-read-root:example.invalid";
const REPLY_ID = "$mark-all-read-reply:example.invalid";

interface Harness {
  currentSnapshot(): DesktopSnapshot;
  clearInvocations(): void;
  invocationsOf(command: string): unknown[];
  setCommandResponse(command: string, response: unknown): void;
}

function threadRoot(unread: number) {
  return {
    id: { Event: { event_id: ROOT_ID } },
    sender: "@harness-bob:example.invalid",
    body: "Synthetic thread root",
    timestamp_ms: 1_800_000_000_000,
    in_reply_to_event_id: null,
    thread_root: null,
    thread_summary: {
      reply_count: 1,
      unread_count: unread,
      latest_event_id: REPLY_ID,
      latest_sender: "@harness-ada:example.invalid",
      latest_sender_label: "Member One",
      latest_body_preview: "Synthetic reply",
      latest_timestamp_ms: 1_800_000_060_000
    },
    reactions: [],
    can_react: false,
    is_redacted: false,
    is_hidden: false,
    can_redact: false,
    is_edited: false,
    can_edit: false
  };
}

function withThreadOnlyUnread(row: RoomListItem): RoomListItem {
  return {
    ...row,
    unread_count: 1,
    main_unread_count: 0,
    thread_unread_count: 1,
    display_count: 1,
    notification_count: 1,
    has_unread_content: true,
    is_attention_highlighted: true
  };
}

function withoutUnread(row: RoomListItem): RoomListItem {
  return {
    ...row,
    unread_count: 0,
    main_unread_count: 0,
    thread_unread_count: 0,
    display_count: 0,
    notification_count: 0,
    has_unread_content: false,
    is_attention_highlighted: false
  };
}

function withThreadOnlyUnreadSnapshot(base: DesktopSnapshot): DesktopSnapshot {
  const rooms = base.sidebar.sections.rooms.map((row) =>
    row.room_id === HARNESS_ROOM_ID ? withThreadOnlyUnread(row) : row
  );
  return {
    ...base,
    sidebar: {
      ...base.sidebar,
      space_rooms: base.sidebar.space_rooms.map((row) =>
        row.room_id === HARNESS_ROOM_ID ? withThreadOnlyUnread(row) : row
      ),
      sections: { ...base.sidebar.sections, rooms },
      space_unread_count: 1
    },
    state: {
      ...base.state,
      domain: {
        ...base.state.domain,
        rooms: base.state.domain.rooms.map((room) =>
          room.room_id === HARNESS_ROOM_ID
            ? {
                ...room,
                unread_count: 0,
                notification_count: 1,
                highlight_count: 0,
                thread_unread_count: 1,
                thread_highlight_count: 0,
                marked_unread: false,
                latest_event: {
                  ...room.latest_event!,
                  // The room's latest remote event is the thread reply, so the
                  // old main-timeline boundary cannot represent the read.
                  event_id: REPLY_ID,
                  relation_type: "m.thread",
                  relation_event_id: ROOT_ID,
                  thread_root_event_id: ROOT_ID
                }
              }
            : room
        )
      }
    }
  };
}

function clearedSnapshot(snapshot: DesktopSnapshot): DesktopSnapshot {
  const rooms = snapshot.sidebar.sections.rooms.map((row) =>
    row.room_id === HARNESS_ROOM_ID ? withoutUnread(row) : row
  );
  return {
    ...snapshot,
    sidebar: {
      ...snapshot.sidebar,
      space_rooms: snapshot.sidebar.space_rooms.map((row) =>
        row.room_id === HARNESS_ROOM_ID ? withoutUnread(row) : row
      ),
      sections: { ...snapshot.sidebar.sections, rooms },
      space_unread_count: 0
    },
    state: {
      ...snapshot.state,
      domain: {
        ...snapshot.state.domain,
        rooms: snapshot.state.domain.rooms.map((room) =>
          room.room_id === HARNESS_ROOM_ID
            ? {
                ...room,
                unread_count: 0,
                notification_count: 0,
                highlight_count: 0,
                thread_unread_count: 0,
                thread_highlight_count: 0,
                marked_unread: false
              }
            : room
        )
      }
    }
  };
}

test("Mark all as read clears the room and its known thread from thread-only unread", async ({
  page
}) => {
  await gotoReadyShell(page);
  await seedTimelineItems(page, [threadRoot(1)]);

  const rootRow = page.locator(`[data-item-id="${ROOT_ID}"]`);
  const threadBadge = rootRow.locator(".thread-summary-unread-badge");
  await expect(threadBadge).toHaveText("1");

  const base = await page.evaluate(() =>
    (window as unknown as { __harness: Harness }).__harness.currentSnapshot()
  );
  await pushSnapshot(page, withThreadOnlyUnreadSnapshot(base));

  const roomRow = page
    .getByTestId("room-item")
    .filter({ has: page.locator(".room-name", { hasText: "Harness Room" }) });
  await expect(roomRow.locator(".room-count")).toHaveText("1");

  // The mock's post-command snapshot is what Rust would project after the
  // write succeeded. The UI must not invent this before the command.
  const cleared = clearedSnapshot(withThreadOnlyUnreadSnapshot(base));
  await page.evaluate((snapshot) => {
    const api = (window as unknown as { __harness: Harness }).__harness;
    api.setCommandResponse("mark_room_and_threads_as_read", snapshot);
  }, cleared);
  await page.evaluate(() => (window as unknown as { __harness: Harness }).__harness.clearInvocations());

  await roomRow.click({ button: "right" });

  const markAll = page.getByRole("menuitem", { name: "Mark all as read", exact: true });
  await expect(markAll).toBeVisible();
  // Thread-only unread has no main-timeline boundary, so the narrower command
  // must not be offered for this room.
  await expect(
    page.getByRole("menuitem", { name: "Mark room timeline as read", exact: true })
  ).toHaveCount(0);

  await markAll.focus();
  await expect(markAll).toBeFocused();
  await page.keyboard.press("Enter");

  expect(await invocationCount(page, "mark_room_and_threads_as_read")).toBe(1);
  const invocations = await page.evaluate(() =>
    (window as unknown as { __harness: Harness }).__harness.invocationsOf(
      "mark_room_and_threads_as_read"
    )
  );
  expect(invocations).toEqual([
    { command: "mark_room_and_threads_as_read", args: { roomId: HARNESS_ROOM_ID } }
  ]);

  await expect(roomRow.locator(".room-count")).toHaveCount(0);
  await expect(roomRow.locator(".room-unread-dot")).toHaveCount(0);

  // The known thread's chip is cleared by the thread-cache projection the
  // command updates, not by a second user action.
  await seedTimelineItems(page, [threadRoot(0)], 3);
  await expect(threadBadge).toHaveCount(0);
});
