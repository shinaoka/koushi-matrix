// @vitest-environment jsdom

import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { message } from "../timelineViewTestSupport";
import { setActiveLocaleProfile, t } from "../../i18n/messages";
import { TimelineItemRow } from "./TimelineItemRow";

const rootId = "$root:example.invalid";
const replyId = "$reply:example.invalid";
const posted = new Date(2026, 9, 19, 8, 49).getTime();
const replied = new Date(2026, 9, 22, 10, 20).getTime();

beforeEach(() => {
  vi.useFakeTimers();
  vi.setSystemTime(new Date(2026, 9, 22, 12));
});
afterEach(() => {
  cleanup();
  vi.useRealTimers();
  setActiveLocaleProfile("en");
});

function renderRoot(options: {
  timestamp?: number | null;
  latestTimestamp?: number | null;
  context?: "room" | "thread" | "focused";
  summary?: boolean;
  unread?: number;
} = {}) {
  const timestamp = options.timestamp === undefined ? posted : options.timestamp;
  const item = {
    ...message(rootId, "Synthetic thread root"),
    timestamp_ms: timestamp,
    thread_summary: options.summary === false ? null : {
      reply_count: 2,
      latest_event_id: replyId,
      latest_sender: "@member:example.invalid",
      latest_sender_label: "Member 1",
      latest_body_preview: "Synthetic reply",
      latest_timestamp_ms: options.latestTimestamp === undefined ? replied : options.latestTimestamp,
      unread_count: options.unread ?? 0
    }
  };
  const onOpenThread = vi.fn();
  const result = render(<TimelineItemRow
    item={item}
    contentEventId={rootId}
    activityEventId={rootId}
    contentTimestampMs={timestamp}
    roomId="!room:example.invalid"
    presentationContext={options.context ?? "room"}
    showThreadSummary={options.context !== "thread"}
    onReply={vi.fn()}
    onOpenThread={onOpenThread}
    onSendReaction={vi.fn()}
    onRedactReaction={vi.fn()}
    onEdit={vi.fn()}
    onRedact={vi.fn()}
  />);
  return { ...result, onOpenThread };
}

describe("thread posting and reply dates", () => {
  it("shows the root's own time in its heading and the latest reply time in its summary", () => {
    const { container, onOpenThread } = renderRoot();
    const posting = container.querySelector("time")!;
    const latest = container.querySelector(".thread-latest-reply time")!;
    expect(posting.dateTime).toBe(new Date(posted).toISOString());
    expect(latest.getAttribute("datetime")).toBe(new Date(replied).toISOString());
    fireEvent.click(container.querySelector(".thread-summary-chip")!);
    expect(onOpenThread).toHaveBeenCalledWith("!room:example.invalid", rootId, "existingThread");
    for (const time of [posting, latest]) {
      fireEvent.focus(time);
      expect(screen.getByRole("tooltip").textContent).toContain("2026");
      fireEvent.blur(time);
    }
  });

  it.each(["thread", "focused"] as const)("keeps the usual heading in the %s surface", (context) => {
    const { container } = renderRoot({ context });
    expect(container.querySelector(".message-posted-at")).toBeNull();
    expect(container.querySelector(".message-heading time")).not.toBeNull();
  });

  it("keeps ordinary messages and roots at their original position compact", () => {
    const { container } = renderRoot({ summary: false });
    expect(container.querySelector(".message-posted-at")).toBeNull();
    expect(container.querySelector(".message-heading time")).not.toBeNull();
    expect(container.querySelector(".thread-latest-reply")).toBeNull();
  });

  it("does not invent missing dates", () => {
    const { container } = renderRoot({ timestamp: null, latestTimestamp: null });
    expect(container.querySelector("time")).toBeNull();
    expect(container.querySelector(".message-posted-at")).toBeNull();
    expect(container.querySelector(".thread-latest-reply")).toBeNull();
  });

  it("localizes the latest activity timestamp in Japanese", () => {
    setActiveLocaleProfile("ja");
    const { container } = renderRoot();
    expect(container.querySelector(".thread-latest-reply")?.textContent).toContain("最終返信");
    expect(container.querySelector(".thread-latest-reply")?.textContent).toContain("今日");
  });
});

describe("thread unread badge", () => {
  it("overlays the unread count on the summary chip instead of a separate row", () => {
    const { container, onOpenThread } = renderRoot({ unread: 3 });
    expect(container.querySelector(".thread-new-replies-chip")).toBeNull();
    const chip = container.querySelector<HTMLButtonElement>(".thread-summary-chip")!;
    const badge = chip.querySelector(".thread-summary-unread-badge")!;
    expect(badge.textContent).toBe("3");
    expect(chip.getAttribute("aria-label")).toContain(t("timeline.threadNotificationCount", { count: 3 }));
    fireEvent.click(badge);
    expect(onOpenThread).toHaveBeenCalledWith("!room:example.invalid", rootId, "existingThread");
  });

  it("shows no unread count on the root inside the open thread pane", () => {
    const { container } = renderRoot({ unread: 1, context: "thread" });
    expect(container.querySelector(".thread-new-replies-chip")).toBeNull();
    expect(container.querySelector(".thread-summary-unread-badge")).toBeNull();
    expect(container.querySelector(".thread-summary-chip")).toBeNull();
  });

  it("omits the badge when the thread has no unread replies", () => {
    const { container } = renderRoot();
    expect(container.querySelector(".thread-summary-unread-badge")).toBeNull();
  });

  it("caps the badge at 99+ and keeps the full count in the labels (#1857)", () => {
    const { container } = renderRoot({ unread: 104 });
    const chip = container.querySelector<HTMLButtonElement>(".thread-summary-chip")!;
    const badge = chip.querySelector(".thread-summary-unread-badge")!;
    expect(badge.textContent).toBe("99+");
    expect(badge.getAttribute("title")).toContain("104");
    expect(chip.getAttribute("aria-label")).toContain("104");
  });

  it("shows 99 itself rather than the cap", () => {
    const { container } = renderRoot({ unread: 99 });
    expect(container.querySelector(".thread-summary-unread-badge")?.textContent).toBe("99");
  });
});
