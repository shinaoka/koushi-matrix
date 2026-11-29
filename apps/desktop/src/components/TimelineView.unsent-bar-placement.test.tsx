// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import type { CoreEventPayload, TimelineItem, TimelineItemId } from "../domain/coreEvents";
import { KEY, baseTransport, message, navigationSnapshot } from "./timelineViewTestSupport";
import { setActiveLocaleProfile, t } from "../i18n/messages";
import { TimelineView, clearTimelineViewportSessionMemoryForTests } from "./TimelineView";

const OWN = "@alice:example.invalid";

afterEach(() => {
  cleanup();
  clearTimelineViewportSessionMemoryForTests();
  setActiveLocaleProfile("en", "none");
});

// #2136: the bar acts on every unsent message, so it must not live in the
// scroll content, where it scrolls away with the history.
it("renders the unsent bar outside the timeline's scroll content", async () => {
  let emit: (payload: CoreEventPayload) => void = () => undefined;
  const transport = baseTransport({
    listenCoreEvents(listener) {
      emit = listener;
      return () => undefined;
    }
  });
  render(
    <TimelineView timelineKey={KEY} roomId="!room:example.invalid" transport={transport} currentUserId={OWN} onReply={vi.fn()} />
  );
  const scroller = await screen.findByTestId("timeline-view");
  const failed: TimelineItem = {
    ...message("$echo:example.invalid", "Failed"),
    id: { Transaction: { transaction_id: "1" } } as TimelineItemId,
    sender: OWN,
    send_state: { kind: "notSent", reason: "recoverable" }
  };
  act(() =>
    emit({
      kind: "Timeline",
      event: { InitialItems: { request_id: null, key: KEY, generation: 1, items: [failed] } } as never
    })
  );
  act(() =>
    emit({
      kind: "Timeline",
      event: { NavigationUpdated: { key: KEY, snapshot: navigationSnapshot({ not_sent_transaction_ids: ["1"] }) } } as never
    })
  );
  const bar = await screen.findByTestId("timeline-send-bar");
  expect(scroller.contains(bar)).toBe(false);
});

// #2181: the bar follows the room's send state, not the loaded slice of
// history. The failed row is outside the bounded window (absent from `items`),
// yet the room still reports it, so the bar and both aggregate actions stay.
it("keeps the unsent bar and its actions when the failed row is not loaded", async () => {
  let emit: (payload: CoreEventPayload) => void = () => undefined;
  const retrySend = vi.fn(async () => undefined);
  const cancelSend = vi.fn(async () => undefined);
  const transport = baseTransport({
    retrySend,
    cancelSend,
    listenCoreEvents(listener) {
      emit = listener;
      return () => undefined;
    }
  });
  render(
    <TimelineView timelineKey={KEY} roomId="!room:example.invalid" transport={transport} currentUserId={OWN} onReply={vi.fn()} />
  );
  await screen.findByTestId("timeline-view");
  act(() => {
    emit({
      kind: "Timeline",
      event: { InitialItems: { request_id: null, key: KEY, generation: 1, items: [message("$loaded:example.invalid", "Loaded")] } } as never
    });
    emit({
      kind: "Timeline",
      event: { NavigationUpdated: { key: KEY, snapshot: navigationSnapshot({ not_sent_transaction_ids: ["evicted-1"] }) } } as never
    });
  });
  expect(await screen.findByTestId("timeline-send-bar")).not.toBeNull();
  fireEvent.click(screen.getByRole("button", { name: t("timeline.resendAll") }));
  expect(retrySend).toHaveBeenCalledWith("!room:example.invalid", "evicted-1");
  fireEvent.click(screen.getByRole("button", { name: t("timeline.cancelAll") }));
  expect(cancelSend).toHaveBeenCalledWith("!room:example.invalid", "evicted-1");
});
