// @vitest-environment jsdom

import { cleanup, fireEvent, render } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { TimelineFormattedBody } from "../../domain/coreEvents";
import { message } from "../timelineViewTestSupport";
import { TimelineItemRow } from "./TimelineItemRow";

afterEach(cleanup);

const formatted = (html: string): TimelineFormattedBody => ({
  html,
  plain_text: html.replace(/<[^>]+>/g, ""),
  code_blocks: []
});

function renderRowWithQuoteSpoiler() {
  const item = {
    ...message("$reply:example.invalid", "B-piece0 B-piece1 B-piece2"),
    formatted: formatted(
      'B-piece0 <span data-mx-spoiler="body">B-piece1</span> B-piece2'
    ),
    in_reply_to_event_id: "$quoted:example.invalid",
    reply_quote: {
      event_id: "$quoted:example.invalid",
      sender: "@alice:example.invalid",
      sender_label: "Alice",
      body_preview: "A-piece0 A-piece1 A-piece2",
      formatted: formatted(
        'A-piece0 <span data-mx-spoiler="quote">A-piece1</span> A-piece2'
      ),
      state: "ready" as const
    }
  };
  const view = render(
    <TimelineItemRow
      item={item}
      roomId="!room:example.invalid"
      onReply={vi.fn()}
      onOpenThread={vi.fn()}
      onSendReaction={vi.fn()}
      onRedactReaction={vi.fn()}
      onEdit={vi.fn()}
      onRedact={vi.fn()}
    />
  );
  const bodySpoiler = view.container.querySelector<HTMLButtonElement>(
    ".message-body .message-spoiler"
  )!;
  const quoteSpoiler = view.container.querySelector<HTMLButtonElement>(
    ".reply-quote .message-spoiler"
  )!;
  return { bodySpoiler, quoteSpoiler };
}

describe("reply quote spoiler reveals (#2574)", () => {
  it("keeps the quote's spoiler hidden when the body's spoiler at the same node position is revealed", () => {
    const { bodySpoiler, quoteSpoiler } = renderRowWithQuoteSpoiler();

    fireEvent.click(bodySpoiler);

    expect(bodySpoiler.dataset.revealed).toBe("true");
    expect(quoteSpoiler.dataset.revealed).toBe("false");
  });

  it("keeps the body's spoiler hidden when the quote's spoiler at the same node position is revealed", () => {
    const { bodySpoiler, quoteSpoiler } = renderRowWithQuoteSpoiler();

    fireEvent.click(quoteSpoiler);

    expect(quoteSpoiler.dataset.revealed).toBe("true");
    expect(bodySpoiler.dataset.revealed).toBe("false");
  });
});
