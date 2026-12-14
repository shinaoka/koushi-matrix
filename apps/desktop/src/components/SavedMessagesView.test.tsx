// @vitest-environment jsdom

import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { formatPanelTimestamp } from "../app/uiShared";
import type { RoomSummary, SavedMessagesState } from "../domain/types";
import { t } from "../i18n/messages";
import { SavedMessagesView } from "./SavedMessagesView";

function makeRoom(roomId: string, displayName: string): RoomSummary {
  return {
    room_id: roomId,
    display_name: displayName,
    display_label: displayName,
    original_display_label: displayName,
    avatar: null,
    is_dm: false,
    dm_user_ids: [],
    tags: { favourite: null, low_priority: null },
    unread_count: 0,
    highlight_count: 0,
    thread_unread_count: 0,
    thread_highlight_count: 0,
    marked_unread: false,
    parent_space_ids: [],
    dm_space_ids: [],
    is_encrypted: false,
    joined_members: 2
  };
}

function makeState(overrides: Partial<SavedMessagesState> = {}): SavedMessagesState {
  return {
    load: { kind: "loaded" },
    items: [],
    operation: { kind: "idle" },
    pending_mutations: [],
    ...overrides
  };
}

afterEach(() => {
  cleanup();
});

describe("SavedMessagesView (#60)", () => {
  it("renders the empty state and hint when no messages are saved", () => {
    render(
      <SavedMessagesView
        savedMessages={makeState()}
        rooms={[]}
        onRefresh={vi.fn()}
        onJumpToMessage={vi.fn()}
        onUnsave={vi.fn()}
      />
    );

    expect(screen.getByText(t("savedMessages.empty"))).toBeTruthy();
    expect(screen.getByText(t("savedMessages.emptyHint"))).toBeTruthy();
  });

  it("renders saved items in Rust-provided newest-first order with room labels and actions", () => {
    const onJumpToMessage = vi.fn();
    const onUnsave = vi.fn();
    const rooms = [
      makeRoom("!alpha:example.invalid", "Alpha Room"),
      makeRoom("!beta:example.invalid", "Beta Room")
    ];
    const state = makeState({
      items: [
        { room_id: "!beta:example.invalid", event_id: "$newer:example.invalid", ts: 1_760_000_120_000 },
        { room_id: "!alpha:example.invalid", event_id: "$older:example.invalid", ts: 1_760_000_000_000 }
      ]
    });

    render(
      <SavedMessagesView
        savedMessages={state}
        rooms={rooms}
        onRefresh={vi.fn()}
        onJumpToMessage={onJumpToMessage}
        onUnsave={onUnsave}
      />
    );

    const rows = Array.from(document.querySelectorAll<HTMLElement>("[data-saved-event-id]"));
    expect(rows.map((row) => row.dataset.savedEventId)).toEqual([
      "$newer:example.invalid",
      "$older:example.invalid"
    ]);
    expect(screen.getByText("Beta Room")).toBeTruthy();
    expect(screen.getByText("Alpha Room")).toBeTruthy();
    expect(
      screen.getByText(
        t("savedMessages.savedAt", { time: formatPanelTimestamp(1_760_000_120_000) })
      )
    ).toBeTruthy();

    fireEvent.click(rows[1]!.querySelector(".saved-messages-row-open")!);
    expect(onJumpToMessage).toHaveBeenCalledWith("!alpha:example.invalid", "$older:example.invalid");

    fireEvent.click(rows[0]!.querySelector(".saved-messages-row-unsave")!);
    expect(onUnsave).toHaveBeenCalledWith("!beta:example.invalid", "$newer:example.invalid");
  });

  it("renders loading, load failure with retry, and operation failure feedback from Rust state", () => {
    const onRefresh = vi.fn();
    const { rerender } = render(
      <SavedMessagesView
        savedMessages={makeState({ load: { kind: "loading", request_id: 1 } })}
        rooms={[]}
        onRefresh={onRefresh}
        onJumpToMessage={vi.fn()}
        onUnsave={vi.fn()}
      />
    );
    expect(screen.getByText(t("savedMessages.loading"))).toBeTruthy();

    rerender(
      <SavedMessagesView
        savedMessages={makeState({
          load: { kind: "failed", request_id: 2, failure_kind: "network" },
          items: [
            { room_id: "!alpha:example.invalid", event_id: "$kept:example.invalid", ts: 1_760_000_000_000 }
          ],
          operation: {
            kind: "failed",
            request_id: 3,
            operation: "unsave",
            failure_kind: "notSaved"
          }
        })}
        rooms={[makeRoom("!alpha:example.invalid", "Alpha Room")]}
        onRefresh={onRefresh}
        onJumpToMessage={vi.fn()}
        onUnsave={vi.fn()}
      />
    );

    expect(screen.getByText(t("savedMessages.loadFailed"))).toBeTruthy();
    expect(screen.getByText(t("savedMessages.errorNotSaved"))).toBeTruthy();
    // Preserves last confirmed items on load failure.
    expect(screen.getByText("Alpha Room")).toBeTruthy();

    fireEvent.click(screen.getByRole("button", { name: t("savedMessages.retry") }));
    expect(onRefresh).toHaveBeenCalledTimes(1);
  });

  it("renders an out-of-range saved timestamp without crashing the panel", () => {
    const state = makeState({
      items: [
        {
          room_id: "!alpha:example.invalid",
          event_id: "$out-of-range:example.invalid",
          ts: 18_446_744_073_709_551_615
        },
        {
          room_id: "!alpha:example.invalid",
          event_id: "$valid:example.invalid",
          ts: 1_760_000_000_000
        }
      ]
    });

    render(
      <SavedMessagesView
        savedMessages={state}
        rooms={[makeRoom("!alpha:example.invalid", "Alpha Room")]}
        onRefresh={vi.fn()}
        onJumpToMessage={vi.fn()}
        onUnsave={vi.fn()}
      />
    );

    const rows = Array.from(document.querySelectorAll<HTMLElement>("[data-saved-event-id]"));
    expect(rows.map((row) => row.dataset.savedEventId)).toEqual([
      "$out-of-range:example.invalid",
      "$valid:example.invalid"
    ]);
    expect(
      screen.getByText(
        t("savedMessages.savedAt", { time: formatPanelTimestamp(1_760_000_000_000) })
      )
    ).toBeTruthy();
    expect(rows[0]!.querySelector(".saved-messages-row-time")).toBeNull();
    expect(rows[1]!.querySelector(".saved-messages-row-time")).not.toBeNull();
  });
});
