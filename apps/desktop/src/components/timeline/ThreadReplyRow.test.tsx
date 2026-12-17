// @vitest-environment jsdom
import { cleanup, fireEvent, render, within } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import type { TimelineItem } from "../../domain/coreEvents";
import { message } from "../timelineViewTestSupport";
import { TimelineItemRow } from "./TimelineItemRow";

afterEach(cleanup);

const roomId = "!room:example.invalid";
const rootId = "$root:example.invalid";
const replyId = "$reply:example.invalid";

function renderReply(context: "room" | "thread" | "focused" = "room", overrides: Partial<TimelineItem> = {}) {
  const item = {
    ...message(replyId, "A reply to the original post."),
    sender_label: "Member 2",
    thread_root: rootId,
    ...overrides
  };
  const onOpenThread = vi.fn();
  const onReply = vi.fn();
  const view = render(<TimelineItemRow
    item={item}
    roomId={roomId}
    presentationContext={context}
    onReply={onReply}
    onOpenThread={onOpenThread}
    onSendReaction={vi.fn()}
    onRedactReaction={vi.fn()}
    onEdit={vi.fn()}
    onRedact={vi.fn()}
  />);
  return { view, item, onOpenThread, onReply };
}

it("opens the containing thread from the room reply body or accessible link and preserves message actions", () => {
  const { view, item, onOpenThread, onReply } = renderReply();
  const row = within(view.getByRole("article"));
  expect(row.getByText("Member 2")).toBeDefined();
  expect(row.getByRole("time").getAttribute("datetime")).toBe(new Date(item.timestamp_ms!).toISOString());
  fireEvent.click(row.getByText(item.body!));
  expect(onOpenThread).toHaveBeenCalledWith(roomId, rootId, "existingThread");
  fireEvent.click(row.getByRole("button", { name: /^Open thread,/ }));
  fireEvent.click(row.getByRole("button", { name: "Reply in thread" }));
  expect(onOpenThread.mock.calls).toEqual(Array(3).fill([roomId, rootId, "existingThread"]));
  fireEvent.click(row.getByRole("button", { name: "Reply to message" }));
  expect(onReply).toHaveBeenCalledWith(roomId, replyId);
  expect(onOpenThread).toHaveBeenCalledTimes(3);
});

it.each(["thread", "focused"] as const)("keeps the %s reply body independent of room thread navigation", (context) => {
  const { view, item, onOpenThread } = renderReply(context);
  fireEvent.click(view.getByText(item.body!));
  expect(view.queryByRole("button", { name: /^Open thread,/ })).toBeNull();
  expect(onOpenThread).not.toHaveBeenCalled();
});

it("keeps text selection and inline controls independent of thread navigation", () => {
  const { view, onOpenThread } = renderReply("room", {
    body: "A hidden answer", spoiler_spans: [{ start_utf16: 2, end_utf16: 8 }]
  });
  const body = view.container.querySelector<HTMLElement>(".message-body")!;
  const selected = document.createRange();
  selected.selectNodeContents(body);
  window.getSelection()!.addRange(selected);
  fireEvent.click(body);
  expect(onOpenThread).not.toHaveBeenCalled();
  window.getSelection()!.removeAllRanges();
  fireEvent.click(within(body).getByRole("button"));
  expect(onOpenThread).not.toHaveBeenCalled();
  const sentinel = view.container.querySelector(`[data-thread-reply-end="${replyId}"]`)!;
  expect(sentinel.previousElementSibling).toBe(body);
  expect(sentinel.textContent).toBe("");
});

it.each([{ is_redacted: true }, { body: "" }])("omits the read sentinel for unreadable content", overrides => {
  const { view } = renderReply("room", overrides);
  expect(view.container.querySelector("[data-thread-reply-end]")).toBeNull();
});
