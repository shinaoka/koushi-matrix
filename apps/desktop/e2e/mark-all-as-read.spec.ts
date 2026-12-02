import { expect, test, type Page } from "@playwright/test";
import type { DesktopSnapshot, RoomListItem } from "../src/domain/types";
import { t } from "../src/i18n/messages";
import { pushSnapshot } from "./support/stateUpdates";

// #2216: a thread-only unread conversation still offers the conversation-wide
// read action, and the renderer delegates the boundary to Rust.
interface Harness {
  currentSnapshot(): DesktopSnapshot;
  clearInvocations(): void;
  invocationsOf(command: string): unknown[];
  setCommandResponse(command: string, response: unknown): void;
}

const ROOM_ID = "!thread-only:example.invalid";

function threadOnlyRow(): RoomListItem {
  return {
    room_id: ROOM_ID,
    display_name: "Thread only",
    avatar: null,
    tags: { favourite: null, low_priority: null },
    unread_count: 0,
    main_unread_count: 0,
    thread_unread_count: 4,
    notification_count: 0,
    display_count: 4,
    highlight_count: 0,
    has_unread_content: true,
    is_attention_highlighted: false,
    has_unread_mention: false,
    is_muted: false
  };
}

async function openHarness(page: Page): Promise<DesktopSnapshot> {
  await page.goto("/appHarness.html");
  await expect(page.getByRole("complementary", { name: t("workspace.rooms") })).toBeVisible();
  return page.evaluate(() => {
    const harness = (window as unknown as { __harness: Harness }).__harness;
    harness.setCommandResponse("mark_room_and_threads_as_read", {
      protocolVersion: 1,
      admittedGeneration: 0
    });
    return harness.currentSnapshot();
  });
}

test("a thread-only row dispatches the conversation-wide read command (#2216)", async ({ page }) => {
  const base = await openHarness(page);
  const room = threadOnlyRow();
  await pushSnapshot(page, {
    ...base,
    sidebar: {
      ...base.sidebar,
      active_space_id: null,
      account_home: { ...base.sidebar.account_home, is_active: true },
      space_rail: base.sidebar.space_rail.map((space) => ({ ...space, is_active: false })),
      space_rooms: [room],
      global_dms: [],
      sections: { favourites: [], rooms: [room], people: [], low_priority: [], not_joined: [] }
    },
    state: {
      ...base.state,
      ui: {
        ...base.state.ui,
        navigation: { ...base.state.ui.navigation, active_space_id: null, active_room_id: null }
      }
    }
  });

  const rooms = page.getByRole("region", { name: t("roomList.categoryRooms"), exact: true });
  await expect(rooms.locator(".room-name")).toHaveText(["Thread only"]);
  await expect(rooms.locator(".room-count")).toHaveText("4");

  await page.evaluate(() => {
    const harness = (window as unknown as { __harness: Harness }).__harness;
    harness.clearInvocations();
  });
  await rooms.getByRole("button", { name: "Thread only" }).click({ button: "right" });
  await expect(
    page.getByRole("menuitem", { name: t("room.markAllAsRead"), exact: true })
  ).toBeVisible();
  await expect(
    page.getByRole("menuitem", { name: t("room.markAsRead"), exact: true })
  ).toHaveCount(0);
  await page.getByRole("menuitem", { name: t("room.markAllAsRead"), exact: true }).click();

  await expect
    .poll(() =>
      page.evaluate(() => {
        const harness = (window as unknown as { __harness: Harness }).__harness;
        return harness.invocationsOf("mark_room_and_threads_as_read");
      })
    )
    .toEqual([{ command: "mark_room_and_threads_as_read", args: { roomId: ROOM_ID } }]);
});
