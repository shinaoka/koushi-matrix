// @vitest-environment jsdom
import { act, cleanup, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import type {
  CoreEventPayload,
  TimelineItem,
  TimelineItemId,
  TimelinePendingSendTransaction
} from "../domain/coreEvents";
import { KEY, baseTransport, message, navigationSnapshot } from "./timelineViewTestSupport";
import { setActiveLocaleProfile, t } from "../i18n/messages";
import { TimelineView, clearTimelineViewportSessionMemoryForTests } from "./TimelineView";

const OWN = "@alice:example.invalid";
const ROOM_ID = "!room:example.invalid";
const TRANSACTION_ID = "failed-txn";

afterEach(() => {
  cleanup();
  clearTimelineViewportSessionMemoryForTests();
  setActiveLocaleProfile("en", "none");
});

function failedRow(): TimelineItem {
  return {
    ...message("$echo:example.invalid", "Failed"),
    id: { Transaction: { transaction_id: TRANSACTION_ID } } as TimelineItemId,
    sender: OWN,
    send_state: { kind: "notSent", reason: "recoverable" }
  };
}

function initial(items: TimelineItem[]): CoreEventPayload {
  return {
    kind: "Timeline",
    event: { InitialItems: { request_id: null, key: KEY, generation: 1, items } } as never
  };
}

/**
 * Core's room-wide unsent list, independent of the bounded display window. The
 * renderer must take the bar from this, not from the rows it happens to hold.
 */
function navigation(transactions: TimelinePendingSendTransaction[]): CoreEventPayload {
  return {
    kind: "Timeline",
    event: {
      NavigationUpdated: {
        key: KEY,
        snapshot: navigationSnapshot({
          pending_send_transactions: transactions
        })
      }
    }
  };
}

it("keeps the unsent bar when the failed transaction leaves the bounded window (#2181)", async () => {
  let emit: (payload: CoreEventPayload) => void = () => undefined;
  const cancelSend = vi.fn(async () => undefined);
  const transport = baseTransport({
    listenCoreEvents(listener) {
      emit = listener;
      return () => undefined;
    },
    cancelSend
  });
  render(
    <TimelineView
      timelineKey={KEY}
      roomId={ROOM_ID}
      transport={transport}
      currentUserId={OWN}
      onReply={vi.fn()}
    />
  );
  await screen.findByTestId("timeline-view");

  act(() => emit(initial([message("$before:example.invalid", "Before"), failedRow()])));
  act(() =>
    emit(
      navigation([
        { transaction_id: TRANSACTION_ID, send_state: { kind: "notSent", reason: "recoverable" } }
      ])
    )
  );
  expect(screen.getByTestId("timeline-send-bar")).toBeTruthy();

  // The bounded projection evicted the failed row. The room send table still
  // owns it, and the bar acts on the table, so it must stay.
  act(() =>
    emit({
      kind: "Timeline",
      event: {
        ItemsUpdated: {
          key: KEY,
          generation: 1,
          batch_id: 1,
          diffs: [{ Reset: { items: [message("$before:example.invalid", "Before")] } }]
        }
      } as never
    })
  );
  act(() =>
    emit(
      navigation([
        { transaction_id: TRANSACTION_ID, send_state: { kind: "notSent", reason: "recoverable" } }
      ])
    )
  );

  expect(screen.getByTestId("timeline-send-bar")).toBeTruthy();
  act(() => screen.getByRole("button", { name: t("timeline.cancelAll") }).click());
  expect(cancelSend).toHaveBeenCalledWith(ROOM_ID, TRANSACTION_ID);
});
