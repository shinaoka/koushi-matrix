// @vitest-environment jsdom

import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { StrictMode, Suspense, startTransition, useEffect, useState } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";

import {
  focusedTimelineKey,
  roomTimelineKey,
  threadTimelineKey,
  type CoreEventPayload,
  type TimelineGapId
} from "../domain/coreEvents";
import { setActiveLocaleProfile } from "../i18n/messages";
import {
  KEY,
  baseTransport,
  message,
  mockTimelineRects
} from "./timelineViewTestSupport";
import {
  applyTimelineEvent,
  createTimelineStore,
  type TimelineStoreState
} from "../domain/timelineStore";
import { TimelineStoreContext } from "./timelineStoreContext";
import { TimelineView, clearTimelineViewportSessionMemoryForTests } from "./TimelineView";
import type { TimelineContinuityState } from "../domain/types";
import { resetTimelineTransportStats } from "../domain/timelineTransportStats";

afterEach(() => {
  cleanup();
  clearTimelineViewportSessionMemoryForTests();
  setActiveLocaleProfile("en", "none");
  vi.useRealTimers();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

/**
 * Gives every rendered timeline row a deterministic block position based on
 * its presentation order. Unlike `mockTimelineRects`, this intentionally
 * follows DOM reordering so a test can observe the viewport correction that a
 * display-projection transaction must make.
 */
function mockPresentationOrderRects(
  scrollContainerRef: { current: HTMLElement | null },
  options: { rowHeight?: number; viewportHeight?: number } = {}
) {
  const rowHeight = options.rowHeight ?? 100;
  const viewportHeight = options.viewportHeight ?? 200;
  return vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function (
    this: HTMLElement
  ) {
    const testId = this.getAttribute("data-testid");
    if (testId === "timeline-view") {
      return {
        x: 0,
        y: 0,
        top: 0,
        left: 0,
        right: 0,
        width: 0,
        height: viewportHeight,
        bottom: viewportHeight,
        toJSON: () => ({})
      } as DOMRect;
    }

    const row = this.matches("article[data-item-id]")
      ? this
      : this.querySelector<HTMLElement>("article[data-item-id]");
    if (!row) {
      return {
        x: 0,
        y: 0,
        top: 0,
        left: 0,
        right: 0,
        width: 0,
        height: 0,
        bottom: 0,
        toJSON: () => ({})
      } as DOMRect;
    }
    const rows = Array.from(document.querySelectorAll<HTMLElement>("article[data-item-id]"));
    const index = rows.indexOf(row);
    const top = index * rowHeight - (scrollContainerRef.current?.scrollTop ?? 0);
    return {
      x: 0,
      y: top,
      top,
      left: 0,
      right: 0,
      width: 0,
      height: rowHeight,
      bottom: top + rowHeight,
      toJSON: () => ({})
    } as DOMRect;
  });
}

describe("TimelineView", () => {

  it("omits reply in thread from focused presentation while preserving ordinary reply", () => {
    const key = focusedTimelineKey(
      "@alice:example.invalid",
      "!room:example.invalid",
      "$focused:example.invalid"
    );
    const store: TimelineStoreState = applyTimelineEvent(createTimelineStore(), {
      InitialItems: {
        request_id: null,
        key,
        generation: 1,
        items: [message("$focused-reply", "focused reply")]
      }
    });

    render(
      <TimelineStoreContext.Provider value={{ store, setStore: vi.fn() }}>
        <TimelineView
          presentationContext="focused"
          timelineKey={key}
          roomId="!room:example.invalid"
          transport={baseTransport({})}
          onReply={vi.fn()}
          onOpenThread={vi.fn()}
        />
      </TimelineStoreContext.Provider>
    );

    const row = screen.getByText("focused reply").closest("article");
    expect(row).not.toBeNull();
    expect(within(row!).getByRole("button", { name: "Reply to message" })).not.toBeNull();
    expect(within(row!).queryByRole("button", { name: "Reply in thread" })).toBeNull();
  });


  it("offers Reply but not Reply in thread from thread presentation (#1643)", () => {
    const key = threadTimelineKey(
      "@alice:example.invalid",
      "!room:example.invalid",
      "$thread-root:example.invalid"
    );
    const onOpenContextMenu = vi.fn();
    const onReply = vi.fn();
    const store: TimelineStoreState = applyTimelineEvent(createTimelineStore(), {
      InitialItems: {
        request_id: null,
        key,
        generation: 1,
        items: [
          {
            ...message("$thread-reply", "thread reply"),
            thread_root: "$thread-root:example.invalid",
            thread_summary: {
              reply_count: 2,
              latest_event_id: "$thread-latest:example.invalid",
              latest_sender: "@bob:example.invalid",
              latest_sender_label: null,
              latest_body_preview: "Latest",
              latest_timestamp_ms: 1_800_000_000_100
            }
          }
        ]
      }
    });

    render(
      <TimelineStoreContext.Provider value={{ store, setStore: vi.fn() }}>
        <TimelineView
          presentationContext="thread"
          timelineKey={key}
          roomId="!room:example.invalid"
          currentUserId="@alice:example.invalid"
          transport={baseTransport({})}
          onReply={onReply}
          onOpenThread={vi.fn()}
          onOpenContextMenu={onOpenContextMenu}
        />
      </TimelineStoreContext.Provider>
    );

    const row = screen.getByText("thread reply").closest("article");
    expect(row).not.toBeNull();
    // Threads are not nested: no Reply in thread inside the thread pane.
    expect(within(row!).queryByRole("button", { name: "Reply in thread" })).toBeNull();
    fireEvent.click(within(row!).getByRole("button", { name: "Reply to message" }));
    expect(onReply).toHaveBeenCalledWith("!room:example.invalid", "$thread-reply");

    fireEvent.contextMenu(row!);
    expect(onOpenContextMenu).toHaveBeenCalledTimes(1);
    const menuItems = onOpenContextMenu.mock.calls[0][2] as Array<{ id: string }>;
    expect(menuItems.map((item) => item.id)).toContain("replyToMessage");
    expect(menuItems.map((item) => item.id)).not.toContain("openThread");
    // The menu target carries the row's own Reply route, so the shell's
    // "Reply" item reaches the thread composer instead of the main composer.
    const target = onOpenContextMenu.mock.calls[0][1] as { onReply?: () => void };
    onReply.mockClear();
    target.onReply?.();
    expect(onReply).toHaveBeenCalledWith("!room:example.invalid", "$thread-reply");
  });


  it("renders an incoming rich reply quote inside thread presentation", () => {
    const key = threadTimelineKey(
      "@alice:example.invalid",
      "!room:example.invalid",
      "$thread-root:example.invalid"
    );
    const store: TimelineStoreState = applyTimelineEvent(createTimelineStore(), {
      InitialItems: {
        request_id: null,
        key,
        generation: 1,
        items: [
          {
            ...message("$thread-rich-reply", "Rich reply from another client"),
            thread_root: "$thread-root:example.invalid",
            in_reply_to_event_id: "$thread-earlier:example.invalid",
            reply_quote: {
              event_id: "$thread-earlier:example.invalid",
              sender: "@bob:example.invalid",
              sender_label: "Bob",
              body_preview: "Earlier thread event",
              state: "ready"
            }
          }
        ]
      }
    });

    render(
      <TimelineStoreContext.Provider value={{ store, setStore: vi.fn() }}>
        <TimelineView
          presentationContext="thread"
          timelineKey={key}
          roomId="!room:example.invalid"
          transport={baseTransport({})}
          onReply={vi.fn()}
          onOpenThread={vi.fn()}
        />
      </TimelineStoreContext.Provider>
    );

    const row = screen.getByText("Rich reply from another client").closest("article");
    expect(row).not.toBeNull();
    const quote = row!.querySelector<HTMLElement>(".reply-quote");
    expect(quote?.getAttribute("data-reply-state")).toBe("ready");
    expect(quote?.textContent).toContain("Bob");
    expect(quote?.textContent).toContain("Earlier thread event");
  });


  it.each([
    ["loading", "Loading original message…"],
    ["failed", "Couldn't load the original message"]
  ] as const)(
    "renders a %s reply quote as catalog text without an unknown sender",
    (state, text) => {
      const key = threadTimelineKey(
        "@alice:example.invalid",
        "!room:example.invalid",
        "$thread-root:example.invalid"
      );
      const store: TimelineStoreState = applyTimelineEvent(createTimelineStore(), {
        InitialItems: {
          request_id: null,
          key,
          generation: 1,
          items: [
            {
              ...message("$thread-quoted-reply", "Reply to the thread root"),
              thread_root: "$thread-root:example.invalid",
              in_reply_to_event_id: "$thread-root:example.invalid",
              reply_quote: {
                event_id: "$thread-root:example.invalid",
                sender: null,
                sender_label: null,
                body_preview: null,
                state
              }
            }
          ]
        }
      });

      render(
        <TimelineStoreContext.Provider value={{ store, setStore: vi.fn() }}>
          <TimelineView
            presentationContext="thread"
            timelineKey={key}
            roomId="!room:example.invalid"
            transport={baseTransport({})}
            onReply={vi.fn()}
            onOpenThread={vi.fn()}
          />
        </TimelineStoreContext.Provider>
      );

      const row = screen.getByText("Reply to the thread root").closest("article");
      const quote = row!.querySelector<HTMLElement>(".reply-quote");
      expect(quote?.getAttribute("data-reply-state")).toBe(state);
      expect(quote?.querySelector(".reply-quote-sender")).toBeNull();
      expect(quote?.textContent).toBe(text);
    }
  );


  it("covers selected-room persisted gap recovery through live history and room switch", async () => {
    const observeViewport = vi.fn().mockResolvedValue(undefined);
    const gapId = { topology_revision: "14695981039346656037", ordinal: 0 };
    const otherRoomId = "!other-room:example.invalid";
    const otherKey = roomTimelineKey("@alice:example.invalid", otherRoomId);
    const root = message("$persisted-thread-root:example.invalid", "Persisted thread root");
    const reply = {
      ...message("$persisted-thread-reply:example.invalid", "Persisted thread reply"),
      thread_root: "$persisted-thread-root:example.invalid"
    };
    const beforeItem = message("$persisted-before:example.invalid", "Before persisted gap");
    const betweenItem = message(
      "$persisted-between:example.invalid",
      "Between root and gap"
    );
    const liveEvent = message("$persisted-live:example.invalid", "New live event");
    const scrollContainerRef: { current: HTMLElement | null } = { current: null };
    // #1890 item 5: the visible range is the committed height model's, so the
    // layout is the one the model can state — rows stack in order, `before`
    // fills the screen above the reader, and the live row fills it below. Frames
    // are keyed by their row id, which is what the measurement pass reads.
    const persistedGapRowId = "syn:timeline-gap-31-14695981039346656037-0";
    const rectSpy = mockTimelineRects(
      {
        "$persisted-before:example.invalid": { top: 0, height: 380 },
        "$persisted-thread-root:example.invalid": { top: 380, height: 40 },
        "$persisted-between:example.invalid": { top: 420, height: 40 },
        [persistedGapRowId]: { top: 460, height: 40 },
        "$persisted-thread-reply:example.invalid": { top: 460, height: 40 },
        "$persisted-live:example.invalid": { top: 500, height: 500 },
        "$other-room-event:example.invalid": { top: 0, height: 40 }
      },
      { top: 0, height: 500 },
      scrollContainerRef
    );
    const transport = baseTransport({ observeViewport });
    const repairing = {
      kind: "repairing" as const,
      generation: 31,
      gap_count: 1,
      batches_processed: 0,
      minimum_batch_id: null
    };
    let store = applyTimelineEvent(createTimelineStore(), {
      InitialItems: {
        request_id: null,
        key: KEY,
        actor_generation: 0,
        generation: 1,
        items: [beforeItem, root, betweenItem]
      }
    });
    store = applyTimelineEvent(store, {
      GapPositionsUpdated: {
        key: KEY,
        actor_generation: 0,
        generation: 31,
        positions: [{ id: gapId, before_item_index: 3 }]
      }
    });
    const setStore = vi.fn();
    const view = (
      timelineKey: typeof KEY,
      roomId: string,
      continuity: TimelineContinuityState
    ) => (
      <TimelineView
        timelineKey={timelineKey}
        roomId={roomId}
        transport={transport}
        onReply={vi.fn()}
        continuity={continuity}
        timelineStore={store}
        setTimelineStore={setStore}
      />
    );
    const oldRoomGapObservations = () =>
      observeViewport.mock.calls.filter(
        ([roomId, , , visibleGapIds]) =>
          roomId === "!room:example.invalid" &&
          (visibleGapIds as TimelineGapId[]).some(
            (id) =>
              id.topology_revision === gapId.topology_revision && id.ordinal === gapId.ordinal
          )
      );

    try {
      const { rerender } = render(view(KEY, "!room:example.invalid", repairing));
      const timeline = await screen.findByTestId("timeline-view");
      scrollContainerRef.current = timeline;
      Object.defineProperty(timeline, "clientHeight", { value: 500, configurable: true });
      Object.defineProperty(timeline, "scrollHeight", { value: 1_000, configurable: true });
      Object.defineProperty(timeline, "scrollTop", {
        value: 0,
        writable: true,
        configurable: true
      });
      // Mount observations happen before jsdom receives stable dimensions.
      observeViewport.mockClear();
      // This fixture keys the gap row's rect by its synthetic row id; if the
      // id scheme changes, the lookup would silently measure the 72 px estimate
      // instead of the stubbed height, so the id is asserted here.
      expect(
        timeline.querySelector(`[data-frame-item-id="${persistedGapRowId}"]`),
        "the synthetic gap row id in this fixture no longer matches the rendered row"
      ).not.toBeNull();

      fireEvent.wheel(timeline, { deltaY: 1 });
      fireEvent.scroll(timeline);
      await waitFor(() => {
        expect(observeViewport).toHaveBeenCalledWith(
          "!room:example.invalid",
          "$persisted-before:example.invalid",
          "$persisted-between:example.invalid",
          [gapId],
          // The list is as tall as the viewport, so nothing is scrolled and the
          // newest row is out of the band: not at the bottom.
          false,
          // #872: the observation reports how the viewport arrived.
          "user",
          null
        );
      });
      const gap = screen.getByTestId("timeline-gap-row");
      const rootRow = screen.getByText("Persisted thread root").closest<HTMLElement>("article");
      expect(rootRow).not.toBeNull();
      expect(rootRow!.compareDocumentPosition(gap) & Node.DOCUMENT_POSITION_FOLLOWING).not.toBe(0);
      expect(oldRoomGapObservations()).toHaveLength(1);
      fireEvent.scroll(timeline);
      await act(async () => Promise.resolve());
      expect(oldRoomGapObservations()).toHaveLength(1);

      // A refreshed history window starts later. The same gap precedes a real
      // reply whose original post is now outside the window.
      store = applyTimelineEvent(store, {
        ItemsUpdated: {
          key: KEY,
          generation: 1,
          batch_id: 1,
          diffs: [
            {
              Reset: {
                items: [beforeItem, betweenItem, reply]
              }
            }
          ]
        }
      });
      store = applyTimelineEvent(store, {
        GapPositionsUpdated: {
          key: KEY,
          actor_generation: 0,
          generation: 31,
          positions: [{ id: gapId, before_item_index: 2 }]
        }
      });
      rerender(view(KEY, "!room:example.invalid", repairing));
      await waitFor(() => {
        const replyRow = screen.getByText("Persisted thread reply").closest<HTMLElement>("article")!;
        expect(screen.queryByText("Persisted thread root")).toBeNull();
        expect(screen.getByTestId("timeline-gap-row")).toBe(gap);
        expect(gap.compareDocumentPosition(replyRow) & Node.DOCUMENT_POSITION_FOLLOWING).not.toBe(0);
        expect(replyRow.dataset["activityEventId"]).toBe("$persisted-thread-reply:example.invalid");
      });

      store = applyTimelineEvent(store, {
        ItemsUpdated: {
          key: KEY,
          generation: 1,
          batch_id: 6,
          diffs: [{ PushBack: { item: liveEvent } }]
        }
      });
      const repairingAfterBatch = {
        ...repairing,
        batches_processed: 1,
        minimum_batch_id: 6
      };
      rerender(view(KEY, "!room:example.invalid", repairingAfterBatch));
      const liveRow = await screen.findByText("New live event").then((node) =>
        node.closest<HTMLElement>("article")
      );
      expect(liveRow).not.toBeNull();
      expect(gap.compareDocumentPosition(liveRow!) & Node.DOCUMENT_POSITION_FOLLOWING).not.toBe(0);

      timeline.scrollTop = 500;
      fireEvent.wheel(timeline, { deltaY: 1 });
      fireEvent.scroll(timeline);
      const liveObservations = () =>
        observeViewport.mock.calls.filter(
          ([roomId, first, last, visibleGapIds, atBottom]) =>
            roomId === "!room:example.invalid" &&
            first === "$persisted-live:example.invalid" &&
            last === "$persisted-live:example.invalid" &&
            (visibleGapIds as TimelineGapId[]).length === 0 &&
            atBottom === true
        );
      await waitFor(() => expect(liveObservations()).not.toHaveLength(0));
      // #1892: the visible range is read once per frame, not once per scroll
      // event, so the arrival source is whatever the viewport had reached when
      // that frame ran: the reader's own scroll here, and the client's placement
      // in the frame after it. Both are true reports of the same range, and #872's
      // contract for the placement's own source is pinned by its own test
      // ("classifies programmatic scroll writes by reason and suppresses their
      // scroll echo"), so this test does not pin the frame order.
      expect(["user", "programmatic"]).toContain(liveObservations()[0]?.[5]);
      expect(
        new Set(liveObservations().map((call) => JSON.stringify(call))).size,
        "the same viewport observation was sent twice"
      ).toBe(liveObservations().length);
      rerender(view(KEY, "!room:example.invalid", repairingAfterBatch));
      fireEvent.scroll(timeline);
      await act(async () => Promise.resolve());

      rerender(view(KEY, "!room:example.invalid", repairingAfterBatch));
      const gapObservationsBefore = oldRoomGapObservations().length;
      timeline.scrollTop = 0;
      fireEvent.wheel(timeline, { deltaY: -1 });
      fireEvent.scroll(timeline);
      // The scroll produces one more report than the runs before it. The count is
      // not pinned to an absolute number, because a height commit can also change
      // the band and report it, and this fixture reaches the same band twice.
      await waitFor(() =>
        expect(oldRoomGapObservations().length).toBeGreaterThan(gapObservationsBefore)
      );
      expect(screen.getByTestId("timeline-gap-row")).toBe(gap);
      expect(oldRoomGapObservations().at(-1)?.[3]).toEqual([gapId]);
      expect(oldRoomGapObservations().every((call) => call[3].length === 1)).toBe(true);

      store = applyTimelineEvent(store, {
        GapPositionsUpdated: {
          key: KEY,
          actor_generation: 0,
          generation: 32,
          positions: []
        }
      });
      rerender(view(KEY, "!room:example.invalid", repairingAfterBatch));
      await waitFor(() => expect(screen.queryByTestId("timeline-gap-row")).toBeNull());
      // Let the removed gap's height commit reach the model before the band is
      // placed: the scroll below is read against that model.
      await act(async () => {
        await Promise.resolve();
      });
      // Park the band on the reply. The earlier rows end at its top edge.
      timeline.scrollTop = 420;
      fireEvent.scroll(timeline);
      await waitFor(() => {
        expect(observeViewport).toHaveBeenCalledWith(
          "!room:example.invalid",
          "$persisted-thread-reply:example.invalid",
          "$persisted-live:example.invalid",
          [],
          // The live row ends the band, so the viewport reports the bottom.
          true,
          // #872: the observation reports how the viewport arrived.
          "user",
          null
        );
      });

      const oldGapObservationCount = oldRoomGapObservations().length;
      store = applyTimelineEvent(store, {
        InitialItems: {
          request_id: null,
          key: otherKey,
          actor_generation: 10,
          generation: 1,
          items: [message("$other-room-event:example.invalid", "Other room event")]
        }
      });
      store = applyTimelineEvent(store, {
        GapPositionsUpdated: {
          key: KEY,
          actor_generation: 0,
          generation: 33,
          positions: [{ id: gapId, before_item_index: 3 }]
        }
      });
      rerender(
        view(otherKey, otherRoomId, {
          kind: "healthy",
          generation: 1,
          authoritative_start: false
        })
      );
      timeline.scrollTop = 0;
      fireEvent.scroll(timeline);
      await waitFor(() => {
        expect(observeViewport).toHaveBeenCalledWith(
          otherRoomId,
          "$other-room-event:example.invalid",
          "$other-room-event:example.invalid",
          [],
          true,
          // #872: switching rooms placed this viewport, so no reader arrived.
          "programmatic",
          null
        );
      });
      expect(screen.queryByTestId("timeline-gap-row")).toBeNull();
      expect(oldRoomGapObservations()).toHaveLength(oldGapObservationCount);
    } finally {
      rectSpy.mockRestore();
    }
  });


  it("emits safe timestamped timeline event diagnostics for thread timelines", async () => {
    let emit: (payload: CoreEventPayload) => void = () => undefined;
    const onDiagnosticLogEntry = vi.fn();
    const threadKey = threadTimelineKey(
      "@alice:example.invalid",
      "!room:example.invalid",
      "$root:example.invalid"
    );
    const transport = baseTransport({
      listenCoreEvents(nextListener) {
        emit = nextListener;
        return () => undefined;
      }
    });

    render(
      <TimelineView
        timelineKey={threadKey}
        roomId="!room:example.invalid"
        transport={transport}
        onReply={vi.fn()}
        onDiagnosticLogEntry={onDiagnosticLogEntry}
      />
    );

    emit({
      kind: "Timeline",
      event: {
        InitialItems: {
          request_id: null,
          key: threadKey,
          generation: 3,
          items: [message("$root:example.invalid", "Thread root")]
        }
      }
    });
    emit({
      kind: "Timeline",
      event: {
        PaginationStateChanged: {
          request_id: null,
          key: threadKey,
          direction: "Backward",
          state: "EndReached"
        }
      }
    });

    await waitFor(() => {
      expect(onDiagnosticLogEntry).toHaveBeenCalledWith(
        expect.objectContaining({
          source: "timeline.event",
          message: "kind=thread initial items=1 generation=3"
        })
      );
      expect(onDiagnosticLogEntry).toHaveBeenCalledWith(
        expect.objectContaining({
          source: "timeline.event",
          message: "kind=thread pagination direction=Backward state=EndReached"
        })
      );
    });
    expect(onDiagnosticLogEntry.mock.calls.map(([entry]) => entry.message).join("\n")).not.toContain(
      "$root"
    );
  });


  it("emits privacy-safe focused store lookup and event-key mismatch diagnostics", async () => {
    resetTimelineTransportStats();
    let emit: (payload: CoreEventPayload) => void = () => undefined;
    const onDiagnosticLogEntry = vi.fn();
    const focusedKey = focusedTimelineKey(
      "@alice:example.invalid",
      "!room:example.invalid",
      "$target:example.invalid"
    );
    const otherKey = focusedTimelineKey(
      "@alice:example.invalid",
      "!room:example.invalid",
      "$other:example.invalid"
    );
    const transport = baseTransport({
      listenCoreEvents(nextListener) {
        emit = nextListener;
        return () => undefined;
      }
    });

    render(
      <TimelineView
        timelineKey={focusedKey}
        roomId="!room:example.invalid"
        transport={transport}
        onReply={vi.fn()}
        onDiagnosticLogEntry={onDiagnosticLogEntry}
        timelineStore={createTimelineStore()}
      />
    );

    await waitFor(() => {
      expect(onDiagnosticLogEntry).toHaveBeenCalledWith(
        expect.objectContaining({
          source: "timeline.store",
          message: expect.stringContaining(
            "stage=lookup kind=focused"
          ) as unknown as string
        })
      );
    });

    emit({
      kind: "Timeline",
      event: {
        InitialItems: {
          request_id: { connection_id: 9, sequence: 1 },
          key: otherKey,
          actor_generation: 1,
          generation: 1,
          items: []
        }
      }
    });

    await waitFor(() => {
      expect(onDiagnosticLogEntry).toHaveBeenCalledWith(
        expect.objectContaining({
          source: "timeline.key",
          message: expect.stringContaining(
            "stage=event_dropped_summary current_kind=focused event_kind=focused"
          ) as unknown as string
        })
      );
    });
    const diagnostics = onDiagnosticLogEntry.mock.calls
      .map(([entry]) => `${entry.source} ${entry.message}`)
      .join("\n");
    expect(diagnostics).toContain("account_match=true");
    expect(diagnostics).toContain("room_match=true");
    expect(diagnostics).not.toContain("@alice:example.invalid");
    expect(diagnostics).not.toContain("!room:example.invalid");
    expect(diagnostics).not.toContain("$target:example.invalid");
    expect(diagnostics).not.toContain("$other:example.invalid");
  });


  it("centers the focused target instead of restoring the focused window to live edge", async () => {
    const originalScrollIntoView = Element.prototype.scrollIntoView;
    const scrollIntoView = vi.fn();
    Element.prototype.scrollIntoView = scrollIntoView;
    try {
      let emit: (payload: CoreEventPayload) => void = () => undefined;
      const onDiagnosticLogEntry = vi.fn();
      const focusedKey = focusedTimelineKey(
        "@alice:example.invalid",
        "!room:example.invalid",
        "$focused-target:example.invalid"
      );
      const transport = baseTransport({
        listenCoreEvents(nextListener) {
          emit = nextListener;
          return () => undefined;
        }
      });

      render(
        <TimelineView
          timelineKey={focusedKey}
          roomId="!room:example.invalid"
          transport={transport}
          onReply={vi.fn()}
          onDiagnosticLogEntry={onDiagnosticLogEntry}
        />
      );

      const timeline = screen.getByTestId("timeline-view");
      Object.defineProperty(timeline, "clientHeight", { value: 400, configurable: true });
      Object.defineProperty(timeline, "scrollHeight", { value: 1_800, configurable: true });
      Object.defineProperty(timeline, "scrollTop", {
        value: 0,
        writable: true,
        configurable: true
      });

      act(() => {
        emit({
          kind: "Timeline",
          event: {
            InitialItems: {
              request_id: null,
              key: focusedKey,
              generation: 1,
              items: [
                message("$focused-older:example.invalid", "Older"),
                message("$focused-target:example.invalid", "Target"),
                message("$focused-newer:example.invalid", "Newer")
              ]
            }
          }
        });
      });

      await waitFor(() => expect(scrollIntoView).toHaveBeenCalledTimes(1));
      const targetRow = scrollIntoView.mock.instances[0] as HTMLElement | undefined;
      expect(targetRow?.getAttribute("data-activity-event-id")).toBe(
        "$focused-target:example.invalid"
      );
      expect(onDiagnosticLogEntry).toHaveBeenCalledWith(
        expect.objectContaining({
          source: "timeline.scroll",
          message: "stage=focused_target_restore path=dom target_present=true"
        })
      );
      expect(
        onDiagnosticLogEntry.mock.calls.some(
          ([entry]) =>
            entry.source === "timeline.scroll" &&
            entry.message.includes("stage=room_reentry_restore") &&
            entry.message.includes("path=live_edge")
        )
      ).toBe(false);
    } finally {
      Element.prototype.scrollIntoView = originalScrollIntoView;
    }
  });


  it("records a deduplicated committed thread projection", async () => {
    const onDiagnosticLogEntry = vi.fn();
    const threadKey = threadTimelineKey(
      "@alice:example.invalid",
      "!room:example.invalid",
      "$root:example.invalid"
    );
    let store = applyTimelineEvent(createTimelineStore(), {
      InitialItems: {
        request_id: null,
        key: threadKey,
        actor_generation: 5,
        generation: 3,
        items: [message("$root:example.invalid", "Thread root")]
      }
    });
    store = applyTimelineEvent(store, {
      ItemsUpdated: {
        key: threadKey,
        generation: 3,
        batch_id: 7,
        diffs: [{ PushBack: { item: message("$reply:example.invalid", "Reply") } }]
      }
    });

    const view = (
      <TimelineView
        timelineKey={threadKey}
        roomId="!room:example.invalid"
        transport={baseTransport({})}
        onReply={vi.fn()}
        onDiagnosticLogEntry={onDiagnosticLogEntry}
        timelineStore={store}
      />
    );
    const { rerender } = render(view);

    await waitFor(() => {
      expect(onDiagnosticLogEntry).toHaveBeenCalledWith(
        expect.objectContaining({
          source: "thread.timeline",
          message: "stage=committed actor=5 generation=3 batch=7 items=2"
        })
      );
    });
    rerender(view);
    expect(
      onDiagnosticLogEntry.mock.calls.filter(
        ([entry]) =>
          entry.source === "thread.timeline" &&
          entry.message === "stage=committed actor=5 generation=3 batch=7 items=2"
      )
    ).toHaveLength(1);
  });


  it("may request renderer auto-load after Core confirms an authoritative empty thread", async () => {
    let emit: (payload: CoreEventPayload) => void = () => undefined;
    const threadKey = threadTimelineKey(
      "@alice:example.invalid",
      "!room:example.invalid",
      "$root:example.invalid"
    );
    const paginateBackwards = vi.fn(async () => undefined);
    const transport = baseTransport({
      listenCoreEvents(nextListener) {
        emit = nextListener;
        return () => undefined;
      },
      paginateBackwards
    });

    render(
      <TimelineView
        timelineKey={threadKey}
        roomId="!room:example.invalid"
        transport={transport}
        onReply={vi.fn()}
      />
    );
    const timeline = screen.getByTestId("timeline-view");
    Object.defineProperty(timeline, "clientHeight", {
      value: 600,
      configurable: true
    });
    Object.defineProperty(timeline, "scrollHeight", {
      value: 0,
      configurable: true
    });

    act(() => {
      emit({
        kind: "Timeline",
        event: {
          InitialItems: {
            request_id: null,
            key: threadKey,
            generation: 0,
            items: []
          }
        }
      });
    });

    await waitFor(() => {
      expect(paginateBackwards).toHaveBeenCalledWith(threadKey);
    });
    expect(paginateBackwards).toHaveBeenCalledTimes(1);
  });


  it("keeps a new-thread draft out of backfill and hides stale pagination state", async () => {
    const threadKey = threadTimelineKey(
      "@alice:example.invalid",
      "!room:example.invalid",
      "$root:example.invalid"
    );
    let emit: (payload: CoreEventPayload) => void = () => undefined;
    const paginateBackwards = vi.fn(async () => undefined);
    const transport = baseTransport({
      listenCoreEvents(nextListener) {
        emit = nextListener;
        return () => undefined;
      },
      paginateBackwards
    });

    render(
      <TimelineView
        timelineKey={threadKey}
        roomId="!room:example.invalid"
        transport={transport}
        automaticBackfillEligible={false}
        onReply={vi.fn()}
      />
    );

    expect(paginateBackwards).not.toHaveBeenCalled();

    emit({
      kind: "Timeline",
      event: {
        InitialItems: {
          request_id: null,
          key: threadKey,
          generation: 1,
          items: []
        }
      }
    });

    act(() => {
      emit({
        kind: "Timeline",
        event: {
          PaginationStateChanged: {
            request_id: null,
            key: threadKey,
            direction: "Backward",
            state: "Paginating"
          }
        }
      });
      emit({
        kind: "Timeline",
        event: {
          PaginationStateChanged: {
            request_id: null,
            key: threadKey,
            direction: "Backward",
            state: "Idle"
          }
        }
      });
      emit({
        kind: "Timeline",
        event: {
          GapPositionsUpdated: {
            key: threadKey,
            actor_generation: 1,
            generation: 2,
            positions: []
          }
        }
      });
      emit({
        kind: "Timeline",
        event: {
          GapRepairReleased: {
            key: threadKey,
            actor_generation: 1,
            generation: 3
          }
        }
      });
    });

    await act(async () => Promise.resolve());
    expect(paginateBackwards).not.toHaveBeenCalled();
    expect(screen.queryByTestId("timeline-spinner")).toBeNull();
  });


  it("keeps a committed projection compensation when StrictMode abandons a later render", async () => {
    let emit: (payload: CoreEventPayload) => void = () => undefined;
    let controls: {
      setShouldSuspend: (shouldSuspend: boolean) => void;
      refresh: () => void;
    } | null = null;
    const suspended = new Promise<never>(() => undefined);
    const scrollContainerRef: { current: HTMLElement | null } = { current: null };
    const rectMock = mockPresentationOrderRects(scrollContainerRef);
    const root = message("$thread-root:example.invalid", "Thread root");
    const reply = {
      ...message("$latest-thread-reply:example.invalid", "Thread reply"),
      thread_root: "$thread-root:example.invalid"
    };
    const beforeItem = message("$before:example.invalid", "Before");
    const betweenItem = message("$between:example.invalid", "Between");
    const afterItem = message("$after:example.invalid", "After");
    const transport = baseTransport({
      listenCoreEvents(nextListener) {
        emit = nextListener;
        return () => undefined;
      }
    });
    function SuspendsAfterTimeline({ shouldSuspend }: { shouldSuspend: boolean }) {
      if (shouldSuspend) {
        throw suspended;
      }
      return null;
    }
    function Harness() {
      const [shouldSuspend, setShouldSuspend] = useState(false);
      const [, setVersion] = useState(0);
      useEffect(() => {
        controls = {
          setShouldSuspend,
          refresh: () => setVersion((current) => current + 1)
        };
      });
      return (
        <Suspense fallback={null}>
          <TimelineView
            timelineKey={KEY}
            roomId="!room:example.invalid"
            transport={transport}
            onReply={vi.fn()}
          />
          <SuspendsAfterTimeline shouldSuspend={shouldSuspend} />
        </Suspense>
      );
    }

    render(
      <StrictMode>
        <Harness />
      </StrictMode>
    );
    await waitFor(() => expect(controls).not.toBeNull());
    const timeline = await screen.findByTestId("timeline-view");
    scrollContainerRef.current = timeline;
    Object.defineProperty(timeline, "clientHeight", { value: 200, configurable: true });
    Object.defineProperty(timeline, "scrollHeight", { value: 1_000, configurable: true });
    Object.defineProperty(timeline, "scrollTop", {
      value: 0,
      writable: true,
      configurable: true
    });
    act(() => {
      emit({
        kind: "Timeline",
        event: {
          InitialItems: {
            request_id: null,
            key: KEY,
            generation: 1,
            items: [beforeItem, root, betweenItem, afterItem]
          }
        }
      });
    });

    timeline.scrollTop = 800;
    timeline.scrollTop = 190;
    fireEvent.wheel(timeline, { deltaY: -1 });

    vi.useFakeTimers();
    const frames = new Map<number, FrameRequestCallback>();
    let nextFrameId = 0;
    vi.spyOn(window, "requestAnimationFrame").mockImplementation((callback) => {
      nextFrameId += 1;
      frames.set(nextFrameId, callback);
      return nextFrameId;
    });
    vi.spyOn(window, "cancelAnimationFrame").mockImplementation((frameId) => {
      frames.delete(frameId);
    });

    // B commits the refreshed window and queues its scroll correction. C starts afterwards, but
    // suspends before it can commit; B remains the visible projection.
    act(() => {
      emit({
        kind: "Timeline",
        event: {
          ItemsUpdated: {
            key: KEY,
            generation: 1,
            batch_id: 1,
            diffs: [
              {
                Reset: {
                  items: [beforeItem, betweenItem, reply, afterItem]
                }
              }
            ]
          }
        }
      });
    });
    expect(
      document
        .querySelector('[data-content-event-id="$latest-thread-reply:example.invalid"]')
        ?.getAttribute("data-activity-event-id")
    ).toBe("$latest-thread-reply:example.invalid");
    act(() => {
      startTransition(() => {
        controls!.setShouldSuspend(true);
      });
    });
    expect(
      document
        .querySelector('[data-content-event-id="$latest-thread-reply:example.invalid"]')
        ?.getAttribute("data-activity-event-id")
    ).toBe("$latest-thread-reply:example.invalid");

    act(() => {
      const queued = [...frames.values()];
      frames.clear();
      for (const callback of queued) {
        callback(0);
      }
    });

    expect(timeline.scrollTop).toBe(90);
    rectMock.mockRestore();
  });


  it("does not overwrite a user scroll that happens after projection compensation is queued", async () => {
    let emit: (payload: CoreEventPayload) => void = () => undefined;
    const onScrollDiagnosticsChange = vi.fn();
    const scrollContainerRef: { current: HTMLElement | null } = { current: null };
    const rectMock = mockPresentationOrderRects(scrollContainerRef);
    const root = message("$thread-root:example.invalid", "Thread root");
    const reply = {
      ...message("$latest-thread-reply:example.invalid", "Thread reply"),
      thread_root: "$thread-root:example.invalid"
    };
    const beforeItem = message("$before:example.invalid", "Before");
    const betweenItem = message("$between:example.invalid", "Between");
    const afterItem = message("$after:example.invalid", "After");
    const transport = baseTransport({
      listenCoreEvents(nextListener) {
        emit = nextListener;
        return () => undefined;
      }
    });
    const renderView = () => (
      <TimelineView
        timelineKey={KEY}
        roomId="!room:example.invalid"
        transport={transport}
        onReply={vi.fn()}
        onScrollDiagnosticsChange={onScrollDiagnosticsChange}
      />
    );
    render(renderView());

    act(() => {
      emit({
        kind: "Timeline",
        event: {
          InitialItems: {
            request_id: null,
            key: KEY,
            generation: 1,
            items: [beforeItem, root, betweenItem, afterItem]
          }
        }
      });
    });

    await screen.findByText("Between");
    const timeline = screen.getByTestId("timeline-view");
    scrollContainerRef.current = timeline;
    Object.defineProperty(timeline, "clientHeight", { value: 200, configurable: true });
    Object.defineProperty(timeline, "scrollHeight", { value: 1_000, configurable: true });
    Object.defineProperty(timeline, "scrollTop", {
      value: 800,
      writable: true,
      configurable: true
    });
    timeline.scrollTop = 190;
    fireEvent.wheel(timeline, { deltaY: -1 });

    vi.useFakeTimers();
    const frames = new Map<number, FrameRequestCallback>();
    let nextFrameId = 0;
    vi.spyOn(window, "requestAnimationFrame").mockImplementation((callback) => {
      nextFrameId += 1;
      frames.set(nextFrameId, callback);
      return nextFrameId;
    });
    vi.spyOn(window, "cancelAnimationFrame").mockImplementation((frameId) => {
      frames.delete(frameId);
    });
    // The refreshed window drops a row above the reader and queues a scroll correction.
    act(() => {
      emit({
        kind: "Timeline",
        event: {
          ItemsUpdated: {
            key: KEY,
            generation: 1,
            batch_id: 1,
            diffs: [
              {
                Reset: {
                  items: [beforeItem, betweenItem, reply, afterItem]
                }
              }
            ]
          }
        }
      });
    });

    // A real user scroll takes ownership while the projection's frame is held.
    timeline.scrollTop = 250;
    fireEvent.wheel(timeline, { deltaY: -1 });
    fireEvent.scroll(timeline);
    act(() => {
      const queued = [...frames.values()];
      frames.clear();
      for (const callback of queued) {
        callback(0);
      }
    });

    expect(timeline.scrollTop).toBe(250);
    expect(
      onScrollDiagnosticsChange.mock.calls.some(
        ([diagnostics]) => diagnostics.scrollWrites.projectionCompensation > 0
      )
    ).toBe(false);
    rectMock.mockRestore();
  });


  it("does not apply queued projection compensation after a jump takes viewport ownership", async () => {
    let emit: (payload: CoreEventPayload) => void = () => undefined;
    let jumpToLatest: (() => void) | null = null;
    const onScrollDiagnosticsChange = vi.fn();
    const scrollContainerRef: { current: HTMLElement | null } = { current: null };
    const rectMock = mockPresentationOrderRects(scrollContainerRef);
    const root = message("$thread-root:example.invalid", "Thread root");
    const reply = {
      ...message("$latest-thread-reply:example.invalid", "Thread reply"),
      thread_root: "$thread-root:example.invalid"
    };
    const beforeItem = message("$before:example.invalid", "Before");
    const betweenItem = message("$between:example.invalid", "Between");
    const afterItem = message("$after:example.invalid", "After");
    const transport = baseTransport({
      listenCoreEvents(nextListener) {
        emit = nextListener;
        return () => undefined;
      }
    });
    const renderView = () => (
      <TimelineView
        timelineKey={KEY}
        roomId="!room:example.invalid"
        transport={transport}
        onReply={vi.fn()}
        onRegisterJumpToLatest={(handler) => {
          jumpToLatest = handler;
        }}
        onScrollDiagnosticsChange={onScrollDiagnosticsChange}
      />
    );
    render(renderView());

    act(() => {
      emit({
        kind: "Timeline",
        event: {
          InitialItems: {
            request_id: null,
            key: KEY,
            generation: 1,
            items: [beforeItem, root, betweenItem, afterItem]
          }
        }
      });
    });

    await screen.findByText("Between");
    const timeline = screen.getByTestId("timeline-view");
    scrollContainerRef.current = timeline;
    Object.defineProperty(timeline, "clientHeight", { value: 200, configurable: true });
    Object.defineProperty(timeline, "scrollHeight", { value: 1_000, configurable: true });
    Object.defineProperty(timeline, "scrollTop", {
      value: 800,
      writable: true,
      configurable: true
    });
    timeline.scrollTop = 190;
    fireEvent.wheel(timeline, { deltaY: -1 });

    vi.useFakeTimers();
    const frames = new Map<number, FrameRequestCallback>();
    let nextFrameId = 0;
    vi.spyOn(window, "requestAnimationFrame").mockImplementation((callback) => {
      nextFrameId += 1;
      frames.set(nextFrameId, callback);
      return nextFrameId;
    });
    vi.spyOn(window, "cancelAnimationFrame").mockImplementation((frameId) => {
      frames.delete(frameId);
    });
    // The refreshed window drops a row above the reader and queues a scroll correction.
    act(() => {
      emit({
        kind: "Timeline",
        event: {
          ItemsUpdated: {
            key: KEY,
            generation: 1,
            batch_id: 1,
            diffs: [
              {
                Reset: {
                  items: [beforeItem, betweenItem, reply, afterItem]
                }
              }
            ]
          }
        }
      });
    });

    act(() => {
      jumpToLatest?.();
    });
    expect(timeline.scrollTop).toBe(800);
    act(() => {
      const queued = [...frames.values()];
      frames.clear();
      for (const callback of queued) {
        callback(0);
      }
    });

    expect(timeline.scrollTop).toBe(800);
    expect(
      onScrollDiagnosticsChange.mock.calls.some(
        ([diagnostics]) => diagnostics.scrollWrites.projectionCompensation > 0
      )
    ).toBe(false);
    rectMock.mockRestore();
  });


  it("keeps thread pane rows in their delivered order", async () => {
    const threadKey = threadTimelineKey(
      "@alice:example.invalid",
      "!room:example.invalid",
      "$thread-root:example.invalid"
    );
    let emit: (payload: CoreEventPayload) => void = () => undefined;
    const root = {
      ...message("$thread-root:example.invalid", "Thread root"),
      thread_summary: {
        reply_count: 1,
        latest_event_id: "$latest-thread-reply:example.invalid",
        latest_sender: "@bob:example.invalid",
        latest_sender_label: null,
        latest_body_preview: "Latest reply",
        latest_timestamp_ms: 1_800_000_001_000
      }
    };
    const latestReply = {
      ...message("$latest-thread-reply:example.invalid", "Thread reply"),
      thread_root: "$thread-root:example.invalid"
    };
    const transport = baseTransport({
      listenCoreEvents(nextListener) {
        emit = nextListener;
        return () => undefined;
      }
    });

    render(
      <TimelineView
        presentationContext="thread"
        timelineKey={threadKey}
        roomId="!room:example.invalid"
        transport={transport}
        onReply={vi.fn()}
      />
    );

    act(() => {
      emit({
        kind: "Timeline",
        event: {
          InitialItems: {
            request_id: null,
            key: threadKey,
            generation: 1,
            items: [root, latestReply]
          }
        }
      });
    });

    await screen.findByText("Thread reply");
    expect(
      Array.from(document.querySelectorAll("article[data-row-id]")).map((row) =>
        row.getAttribute("data-content-event-id")
      )
    ).toEqual(["$thread-root:example.invalid", "$latest-thread-reply:example.invalid"]);
  });


  it("formats Japanese thread summary count once in visible and accessible text", async () => {
    setActiveLocaleProfile("ja", "none");
    let emit: (payload: CoreEventPayload) => void = () => undefined;
    const root = {
      ...message("$japanese-thread-root:example.invalid", "Thread root"),
      thread_summary: {
        reply_count: 1,
        latest_event_id: "$japanese-thread-reply:example.invalid",
        latest_sender: "@bob:example.invalid",
        latest_sender_label: "Bob",
        latest_body_preview: "Latest reply",
        latest_timestamp_ms: 1_800_000_000_500
      }
    };
    const transport = baseTransport({
      listenCoreEvents(nextListener) {
        emit = nextListener;
        return () => undefined;
      }
    });

    render(
      <TimelineView
        timelineKey={KEY}
        roomId="!room:example.invalid"
        transport={transport}
        onReply={vi.fn()}
      />
    );
    act(() => {
      emit({
        kind: "Timeline",
        event: {
          InitialItems: { request_id: null, key: KEY, generation: 1, items: [root] }
        }
      });
    });

    const row = await screen.findByText("Thread root").then((node) =>
      node.closest<HTMLElement>("article")
    );
    const chip = within(row!).getByRole("button", { name: /スレッドを開く/ });
    expect(chip.textContent).toContain("返信 1 件 · Bob: Latest reply");
    expect(chip.textContent).not.toContain("件件");
    // #1378: the visible text keeps the name and the preview in their own
    // `dir="auto"` elements, and the accessible name isolates the same two values
    // with FSI…PDI instead, so `aria-label` carries the invisible U+2068/U+2069.
    expect(chip.querySelector('span[dir="auto"]')?.textContent).toBe("Bob");
    expect(chip.getAttribute("aria-label")).toContain(
      "返信 1 件 · \u2068Bob\u2069: \u2068Latest reply\u2069"
    );
  });

  it("shows the SDK-confirmed per-root unread count even while the pane tracks a server notification", async () => {
    let emit: (payload: CoreEventPayload) => void = () => undefined;
    const onOpenThread = vi.fn();
    const transport = baseTransport({
      listenCoreEvents(nextListener) {
        emit = nextListener;
        return () => undefined;
      }
    });
    const root = {
      ...message("$thread-root:example.invalid", "Thread root"),
      thread_summary: {
        reply_count: 4,
        unread_count: 2,
        latest_event_id: "$latest-thread-reply:example.invalid",
        latest_sender: "@bob:example.invalid",
        latest_sender_label: "Bob",
        latest_body_preview: "latest reply",
        latest_timestamp_ms: 1_800_000_000_500
      }
    };

    render(
      <TimelineView
        timelineKey={KEY}
        roomId="!room:example.invalid"
        transport={transport}
        onReply={vi.fn()}
        onOpenThread={onOpenThread}
        threadAttention={{
          rootEventId: "$thread-root:example.invalid",
          notificationCount: 3,
          highlightCount: 0,
          liveEventMarkerCount: 0
        }}
      />
    );

    act(() => {
      emit({
        kind: "Timeline",
        event: {
          InitialItems: {
            request_id: null,
            key: KEY,
            generation: 1,
            items: [
              message("$before:example.invalid", "Before"),
              root,
              message("$after:example.invalid", "After")
            ]
          }
        }
      });
    });

    const notifications = await screen.findByRole("button", {
      name: /Thread unread · 2/
    });
    expect(notifications.closest("[data-event-id]")?.getAttribute("data-event-id")).toBe(
      "$thread-root:example.invalid"
    );
    const eventOrder = Array.from(document.querySelectorAll("article[data-event-id]")).map(
      (row) => row.getAttribute("data-event-id")
    );
    expect(eventOrder).toEqual([
      "$before:example.invalid",
      "$thread-root:example.invalid",
      "$after:example.invalid"
    ]);

    fireEvent.click(notifications);
    expect(onOpenThread).toHaveBeenCalledWith(
      "!room:example.invalid",
      "$thread-root:example.invalid",
      "existingThread"
    );
  });


  it("does not show a thread notification badge when notification count is zero", async () => {
    let emit: (payload: CoreEventPayload) => void = () => undefined;
    const root = {
      ...message("$quiet-thread-root:example.invalid", "Quiet thread root"),
      thread_summary: {
        reply_count: 4,
        latest_event_id: "$quiet-thread-reply:example.invalid",
        latest_sender: "@bob:example.invalid",
        latest_sender_label: "Bob",
        latest_body_preview: "latest reply",
        latest_timestamp_ms: 1_800_000_000_500
      }
    };
    const transport = baseTransport({
      listenCoreEvents(nextListener) {
        emit = nextListener;
        return () => undefined;
      }
    });

    render(
      <TimelineView
        timelineKey={KEY}
        roomId="!room:example.invalid"
        transport={transport}
        onReply={vi.fn()}
        threadAttention={{
          rootEventId: "$quiet-thread-root:example.invalid",
          notificationCount: 0,
          highlightCount: 4,
          liveEventMarkerCount: 2
        }}
      />
    );

    act(() => {
      emit({
        kind: "Timeline",
        event: {
          InitialItems: {
            request_id: null,
            key: KEY,
            generation: 1,
            items: [root]
          }
        }
      });
    });

    const row = await screen.findByText("Quiet thread root").then((node) =>
      node.closest<HTMLElement>("article")
    );
    expect(row).not.toBeNull();
    expect(
      within(row!).queryByRole("button", { name: /Thread unread|View new replies/ })
    ).toBeNull();
    expect(within(row!).getByRole("button", { name: /Open thread/ })).toBeTruthy();
  });


});
