// @vitest-environment jsdom

// #2617 — After an edit, a stale timeline-level spoiler reveal must not cause
// hidden replacement spoiler custom emoji to demand display slots (#2605 AC5).

import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type {
  CoreEventPayload,
  ReplyQuote,
  TimelineFormattedBody,
  TimelineItem
} from "../domain/coreEvents";
import type { ReplaceDisplayDemand } from "../domain/displayDemand";
import { TimelineView, clearTimelineViewportSessionMemoryForTests } from "./TimelineView";
import {
  bodySpoilerRevealScope,
  collectDisplaySlots,
  pruneRevealedSpoilers,
  quoteSpoilerRevealScope,
  recordRevealedSpoiler
} from "./timeline/displayDemandSlots";
import { fakePort } from "./timeline/fakeDisplayDemandPort.testSupport";
import { KEY, baseTransport, message, mockTimelineRects } from "./timelineViewTestSupport";

const ROOM = "!room:example.invalid";
const TARGET_EVENT = "$edited-spoiler:example.invalid";
const OLD_EMOJI_MXC = "mxc://example.invalid/spoiler-emoji-old";
const NEW_EMOJI_MXC = "mxc://example.invalid/spoiler-emoji-new";
const QUOTE_OLD_EMOJI_MXC = "mxc://example.invalid/quote-spoiler-emoji-old";
const QUOTE_NEW_EMOJI_MXC = "mxc://example.invalid/quote-spoiler-emoji-new";
const ROW_HEIGHT = 60;
const VIEWPORT_HEIGHT = 300;

let restoreScrollIntoView = () => undefined;

afterEach(() => {
  restoreScrollIntoView();
  restoreScrollIntoView = () => undefined;
  cleanup();
  clearTimelineViewportSessionMemoryForTests();
  vi.restoreAllMocks();
});

function formatted(html: string): TimelineFormattedBody {
  return {
    html,
    plain_text: html.replace(/<[^>]+>/g, ""),
    code_blocks: []
  };
}

function spoilerEmojiMessage(
  eventId: string,
  lead: string,
  mxcUri: string,
  options?: { isEdited?: boolean; quoteHtml?: string }
): TimelineItem {
  const html = `${lead} <span data-mx-spoiler><img data-mx-emoticon src="${mxcUri}" alt=":emoji:"></span>`;
  const replyQuote: ReplyQuote | null = options?.quoteHtml
    ? {
        event_id: "$quoted:example.invalid",
        sender: "@bob:example.invalid",
        sender_label: "Bob",
        body_preview: "quoted",
        formatted: formatted(options.quoteHtml),
        media: null,
        permalink: null,
        can_open: true,
        state: "ready"
      }
    : null;
  return {
    ...message(eventId, `${lead} :emoji:`),
    is_edited: options?.isEdited ?? false,
    formatted: formatted(html),
    in_reply_to_event_id: replyQuote?.event_id ?? null,
    reply_quote: replyQuote
  };
}

async function settle(): Promise<void> {
  for (let pass = 0; pass < 4; pass += 1) {
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 20));
    });
  }
}

function eventIdOf(item: TimelineItem): string {
  return (item.id as { Event: { event_id: string } }).Event.event_id;
}

async function renderMeasuredTimeline(initial: TimelineItem[]) {
  const rects: Record<string, { top: number; height: number }> = {};
  initial.forEach((item, index) => {
    rects[eventIdOf(item)] = { top: index * ROW_HEIGHT, height: ROW_HEIGHT };
  });
  const containerRef: { current: HTMLElement | null } = { current: null };
  mockTimelineRects(rects, { top: 0, height: VIEWPORT_HEIGHT }, containerRef);

  const scrollIntoView = Element.prototype.scrollIntoView;
  Element.prototype.scrollIntoView = () => undefined;
  restoreScrollIntoView = () => {
    Element.prototype.scrollIntoView = scrollIntoView;
  };

  const { port } = fakePort();
  const replaceRequests: ReplaceDisplayDemand[] = [];
  const origReplace = port.replace;
  const trackingPort = {
    ...port,
    replace: async (request: ReplaceDisplayDemand) => {
      replaceRequests.push(request);
      return origReplace(request);
    }
  };

  let emit: (payload: CoreEventPayload) => void = () => undefined;
  const transport = baseTransport({
    displayDemand: trackingPort,
    listenCoreEvents(listener) {
      emit = listener;
      return () => undefined;
    }
  });

  render(
    <TimelineView
      timelineKey={KEY}
      roomId={ROOM}
      transport={transport}
      onReply={vi.fn()}
    />
  );

  const timeline = await screen.findByTestId("timeline-view");
  containerRef.current = timeline;
  const scrollHeight = Math.max(VIEWPORT_HEIGHT, initial.length * ROW_HEIGHT);
  Object.defineProperties(timeline, {
    clientHeight: { value: VIEWPORT_HEIGHT, configurable: true },
    scrollHeight: { value: scrollHeight, configurable: true },
    scrollTop: {
      value: Math.max(0, scrollHeight - VIEWPORT_HEIGHT),
      writable: true,
      configurable: true
    }
  });

  act(() => {
    emit({
      kind: "Timeline",
      event: {
        InitialItems: {
          request_id: null,
          key: KEY,
          generation: 1,
          items: initial
        }
      }
    });
  });
  await settle();

  const emojiSlotsOf = (request: ReplaceDisplayDemand | undefined, rowId = TARGET_EVENT) =>
    (request?.entries ?? [])
      .filter((entry) => entry.slot.row === rowId && entry.purpose === "imagePackEmoji")
      .map((entry) => ({ slot: entry.slot.slot, source: entry.source_event_id }));

  return {
    timeline,
    rects,
    replaceRequests,
    emit: (payload: CoreEventPayload) => act(() => emit(payload)),
    latestEmojiSlots: (rowId = TARGET_EVENT) => emojiSlotsOf(replaceRequests.at(-1), rowId),
    emojiSlotsSince: (fromIndex: number, rowId = TARGET_EVENT) =>
      replaceRequests.slice(fromIndex).map((request) => emojiSlotsOf(request, rowId)),
    bodySpoiler: () =>
      document.querySelector<HTMLButtonElement>(
        `[data-item-id="${TARGET_EVENT}"] .message-body .message-spoiler`
      ),
    quoteSpoiler: () =>
      document.querySelector<HTMLButtonElement>(
        `[data-item-id="${TARGET_EVENT}"] .reply-quote .message-spoiler`
      )
  };
}

describe("#2617 stale timeline spoiler reveals after edit or row exit (#2605 AC5)", () => {
  it("hides the replacement spoiler after an edit and emits zero display-demand emoji slots until revealed again", async () => {
    const initial = spoilerEmojiMessage(TARGET_EVENT, "first", OLD_EMOJI_MXC, {
      isEdited: false
    });
    const view = await renderMeasuredTimeline([initial]);

    // AC5 baseline: hidden spoiler emits zero emoji demand.
    expect(view.bodySpoiler()?.dataset.revealed).toBe("false");
    expect(view.latestEmojiSlots()).toEqual([]);

    // Reader reveals the original spoiler -> its custom emoji now enters display demand.
    fireEvent.click(view.bodySpoiler()!);
    await settle();
    expect(view.bodySpoiler()?.dataset.revealed).toBe("true");
    expect(view.latestEmojiSlots()).toEqual([
      { slot: "body:0", source: `emoji:${OLD_EMOJI_MXC}` }
    ]);

    // Edit replaces the spoiler at the same node position with a new spoiler + new custom emoji.
    const replaceCountBeforeEdit = view.replaceRequests.length;
    const edited = spoilerEmojiMessage(TARGET_EVENT, "second", NEW_EMOJI_MXC, {
      isEdited: true
    });
    view.emit({
      kind: "Timeline",
      event: {
        ItemsUpdated: {
          key: KEY,
          generation: 1,
          batch_id: 1,
          diffs: [{ Set: { index: 0, item: edited } }]
        }
      }
    });
    await settle();

    // Replacement spoiler must start hidden and MUST NOT emit any display-demand slot
    // (not even transiently) until the reader explicitly reveals the replacement spoiler.
    expect(view.bodySpoiler()?.dataset.revealed).toBe("false");
    expect(view.latestEmojiSlots()).toEqual([]);
    for (const batchSlots of view.emojiSlotsSince(replaceCountBeforeEdit)) {
      expect(batchSlots).toEqual([]);
    }

    // Revealing the replacement spoiler now demands the replacement emoji.
    fireEvent.click(view.bodySpoiler()!);
    await settle();
    expect(view.bodySpoiler()?.dataset.revealed).toBe("true");
    expect(view.latestEmojiSlots()).toEqual([
      { slot: "body:0", source: `emoji:${NEW_EMOJI_MXC}` }
    ]);
  });

  it("withdraws demand on a subsequent edit even with the same emoji MXC and does not resurrect stale state if reverted", async () => {
    const firstEdit = spoilerEmojiMessage(TARGET_EVENT, "rev-1", OLD_EMOJI_MXC, {
      isEdited: true
    });
    const view = await renderMeasuredTimeline([firstEdit]);

    fireEvent.click(view.bodySpoiler()!);
    await settle();
    expect(view.latestEmojiSlots()).toEqual([
      { slot: "body:0", source: `emoji:${OLD_EMOJI_MXC}` }
    ]);

    // Edit to different text with a replacement spoiler reusing the same custom emoji MXC.
    const replaceCountBeforeSecondEdit = view.replaceRequests.length;
    const secondEdit = spoilerEmojiMessage(TARGET_EVENT, "rev-2", OLD_EMOJI_MXC, {
      isEdited: true
    });
    view.emit({
      kind: "Timeline",
      event: {
        ItemsUpdated: {
          key: KEY,
          generation: 1,
          batch_id: 1,
          diffs: [{ Set: { index: 0, item: secondEdit } }]
        }
      }
    });
    await settle();

    expect(view.bodySpoiler()?.dataset.revealed).toBe("false");
    expect(view.latestEmojiSlots()).toEqual([]);
    for (const batchSlots of view.emojiSlotsSince(replaceCountBeforeSecondEdit)) {
      expect(batchSlots).toEqual([]);
    }

    // Reverting back to rev-1 content must still start hidden with zero emoji demand.
    const replaceCountBeforeRevert = view.replaceRequests.length;
    view.emit({
      kind: "Timeline",
      event: {
        ItemsUpdated: {
          key: KEY,
          generation: 1,
          batch_id: 2,
          diffs: [{ Set: { index: 0, item: firstEdit } }]
        }
      }
    });
    await settle();

    expect(view.bodySpoiler()?.dataset.revealed).toBe("false");
    expect(view.latestEmojiSlots()).toEqual([]);
    for (const batchSlots of view.emojiSlotsSince(replaceCountBeforeRevert)) {
      expect(batchSlots).toEqual([]);
    }
  });

  it("clears revealed spoiler demand when a row leaves the timeline and returns freshly mounted", async () => {
    const initial = spoilerEmojiMessage(TARGET_EVENT, "ephemeral", OLD_EMOJI_MXC);
    const filler = message("$filler:example.invalid", "filler");
    const view = await renderMeasuredTimeline([filler, initial]);

    fireEvent.click(view.bodySpoiler()!);
    await settle();
    expect(view.latestEmojiSlots()).toEqual([
      { slot: "body:0", source: `emoji:${OLD_EMOJI_MXC}` }
    ]);

    // Row leaves the timeline projection.
    view.emit({
      kind: "Timeline",
      event: {
        ItemsUpdated: {
          key: KEY,
          generation: 1,
          batch_id: 1,
          diffs: [{ Remove: { index: 1 } }]
        }
      }
    });
    await settle();
    expect(view.bodySpoiler()).toBeNull();
    expect(view.latestEmojiSlots()).toEqual([]);

    // Row returns: freshly mounted spoiler starts hidden and emits zero demand until revealed.
    const replaceCountBeforeReturn = view.replaceRequests.length;
    view.emit({
      kind: "Timeline",
      event: {
        ItemsUpdated: {
          key: KEY,
          generation: 1,
          batch_id: 2,
          diffs: [{ PushBack: { item: initial } }]
        }
      }
    });
    await settle();

    expect(view.bodySpoiler()?.dataset.revealed).toBe("false");
    expect(view.latestEmojiSlots()).toEqual([]);
    for (const batchSlots of view.emojiSlotsSince(replaceCountBeforeReturn)) {
      expect(batchSlots).toEqual([]);
    }
  });

  it("rescopes quote spoiler reveals when the quoted formatted HTML changes while keeping unrelated body reveals intact", async () => {
    const initial = spoilerEmojiMessage(TARGET_EVENT, "body", OLD_EMOJI_MXC, {
      quoteHtml: `q1 <span data-mx-spoiler><img data-mx-emoticon src="${QUOTE_OLD_EMOJI_MXC}" alt=":qold:"></span>`
    });
    const view = await renderMeasuredTimeline([initial]);

    expect(view.bodySpoiler()?.dataset.revealed).toBe("false");
    expect(view.quoteSpoiler()?.dataset.revealed).toBe("false");
    expect(view.latestEmojiSlots()).toEqual([]);

    // Reveal both body and quote spoilers.
    fireEvent.click(view.bodySpoiler()!);
    fireEvent.click(view.quoteSpoiler()!);
    await settle();
    expect(view.bodySpoiler()?.dataset.revealed).toBe("true");
    expect(view.quoteSpoiler()?.dataset.revealed).toBe("true");
    expect(view.latestEmojiSlots()).toEqual([
      { slot: "body:0", source: `emoji:${OLD_EMOJI_MXC}` },
      { slot: "quote:emoji:0", source: `emoji:${QUOTE_OLD_EMOJI_MXC}` }
    ]);

    // Quoted message is edited to a new spoiler at the same quote node position.
    const updatedQuote = spoilerEmojiMessage(TARGET_EVENT, "body", OLD_EMOJI_MXC, {
      quoteHtml: `q2 <span data-mx-spoiler><img data-mx-emoticon src="${QUOTE_NEW_EMOJI_MXC}" alt=":qnew:"></span>`
    });
    const replaceCountBeforeQuoteEdit = view.replaceRequests.length;
    view.emit({
      kind: "Timeline",
      event: {
        ItemsUpdated: {
          key: KEY,
          generation: 1,
          batch_id: 1,
          diffs: [{ Set: { index: 0, item: updatedQuote } }]
        }
      }
    });
    await settle();

    // Quote spoiler resets to hidden with zero quote emoji demand, while body spoiler stays revealed.
    expect(view.quoteSpoiler()?.dataset.revealed).toBe("false");
    expect(view.bodySpoiler()?.dataset.revealed).toBe("true");
    expect(view.latestEmojiSlots()).toEqual([
      { slot: "body:0", source: `emoji:${OLD_EMOJI_MXC}` }
    ]);
    for (const batchSlots of view.emojiSlotsSince(replaceCountBeforeQuoteEdit)) {
      expect(batchSlots.filter((entry) => entry.slot.startsWith("quote:emoji:"))).toEqual([]);
    }

    // Non-content update (reaction added) keeps revealed body spoiler active.
    view.emit({
      kind: "Timeline",
      event: {
        ItemsUpdated: {
          key: KEY,
          generation: 1,
          batch_id: 2,
          diffs: [
            {
              Set: {
                index: 0,
                item: {
                  ...updatedQuote,
                  formatted: updatedQuote.formatted ? { ...updatedQuote.formatted } : null,
                  reactions: [
                    {
                      key: "👍",
                      count: 1,
                      reacted_by_me: false,
                      my_reaction_event_id: null,
                      sender_preview: []
                    }
                  ]
                }
              }
            }
          ]
        }
      }
    });
    await settle();

    expect(view.bodySpoiler()?.dataset.revealed).toBe("true");
    expect(view.latestEmojiSlots()).toEqual([
      { slot: "body:0", source: `emoji:${OLD_EMOJI_MXC}` }
    ]);
  });
});

describe("#2617 scoped spoiler helpers (collectDisplaySlots / pruneRevealedSpoilers)", () => {
  it("ignores stale bodyScope and quoteScope entries directly in collectDisplaySlots", () => {
    const original = spoilerEmojiMessage(TARGET_EVENT, "v1", OLD_EMOJI_MXC, {
      isEdited: false,
      quoteHtml: `q1 <span data-mx-spoiler><img data-mx-emoticon src="${QUOTE_OLD_EMOJI_MXC}" alt=":q1:"></span>`
    });
    let revealed = recordRevealedSpoiler(
      new Map(),
      TARGET_EVENT,
      "body",
      "formatted:1",
      bodySpoilerRevealScope(original)
    );
    revealed = recordRevealedSpoiler(
      revealed,
      TARGET_EVENT,
      "quote",
      "formatted:quote.1",
      quoteSpoilerRevealScope(original)
    );

    expect(
      collectDisplaySlots([{ item: original }], null, false, {}, null, {
        revealedSpoilersByRow: revealed
      }).map((slot) => `${slot.slot}:${slot.sourceEventId}`)
    ).toEqual([
      `body:0:emoji:${OLD_EMOJI_MXC}`,
      `quote:emoji:0:emoji:${QUOTE_OLD_EMOJI_MXC}`
    ]);

    const editedBoth = spoilerEmojiMessage(TARGET_EVENT, "v2", NEW_EMOJI_MXC, {
      isEdited: true,
      quoteHtml: `q2 <span data-mx-spoiler><img data-mx-emoticon src="${QUOTE_NEW_EMOJI_MXC}" alt=":q2:"></span>`
    });
    expect(
      collectDisplaySlots([{ item: editedBoth }], null, false, {}, null, {
        revealedSpoilersByRow: revealed
      })
    ).toEqual([]);
  });

  it("prunes exited, redacted, and scope-changed rows while preserving unchanged references", () => {
    const item = spoilerEmojiMessage(TARGET_EVENT, "v1", OLD_EMOJI_MXC);
    const revealed = recordRevealedSpoiler(
      new Map(),
      TARGET_EVENT,
      "body",
      "formatted:1",
      bodySpoilerRevealScope(item)
    );

    // Unchanged mounted row -> returns exact same Map reference.
    expect(pruneRevealedSpoilers(revealed, [{ item }])).toBe(revealed);

    // Edited row -> pruned.
    const edited = spoilerEmojiMessage(TARGET_EVENT, "v2", NEW_EMOJI_MXC, { isEdited: true });
    expect(pruneRevealedSpoilers(revealed, [{ item: edited }]).size).toBe(0);

    // Redacted row -> pruned.
    expect(
      pruneRevealedSpoilers(revealed, [{ item: { ...item, is_redacted: true } }]).size
    ).toBe(0);

    // Exited row -> pruned.
    expect(pruneRevealedSpoilers(revealed, []).size).toBe(0);
  });
});
