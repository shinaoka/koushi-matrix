// @vitest-environment jsdom

import { cleanup, fireEvent, render } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { openExternalHttpUrl } from "../../backend/linkMediaRuntime";
import type { TimelineFormattedBody } from "../../domain/coreEvents";

vi.mock("../../backend/linkMediaRuntime", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../backend/linkMediaRuntime")>()),
  openExternalHttpUrl: vi.fn(async () => undefined)
}));
import { message } from "../timelineViewTestSupport";
import { TimelineItemRow } from "./TimelineItemRow";

afterEach(() => {
  cleanup();
  vi.mocked(openExternalHttpUrl).mockClear();
});

const formatted = (html: string): TimelineFormattedBody => ({
  html,
  plain_text: html.replace(/<[^>]+>/g, ""),
  code_blocks: []
});

function row(item: ReturnType<typeof message>) {
  return (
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
}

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
  const view = render(row(item));
  const bodySpoiler = view.container.querySelector<HTMLButtonElement>(
    ".message-body .message-spoiler"
  )!;
  const quoteSpoiler = view.container.querySelector<HTMLButtonElement>(
    ".reply-quote .message-spoiler"
  )!;
  return { bodySpoiler, quoteSpoiler };
}

describe("spoiler and link nesting (#2589)", () => {
  it("reveals a hidden spoiler inside a link without following the link", () => {
    const item = {
      ...message("$linked-spoiler:example.invalid", "L-piece0 L-piece1 L-piece2"),
      formatted: formatted(
        'L-piece0 <a href="https://example.org/L"><span data-mx-spoiler>L-piece1</span></a> L-piece2'
      )
    };
    const view = render(row(item));
    const spoiler = view.container.querySelector<HTMLButtonElement>(
      ".message-body .message-spoiler"
    )!;

    fireEvent.click(spoiler);

    expect(spoiler.dataset.revealed).toBe("true");
    expect(spoiler.textContent).toBe("L-piece1");
    expect(openExternalHttpUrl).not.toHaveBeenCalled();

    fireEvent.click(spoiler);
    expect(openExternalHttpUrl).toHaveBeenCalledWith("https://example.org/L");
  });

  it("reveals a hidden spoiler wrapping a link, then lets the link open", () => {
    const item = {
      ...message("$spoiler-link:example.invalid", "K-piece0 K-piece1"),
      formatted: formatted(
        'K-piece0 <span data-mx-spoiler><a href="https://example.org/K">K-piece1</a></span>'
      )
    };
    const view = render(row(item));
    const spoiler = view.container.querySelector<HTMLButtonElement>(
      ".message-body .message-spoiler"
    )!;

    fireEvent.click(spoiler);

    expect(spoiler.dataset.revealed).toBe("true");
    expect(openExternalHttpUrl).not.toHaveBeenCalled();

    const link = spoiler.querySelector("a")!;
    fireEvent.click(link);
    expect(openExternalHttpUrl).toHaveBeenCalledWith("https://example.org/K");
  });
});

describe("edited message spoiler reveals (#2577)", () => {
  it.each([true, false])("hides the replacement spoiler (previously revealed: %s)", (revealed) => {
    const item = {
      ...message("$edited:example.invalid", "G-piece0 G-piece1"),
      is_edited: true,
      formatted: formatted('G-piece0 <span data-mx-spoiler>G-piece1</span>')
    };
    const view = render(row(item));
    const spoiler = () => view.container.querySelector<HTMLButtonElement>(
      ".message-body .message-spoiler"
    )!;
    expect(spoiler().dataset.revealed).toBe("false");
    if (revealed) fireEvent.click(spoiler());
    expect(spoiler().dataset.revealed).toBe(String(revealed));

    view.rerender(row({ ...item, formatted: { ...item.formatted } }));
    expect(spoiler().dataset.revealed).toBe(String(revealed));

    view.rerender(row({
      ...item,
      body: "H-piece0 H-piece1",
      formatted: formatted('H-piece0 <span data-mx-spoiler>H-piece1</span>')
    }));

    expect(view.container.querySelector(".message-body")?.textContent).toContain("H-piece0");
    expect(spoiler().dataset.revealed).toBe("false");
    fireEvent.click(spoiler());
    expect(spoiler().textContent).toBe("H-piece1");

    view.rerender(row(item));
    expect(spoiler().dataset.revealed).toBe("false");
  });
});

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
