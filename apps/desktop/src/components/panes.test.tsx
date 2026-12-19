// @vitest-environment jsdom

import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { createDesktopApiFixture } from "../test/desktopApiFixture";
import { ActivityPane, ExplorePane, InvitesPane, NoRoomPane } from "./panes";
import { setActiveLocaleProfile, t } from "../i18n/messages";
import type {
  ActivityRow,
  ActivityState,
  DesktopSnapshot,
  DirectoryRoomSummary
} from "../domain/types";

function activityState(rows: ActivityRow[]): ActivityState {
  return {
    kind: "open",
    active_tab: "unread",
    recent: { rows: [], next_batch: null, resolution: { kind: "idle" } },
    unread: { rows, next_batch: null, resolution: { kind: "idle" } },
    mark_read: { kind: "idle" }
  };
}

const eventRow: ActivityRow = {
  kind: "event",
  room_id: "!room:example.invalid",
  event_id: "$event:example.invalid",
  thread_root_event_id: null,
  sender_id: "@sender:example.invalid",
  room_label: "Event room",
  sender_label: "Sender",
  sender_avatar: null,
  preview: "Preview",
  timestamp_ms: 1_000_000,
  unread: true,
  highlight: false,
  context_label: "Room"
};

class MockIntersectionObserver {
  static instances: MockIntersectionObserver[] = [];
  private readonly callback: IntersectionObserverCallback;
  private readonly observed: Element[] = [];

  constructor(callback: IntersectionObserverCallback) {
    this.callback = callback;
    MockIntersectionObserver.instances.push(this);
  }

  observe(element: Element): void {
    this.observed.push(element);
  }

  disconnect(): void {}
  unobserve(): void {}
  takeRecords(): IntersectionObserverEntry[] { return []; }

  trigger(isIntersecting = true): void {
    this.callback(
      this.observed.map((target) => ({ isIntersecting, target }) as IntersectionObserverEntry),
      this as unknown as IntersectionObserver
    );
  }
}

const placeholderRow: ActivityRow = {
  kind: "roomUnread",
  room_id: "!placeholder:example.invalid",
  event_id: null,
  thread_root_event_id: null,
  sender_id: null,
  room_label: "Placeholder room",
  sender_label: null,
  sender_avatar: null,
  preview: null,
  timestamp_ms: 2_000_000,
  unread: true,
  highlight: true,
  context_label: "Room"
};

describe("ActivityPane", () => {
  beforeEach(() => {
    setActiveLocaleProfile("en", "none");
  });

  afterEach(() => {
    cleanup();
    vi.unstubAllGlobals();
    setActiveLocaleProfile("en", "none");
    MockIntersectionObserver.instances = [];
  });

  it("keeps verified unread summaries independent of Recent history loading", () => {
    const resolving = activityState([placeholderRow]);
    if (resolving.kind === "open") {
      resolving.unread.resolution = { kind: "resolving", generation: 2, unresolved_room_count: 1 };
    }
    const props = {
      onClose: vi.fn(),
      onLoadMore: vi.fn(),
      onMarkRead: vi.fn(),
      onOpenRow: vi.fn(),
      onRetryResolution: vi.fn(),
      onSetTab: vi.fn()
    };
    const rendered = render(
      <ActivityPane
        activity={resolving}
        {...props}
      />
    );
    expect(screen.queryByRole("status")).toBeNull();
    expect(screen.getByRole("listitem").getAttribute("data-kind")).toBe("roomUnread");
    if (resolving.kind === "open") resolving.active_tab = "recent";
    rendered.rerender(<ActivityPane activity={resolving} {...props} />);
    expect(screen.getByRole("status").textContent).toContain("Loading recent history");
  });

  it("renders each event row timestamp as the last row-open child (#2582)", () => {
    const rows: ActivityRow[] = [
      {
        ...eventRow,
        event_id: "$short-preview:example.invalid",
        preview: "Short preview",
        unread: false,
        highlight: false
      },
      {
        ...eventRow,
        event_id: "$long-preview:example.invalid",
        preview: "A very long preview that keeps going across the row ".repeat(4),
        unread: true,
        highlight: true
      }
    ];
    const state = activityState([]);
    if (state.kind === "open") {
      state.active_tab = "recent";
      state.recent.rows = rows;
    }
    render(
      <ActivityPane
        activity={state}
        onClose={vi.fn()}
        onLoadMore={vi.fn()}
        onMarkRead={vi.fn()}
        onOpenRow={vi.fn()}
        onRetryResolution={vi.fn()}
        onSetTab={vi.fn()}
      />
    );

    const items = screen.getAllByRole("listitem");
    expect(items).toHaveLength(2);
    for (const item of items) {
      const rowOpen = item.querySelector(".activity-row-open");
      expect(rowOpen).not.toBeNull();
      const time = rowOpen?.querySelector(".activity-row-time");
      expect(time?.tagName).toBe("TIME");
      expect(rowOpen?.querySelector(".activity-row-body .activity-row-time")).toBeNull();
      expect(rowOpen?.lastElementChild).toBe(time);
    }
  });

  it("does not present an event as unread without event-specific proof", () => {
    const onOpenRow = vi.fn();
    const onMarkRead = vi.fn();
    render(
      <ActivityPane
        activity={activityState([eventRow])}
        onClose={vi.fn()}
        onLoadMore={vi.fn()}
        onMarkRead={onMarkRead}
        onOpenRow={onOpenRow}
        onRetryResolution={vi.fn()}
        onSetTab={vi.fn()}
      />
    );

    expect(screen.queryByRole("listitem")).toBeNull();
    expect(screen.queryByRole("button", { name: /Mark room read/ })).toBeNull();
    expect(onOpenRow).not.toHaveBeenCalled();
    expect(onMarkRead).not.toHaveBeenCalled();
  });

  it("requests thumbnails for visible event-row sender avatars", () => {
    vi.stubGlobal("IntersectionObserver", MockIntersectionObserver);
    const request = vi.fn();
    const avatar = {
      mxc_uri: "mxc://example.invalid/sender-avatar",
      thumbnail: { kind: "notRequested" as const }
    };
    const state = activityState([{ ...eventRow, sender_avatar: avatar }]);
    if (state.kind === "open") {
      state.active_tab = "recent";
      state.recent.rows = [{ ...eventRow, sender_avatar: avatar }];
    }

    render(
      <ActivityPane
        activity={state}
        onClose={vi.fn()}
        onLoadMore={vi.fn()}
        onMarkRead={vi.fn()}
        onOpenRow={vi.fn()}
        onRequestAvatarThumbnail={request}
        onRetryResolution={vi.fn()}
        onSetTab={vi.fn()}
      />
    );

    expect(request).not.toHaveBeenCalled();
    MockIntersectionObserver.instances[0]?.trigger();
    expect(request).toHaveBeenCalledOnce();
    expect(request).toHaveBeenCalledWith("mxc://example.invalid/sender-avatar");
  });

  it("prefers observed event rows over placeholders for the same room", () => {
    const sameRoomPlaceholder: ActivityRow = {
      ...placeholderRow,
      room_id: "!room:example.invalid",
      room_label: "Event room"
    };
    render(
      <ActivityPane
        activity={activityState([eventRow, sameRoomPlaceholder])}
        onClose={vi.fn()}
        onLoadMore={vi.fn()}
        onMarkRead={vi.fn()}
        onOpenRow={vi.fn()}
        onRetryResolution={vi.fn()}
        onSetTab={vi.fn()}
      />
    );

    expect(screen.getAllByRole("listitem")).toHaveLength(1);
  });

  it("keeps retry available without offering unverified mark-all targets", () => {
    const failed = activityState([eventRow, placeholderRow]);
    if (failed.kind === "open") {
      failed.active_tab = "recent";
      failed.recent.rows = [eventRow];
      failed.unread.resolution = { kind: "failed", generation: 3, unresolved_room_count: 1, failure_kind: "network" };
    }
    const onRetryResolution = vi.fn();
    const onMarkRead = vi.fn();
    render(
      <ActivityPane
        activity={failed}
        onClose={vi.fn()}
        onLoadMore={vi.fn()}
        onMarkRead={onMarkRead}
        onOpenRow={vi.fn()}
        onRetryResolution={onRetryResolution}
        onSetTab={vi.fn()}
      />
    );
    fireEvent.click(screen.getByRole("button", { name: /Retry/ }));
    expect(onRetryResolution).toHaveBeenCalledOnce();
    expect(screen.queryByRole("button", { name: /Mark all read/ })).toBeNull();
    expect(onMarkRead).not.toHaveBeenCalled();
    expect(screen.getAllByRole("listitem")).toHaveLength(1);
  });

  it("does not offer mark-all when every unread row is unresolved", () => {
    const failed = activityState([placeholderRow]);
    if (failed.kind === "open") {
      failed.unread.resolution = { kind: "failed", generation: 3, unresolved_room_count: 1, failure_kind: "network" };
    }
    const onMarkRead = vi.fn();
    render(
      <ActivityPane
        activity={failed}
        onClose={vi.fn()}
        onLoadMore={vi.fn()}
        onMarkRead={onMarkRead}
        onOpenRow={vi.fn()}
        onRetryResolution={vi.fn()}
        onSetTab={vi.fn()}
      />
    );
    expect(screen.queryByRole("button", { name: /Mark all read/ })).toBeNull();
    expect(onMarkRead).not.toHaveBeenCalled();
  });
});

function directoryEntry(overrides: Partial<DirectoryRoomSummary>): DirectoryRoomSummary {
  return {
    room_id: "!entry:example.invalid",
    canonical_alias: null,
    room_type: null,
    name: "",
    topic: null,
    avatar_url: null,
    joined_members: 0,
    world_readable: false,
    guest_can_join: false,
    ...overrides
  };
}

async function snapshotWithDirectoryResults(
  rooms: DirectoryRoomSummary[]
): Promise<DesktopSnapshot> {
  const snapshot = await createDesktopApiFixture().getSnapshot();
  snapshot.state.domain.directory.query = {
    kind: "results",
    request_id: 1,
    query: { term: "anything", server_name: null, limit: 20, since: null },
    rooms,
    next_batch: null
  };
  return snapshot;
}

describe("ExplorePane public discovery", () => {
  afterEach(cleanup);

  it("marks a space result so it is not mistaken for an ordinary room", async () => {
    const snapshot = await snapshotWithDirectoryResults([
      directoryEntry({
        room_id: "!space:example.invalid",
        room_type: "m.space",
        name: "Community"
      })
    ]);

    render(
      <ExplorePane
        addressDraft=""
        addressNotice={null}
        onAddressChange={vi.fn()}
        onSubmitAddress={vi.fn()}
        isBusy={false}
        queryDraft=""
        serverDraft=""
        snapshot={snapshot}
        onJoinRoom={vi.fn()}
        onQueryChange={vi.fn()}
        onServerChange={vi.fn()}
        onSearch={vi.fn()}
      />
    );

    expect(screen.getByText("Space")).toBeTruthy();
  });

  it("joins an aliasless space, which would otherwise be findable but unjoinable", async () => {
    const space = directoryEntry({
      room_id: "!aliasless:example.invalid",
      room_type: "m.space",
      name: "No alias space"
    });
    const snapshot = await snapshotWithDirectoryResults([space]);
    const onJoinRoom = vi.fn();

    render(
      <ExplorePane
        addressDraft=""
        addressNotice={null}
        onAddressChange={vi.fn()}
        onSubmitAddress={vi.fn()}
        isBusy={false}
        queryDraft=""
        serverDraft=""
        snapshot={snapshot}
        onJoinRoom={onJoinRoom}
        onQueryChange={vi.fn()}
        onServerChange={vi.fn()}
        onSearch={vi.fn()}
      />
    );

    fireEvent.click(screen.getByRole("button", { name: /No alias space/ }));

    expect(onJoinRoom).toHaveBeenCalledWith(space);
  });

  it("labels an unnamed entry by its type rather than leaving the row blank", async () => {
    const snapshot = await snapshotWithDirectoryResults([
      directoryEntry({ room_id: "!unnamed:example.invalid", room_type: "m.space" }),
      directoryEntry({ room_id: "!plain:example.invalid" })
    ]);

    render(
      <ExplorePane
        addressDraft=""
        addressNotice={null}
        onAddressChange={vi.fn()}
        onSubmitAddress={vi.fn()}
        isBusy={false}
        queryDraft=""
        serverDraft=""
        snapshot={snapshot}
        onJoinRoom={vi.fn()}
        onQueryChange={vi.fn()}
        onServerChange={vi.fn()}
        onSearch={vi.fn()}
      />
    );

    expect(screen.getByText("Unnamed space")).toBeTruthy();
    expect(screen.getByText("Unnamed room")).toBeTruthy();
  });
});

describe("InvitesPane actions", () => {
  beforeEach(() => {
    setActiveLocaleProfile("en", "none");
  });

  afterEach(() => {
    cleanup();
    setActiveLocaleProfile("en", "none");
  });

  it("localizes structurally marked empty invite room names but preserves literal names", async () => {
    setActiveLocaleProfile("ja", "none");
    const snapshot = await createDesktopApiFixture().getSnapshot();
    snapshot.state.domain.invites = [
      {
        room_id: "!empty:example.invalid",
        display_name: "Empty Room",
        display_name_placeholder: { kind: "empty" },
        avatar: null,
        topic: null,
        inviter_display_name: "Inviter",
        inviter_user_id: "@inviter:example.invalid",
        is_dm: false,
        is_space: false
      },
      {
        room_id: "!empty-was:example.invalid",
        display_name: "Empty Room (was Former Room)",
        display_name_placeholder: { kind: "emptyWas", previous_names: "Former Room" },
        avatar: null,
        topic: null,
        inviter_display_name: "Inviter",
        inviter_user_id: "@inviter:example.invalid",
        is_dm: false,
        is_space: false
      },
      {
        room_id: "!literal:example.invalid",
        display_name: "Empty Room",
        avatar: null,
        topic: null,
        inviter_display_name: "Inviter",
        inviter_user_id: "@inviter:example.invalid",
        is_dm: false,
        is_space: false
      }
    ];

    const { container } = render(
      <InvitesPane
        inviteActionError={null}
        isBusy={false}
        snapshot={snapshot}
        onAcceptInvite={vi.fn()}
        onDeclineInvite={vi.fn()}
        onNewDm={vi.fn()}
      />
    );

    const rows = container.querySelectorAll<HTMLButtonElement>(".invite-row");
    expect(rows[0]?.getAttribute("aria-label")).toBe(t("room.namePlaceholderEmpty"));
    expect(rows[0]?.querySelector("strong")?.textContent).toBe(t("room.namePlaceholderEmpty"));
    expect(screen.getByRole("heading", { name: t("room.namePlaceholderEmpty") })).toBeTruthy();
    expect(rows[1]?.querySelector("strong")?.textContent).toBe(
      t("room.namePlaceholderEmptyWas", { previousNames: "Former Room" })
    );
    expect(rows[2]?.querySelector("strong")?.textContent).toBe("Empty Room");
  });

  it("shows a safe error when accepting an invite fails", async () => {
    const snapshot = await createDesktopApiFixture().getSnapshot();
    snapshot.state.domain.invites = [
      {
        room_id: "!invite:example.invalid",
        display_name: "Invite room",
        avatar: null,
        topic: null,
        inviter_display_name: "Inviter",
        inviter_user_id: "@inviter:example.invalid",
        is_dm: false,
        is_space: false
      }
    ];

    render(
      <InvitesPane
        inviteActionError={{
          roomId: "!invite:example.invalid",
          action: "accept",
          kind: "generic"
        }}
        isBusy={false}
        snapshot={snapshot}
        onAcceptInvite={vi.fn()}
        onDeclineInvite={vi.fn()}
        onNewDm={vi.fn()}
      />
    );

    expect(screen.getByRole("alert").textContent).toBe(
      "Couldn't accept the invite. Try again."
    );
  });

  it("explains when an invite is no longer valid", async () => {
    const snapshot = await createDesktopApiFixture().getSnapshot();
    snapshot.state.domain.invites = [
      {
        room_id: "!invite:example.invalid",
        display_name: "Invite room",
        avatar: null,
        topic: null,
        inviter_display_name: "Inviter",
        inviter_user_id: "@inviter:example.invalid",
        is_dm: false,
        is_space: false
      }
    ];

    render(
      <InvitesPane
        inviteActionError={{
          roomId: "!invite:example.invalid",
          action: "accept",
          kind: "invalidInvite"
        }}
        isBusy={false}
        snapshot={snapshot}
        onAcceptInvite={vi.fn()}
        onDeclineInvite={vi.fn()}
        onNewDm={vi.fn()}
      />
    );

    expect(screen.getByRole("alert").textContent).toBe(
      "This room doesn't exist or the invite is invalid."
    );
  });
});

describe("NoRoomPane", () => {
  afterEach(cleanup);

  // #1545: with no room selected the main pane is an empty state, not a fake
  // room named "No room selected" with room actions and a composer.
  it("renders the empty-state message without a composer or room actions", () => {
    render(<NoRoomPane />);

    const pane = screen.getByRole("main", { name: t("room.noRoomSelected") });
    expect(pane.textContent).toContain(t("room.noRoomSelected"));
    expect(screen.queryByRole("textbox")).toBeNull();
    expect(screen.queryAllByRole("button")).toHaveLength(0);
    expect(screen.queryByRole("main", { name: t("timeline.conversation") })).toBeNull();
  });
});
