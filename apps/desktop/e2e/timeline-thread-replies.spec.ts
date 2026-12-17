import { expect, test, type Page } from "@playwright/test";

import { roomTimelineKey, type TimelineItem } from "../src/domain/coreEvents";
import { t } from "../src/i18n/messages";

const ACCOUNT_KEY = "@harness-user:example.invalid";
const ROOM_ID = "!harness-room:example.invalid";
const ROOM_KEY = roomTimelineKey(ACCOUNT_KEY, ROOM_ID);
const ROOT_EVENT_ID = "$old-thread-root:example.invalid";
const LATEST_REPLY_EVENT_ID = "$latest-thread-reply:example.invalid";
const ROOT_BODY = "Old root stays root-owned";
const LATEST_REPLY_BODY = "Latest threaded activity";

function roomEvent(id: string, index: number, isReply = false): TimelineItem {
  return {
    id: { Event: { event_id: id } },
    sender: isReply ? "@reply:example.invalid" : "@member:example.invalid",
    sender_label: isReply ? "Reply author" : "Member 1",
    body: isReply ? LATEST_REPLY_BODY : id === ROOT_EVENT_ID ? ROOT_BODY : `Post ${index}`,
    timestamp_ms: 1_800_000_000_000 + index * 60_000,
    in_reply_to_event_id: null,
    thread_root: isReply ? ROOT_EVENT_ID : null,
    thread_summary: null,
    reactions: [],
    can_react: true,
    can_edit: false,
    can_redact: false,
    is_redacted: false,
    is_hidden: false,
    is_edited: false
  };
}

async function gotoReadyApp(page: Page): Promise<void> {
  await page.goto("/appHarness.html");
  await expect(page.getByRole("main", { name: t("timeline.conversation") })).toBeVisible();
}

async function pushInitialItems(
  page: Page,
  generation: number,
  items: readonly TimelineItem[]
): Promise<void> {
  await page.evaluate(
    async ({ key, nextGeneration, nextItems }) => {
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
        // The test fixture delivers the public CoreEvent wire payload.
        // eslint-disable-next-line @typescript-eslint/no-explicit-any
      } as any);
    },
    { key: ROOM_KEY, nextGeneration: generation, nextItems: items }
  );
}

async function appendReply(page: Page, eventId: string, index: number, batchId = 1) {
  await page.evaluate(async ({ key, item, batchId }) => {
    await window.__harness.pushCoreEvent({
      kind: "Timeline",
      event: { ItemsUpdated: {
        key, generation: 101, batch_id: batchId, diffs: [{ PushBack: { item } }]
      } }
    });
  }, { key: ROOM_KEY, item: roomEvent(eventId, index, true), batchId });
}

function lastRoomObservation(page: Page) {
  return page.evaluate(() => window.__harness.invocationsOf("observe_timeline_viewport")
    .filter(call => !call.args?.threadRootEventId).at(-1)?.args);
}

test("room replies retain their place before and after opening their thread", async ({ page }) => {
  await page.setViewportSize({ width: 1500, height: 800 });
  await gotoReadyApp(page);
  const items = Array.from({ length: 38 }, (_, index) =>
    index === 0 ? roomEvent(ROOT_EVENT_ID, index) :
    index === 19 ? roomEvent(LATEST_REPLY_EVENT_ID, index, true) :
    roomEvent(`$post-${index}:example.invalid`, index)
  );
  await pushInitialItems(page, 101, items);
  const room = page.getByTestId("timeline-view").first();
  await expect(room).toHaveAttribute("data-total-items", "38");

  // A reader has scrolled away from the live edge before a new reply arrives.
  await room.evaluate(element => {
    element.dispatchEvent(new WheelEvent("wheel", { bubbles: true, deltaY: -200 }));
    element.scrollTop = (element.scrollHeight - element.clientHeight) / 2;
    element.dispatchEvent(new Event("scroll", { bubbles: true }));
  });
  await expect.poll(() => lastRoomObservation(page)).toMatchObject({ atBottom: false });
  const reply = room.locator(`[data-event-id="${LATEST_REPLY_EVENT_ID}"]`);
  await expect(reply).toBeInViewport({ ratio: 1 });
  const offset = () => reply.evaluate(element => {
    const viewport = element.closest('[data-testid="timeline-view"]')!;
    return Math.round(element.getBoundingClientRect().top - viewport.getBoundingClientRect().top);
  });
  const initialOffset = await offset();

  await appendReply(page, "$another:example.invalid", 38);
  await expect(room).toHaveAttribute("data-total-items", "39");
  await expect.poll(offset).toBe(initialOffset);
  await expect.poll(() => lastRoomObservation(page)).toMatchObject({ atBottom: false });
  await expect(reply.getByText("Reply author")).toBeVisible();
  await expect(reply.getByRole("time")).toHaveAttribute("datetime", new Date(items[19].timestamp_ms!).toISOString());
  await expect(reply.getByRole("button", { name: /Open thread, Reply to.*Member 1/ })).toBeVisible();
  await reply.locator(".message-body").click();
  await expect.poll(() => page.evaluate(() => window.__harness.invocationsOf("open_thread").at(-1)?.args))
    .toMatchObject({ roomId: ROOM_ID, rootEventId: ROOT_EVENT_ID, intent: "existingThread" });
  const close = page.locator(".thread-header button").first();
  await expect(close).toBeVisible();
  await expect.poll(offset).toBe(initialOffset);
  await close.click();
  await expect(close).toHaveCount(0);
  await expect.poll(offset).toBe(initialOffset);
  await expect.poll(() => lastRoomObservation(page)).toMatchObject({ atBottom: false });

  // After the reader returns to the live edge the next reply follows normally.
  await room.evaluate(element => {
    element.dispatchEvent(new WheelEvent("wheel", { bubbles: true, deltaY: 200 }));
    element.scrollTop = element.scrollHeight;
    element.dispatchEvent(new Event("scroll", { bubbles: true }));
  });
  await expect.poll(() => lastRoomObservation(page)).toMatchObject({ atBottom: true });
  const newest = "$newest:example.invalid";
  await appendReply(page, newest, 39, 2);
  await expect(room.locator(`[data-event-id="${newest}"]`)).toBeInViewport({ ratio: 1 });
  await expect.poll(() => lastRoomObservation(page)).toMatchObject({ atBottom: true, lastVisibleEventId: newest });
});

test("a reply whose root is outside the room window opens the correct thread by keyboard", async ({ page }) => {
  await gotoReadyApp(page);
  await pushInitialItems(page, 101, [roomEvent(LATEST_REPLY_EVENT_ID, 3, true)]);
  const row = page.locator(`article[data-event-id="${LATEST_REPLY_EVENT_ID}"]`);
  const opener = row.getByRole("button", { name: "Open thread, Thread reply" });
  await opener.focus();
  await opener.press("Enter");
  await expect.poll(() => page.evaluate(() => window.__harness.invocationsOf("open_thread").at(-1)?.args))
    .toMatchObject({ roomId: ROOM_ID, rootEventId: ROOT_EVENT_ID, intent: "existingThread" });
});

test("reports the exact room reply only after its body end is visible in a settled viewport", async ({ page }) => {
  await gotoReadyApp(page);
  const first = roomEvent(ROOT_EVENT_ID, 0);
  const reply = roomEvent(LATEST_REPLY_EVENT_ID, 1, true);
  const items = [first, reply, ...Array.from({ length: 20 }, (_, i) => roomEvent(`$following-${i}`, i + 2))];
  await page.evaluate(async ({ key, items, firstId }) => {
    await window.__harness.pushCoreEvent({ kind: "Timeline", event: {
      InitialItems: { request_id: null, actor_generation: 7, generation: 101, key, items }
    } });
    await window.__harness.pushCoreEvent({ kind: "Timeline", event: {
      NavigationUpdated: { key, snapshot: {
        display_window: { revision: 9, first_event_id: firstId, last_event_id: "$following-19", reaches_live_end: true },
        read_marker_event_id: null, read_marker_display_event_id: null, first_unread_event_id: null,
        first_unread_display_event_id: null, unread_event_count: 0, unread_position: "none",
        newer_event_count: 0, can_jump_to_bottom: false, local_viewed_event_id: null,
        server_confirmed_read_event_id: null, read_state_sync: "notRequested"
      } }
    } });
  }, { key: ROOM_KEY, items, firstId: ROOT_EVENT_ID });
  const room = page.getByTestId("timeline-view").first();
  await expect(room).toHaveAttribute("data-total-items", String(items.length));
  const reads = () => page.evaluate(() => window.__harness.invocationsOf("observe_timeline_viewport")
    .map(call => call.args).filter(args => Array.isArray(args?.settledThreadReplyEventIds)));
  await room.evaluate(node => { node.scrollTop = node.scrollHeight; });
  await expect(page.getByText("Post 21", { exact: true })).toBeInViewport();
  expect(await reads()).toEqual([]);
  await room.hover();
  await page.mouse.wheel(0, -8000);
  await expect(room.locator("[data-thread-reply-end]")).toBeInViewport();
  await expect.poll(reads).toContainEqual(expect.objectContaining({
    settledThreadReplyEventIds: [LATEST_REPLY_EVENT_ID],
    displayWindowRevision: 9, settledThreadReplyGeneration: 101, settledThreadReplyActorGeneration: 7,
    atBottom: false, threadRootEventId: null
  }));
});
