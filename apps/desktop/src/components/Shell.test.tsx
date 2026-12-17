// @vitest-environment jsdom

import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import {
  AccountTabStrip,
  EntityAvatar,
  dmPeerUserId,
  Sidebar,
  WorkspaceRail,
  avatarColorClass,
  composerSendingAccount
} from "./Shell";
import { readyDesktopSnapshotFixture } from "../test/desktopApiFixture";
import type { AccountTabSummary, DesktopSnapshot, RoomListItem } from "../domain/types";
import { setActiveLocaleProfile, t } from "../i18n/messages";

function room(room_id: string, display_name: string): RoomListItem {
  return {
    room_id,
    display_name,
    avatar: null,
    tags: { favourite: null, low_priority: null },
    unread_count: 0,
    highlight_count: 0,
    notification_count: 0,
    display_count: 0,
    has_unread_content: false,
    is_attention_highlighted: false,
    has_unread_mention: false,
    is_muted: false
  };
}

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

function sidebarProps() {
  return {
    activeRoomId: null,
    activeView: "activity" as const,
    onCreateRoom: vi.fn(),
    onNewDm: vi.fn(),
    onOpenContextMenu: vi.fn(),
    onOpenActivity: vi.fn(),
    onOpenExplore: vi.fn(),
    onOpenInvites: vi.fn(),
    onOpenSpaceInfo: vi.fn(),
    onSelectRoom: vi.fn()
  };
}

function railProps(overrides: Partial<Parameters<typeof WorkspaceRail>[0]> = {}) {
  return {
    onCreateSpace: vi.fn(),
    onOpenContextMenu: vi.fn(),
    onOpenUserSettings: vi.fn(),
    onReorderSpaces: vi.fn(),
    onSelectSpace: vi.fn(),
    ...overrides
  };
}

function railSpace(
  space_id: string,
  display_name: string,
  is_active: boolean
): DesktopSnapshot["sidebar"]["space_rail"][number] {
  return {
    space_id,
    display_name,
    local_icon: null,
    avatar: null,
    unread_count: 0,
    highlight_count: 0,
    is_active,
    leave_candidates: []
  };
}

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  MockIntersectionObserver.instances = [];
});

describe("Rust-projected workspace shell", () => {
  it("hides an agent account's tab until it is selected and draws no unread count for it (#2110)", () => {
    const tab = (id: string, extra: object) => ({
      id, accountKey: `@${id}:example.invalid`, homeserver: "https://example.invalid",
      displayName: id, avatarMxcUri: null, avatarSourceRef: null, status: "ready" as const, unreadCount: 4, ...extra
    });
    const tabs = [tab("owner", {}), tab("agent", { showsCounts: false, hidden: true }), tab("quiet", { showsCounts: false, inviteCount: 2 })];
    const { rerender } = render(<AccountTabStrip tabs={tabs} selectedTabId="owner" onSelect={vi.fn()} onAdd={vi.fn()} onRemove={vi.fn()} />);
    expect(screen.queryByRole("button", { name: /agent/ })).toBeNull();
    expect(screen.getByRole("button", { name: /owner/ })).toBeTruthy();
    // The agent's own unread count is still in the data, but no badge is drawn.
    expect(document.querySelectorAll(".account-tab-unread")).toHaveLength(1);
    expect(document.querySelectorAll(".account-tab-invite")).toHaveLength(0);
    // Selecting a hidden tab keeps it visible, so the owner can always reach it.
    rerender(<AccountTabStrip tabs={tabs} selectedTabId="agent" onSelect={vi.fn()} onAdd={vi.fn()} onRemove={vi.fn()} />);
    expect(screen.getByRole("button", { name: /agent/ })).toBeTruthy();
    // The account-settings header (no activity) lists every tab, hidden or not,
    // so a hidden agent tab's own settings are reachable.
    rerender(<AccountTabStrip tabs={tabs} selectedTabId="owner" showActivity={false} onSelect={vi.fn()} onAdd={vi.fn()} onRemove={vi.fn()} />);
    expect(screen.getByRole("button", { name: /agent/ })).toBeTruthy();
  });

  it("shows verified unread and pending invitations as separate account badges", () => {
    render(<AccountTabStrip
      tabs={[{
        id: "account-one", accountKey: "@alice:example.invalid", homeserver: "https://example.invalid",
        displayName: "Alice", avatarMxcUri: null, avatarSourceRef: null, status: "ready", unreadCount: 2, inviteCount: 1
      }]}
      selectedTabId="account-one"
      onSelect={vi.fn()}
      onAdd={vi.fn()}
      onRemove={vi.fn()}
    />);
    expect(document.querySelector(".account-tab-unread")?.textContent).toBe("2");
    expect(document.querySelector(".account-tab-invite")?.textContent).toBe("1");
  });

  it("includes each account tab's device display name and device id in its title (#2158)", () => {
    render(<AccountTabStrip
      tabs={[
        {
          id: "account-one", accountKey: "@alice:example.invalid", homeserver: "https://example.invalid",
          displayName: "Alice", deviceId: "DEV1", deviceDisplayName: "swarm:host-a:alice",
          avatarMxcUri: null, avatarSourceRef: null, status: "ready", unreadCount: 0
        },
        {
          id: "account-two", accountKey: "@bot:example.invalid", homeserver: "https://example.invalid",
          displayName: "Bot", deviceId: "DEV2", deviceDisplayName: null,
          avatarMxcUri: null, avatarSourceRef: null, status: "ready", unreadCount: 0
        }
      ]}
      selectedTabId="account-one"
      onSelect={vi.fn()}
      onAdd={vi.fn()}
      onRemove={vi.fn()}
    />);
    expect(screen.getByRole("button", { name: /^Alice:/ }).getAttribute("title")).toBe(
      "Alice · example.invalid · swarm:host-a:alice (DEV1)"
    );
    expect(screen.getByRole("button", { name: /^Bot:/ }).getAttribute("title")).toBe(
      "Bot · example.invalid · Device DEV2"
    );
  });
  // #1246: the reorder drag must not put the bare room ID on the system text
  // pasteboard, where macOS turns it into a broken web location.
  it("carries the Space drag payload under an app-private type", () => {
    const snapshot = readyDesktopSnapshotFixture();
    snapshot.sidebar.space_rail = [railSpace("!lab:example.invalid", "Lab", true)];

    render(<WorkspaceRail snapshot={snapshot} {...railProps()} />);

    const dataTransfer = {
      setData: vi.fn(),
      getData: vi.fn(() => ""),
      effectAllowed: "",
      dropEffect: "none"
    };
    fireEvent.dragStart(screen.getByRole("button", { name: "Lab" }), { dataTransfer });

    expect(dataTransfer.setData).toHaveBeenCalledWith(
      "application/x-koushi-space",
      "!lab:example.invalid"
    );
    expect(dataTransfer.setData).not.toHaveBeenCalledWith("text/plain", expect.anything());
  });

  it("requests an icon again after Rust downgrades a ready thumbnail", () => {
    vi.stubGlobal("IntersectionObserver", MockIntersectionObserver);
    const request = vi.fn();
    const mxcUri = "mxc://example.invalid/space";
    const { rerender } = render(
      <EntityAvatar
        avatar={{
          mxc_uri: mxcUri,
          thumbnail: {
            kind: "ready",
            source_ref: "avatar/0123456789abcdef",
            width: 18,
            height: 18,
            mime_type: "image/png"
          }
        }}
        className="test-avatar"
        fallback="SP"
        onRequestAvatarThumbnail={request}
      />
    );

    expect(request).not.toHaveBeenCalled();
    rerender(
      <EntityAvatar
        avatar={{ mxc_uri: mxcUri, thumbnail: { kind: "notRequested" } }}
        className="test-avatar"
        fallback="SP"
        onRequestAvatarThumbnail={request}
      />
    );
    MockIntersectionObserver.instances.at(-1)?.trigger();
    expect(request).toHaveBeenCalledOnce();
    expect(request).toHaveBeenCalledWith(mxcUri);
  });

  it("requests an icon only after its rendered avatar intersects", () => {
    vi.stubGlobal("IntersectionObserver", MockIntersectionObserver);
    const request = vi.fn();
    render(
      <EntityAvatar
        avatar={{ mxc_uri: "mxc://example.invalid/space", thumbnail: { kind: "notRequested" } }}
        className="test-avatar"
        fallback="SP"
        onRequestAvatarThumbnail={request}
      />
    );

    expect(request).not.toHaveBeenCalled();
    MockIntersectionObserver.instances[0]?.trigger();
    expect(request).toHaveBeenCalledOnce();
    expect(request).toHaveBeenCalledWith("mxc://example.invalid/space");
  });

  it("renders the Rust-projected local Space name and icon", () => {
    const snapshot = readyDesktopSnapshotFixture();
    snapshot.sidebar.space_rail = [{
      space_id: "!space:example.invalid",
      display_name: "Local laboratory",
      local_icon: "LAB",
      avatar: null,
      unread_count: 0,
      highlight_count: 0,
      is_active: true,
      leave_candidates: []
    }];

    render(
      <WorkspaceRail
        snapshot={snapshot}
        onCreateSpace={vi.fn()}
        onOpenContextMenu={vi.fn()}
        onOpenUserSettings={vi.fn()}
        onReorderSpaces={vi.fn()}
        onSelectSpace={vi.fn()}
      />
    );

    expect(within(screen.getByRole("button", { name: "Local laboratory" })).getByText("LAB"))
      .toBeTruthy();
  });

  // #1217: an explicit local name is user text and renders in full.
  it("renders multiple graphemes of a local Space name without an icon or image", () => {
    const snapshot = readyDesktopSnapshotFixture();
    snapshot.sidebar.space_rail = [railSpace("!lab:example.invalid", "研究室", false)];
    snapshot.state.ui.navigation.space_local_presentations = {
      "!lab:example.invalid": { name: "研究室" }
    };

    render(<WorkspaceRail snapshot={snapshot} {...railProps()} />);

    const button = screen.getByRole("button", { name: "研究室" });
    const fallback = within(button).getByText("研究室");
    expect(fallback.classList.contains("compact-label")).toBe(true);
    expect(fallback.classList.contains("element-space")).toBe(false);
  });

  // #1217: a Matrix-only name keeps the #414 Element single-grapheme fallback.
  it("keeps the single-grapheme Element fallback for a Space without a local name (#414)", () => {
    const snapshot = readyDesktopSnapshotFixture();

    render(<WorkspaceRail snapshot={snapshot} {...railProps()} />);

    const button = screen.getByRole("button", { name: "Synthetic Workspace" });
    const fallback = within(button).getByText("S");
    expect(fallback.classList.contains("element-space")).toBe(true);
    expect(within(button).queryByText("Synthetic Workspace")).toBeNull();
  });

  // #1217: a long local name scales the whole name instead of one grapheme.
  it("renders a longer local Space name within the tile instead of only its initial", () => {
    const snapshot = readyDesktopSnapshotFixture();
    const name = "Research Laboratory Annex";
    snapshot.sidebar.space_rail = [railSpace("!lab:example.invalid", name, false)];
    snapshot.state.ui.navigation.space_local_presentations = {
      "!lab:example.invalid": { name }
    };

    render(<WorkspaceRail snapshot={snapshot} {...railProps()} />);

    const fallback = within(screen.getByRole("button", { name })).getByText(name);
    expect(fallback.classList.contains("compact-label")).toBe(true);
  });

  // #1217: the label length counts graphemes, so a decomposed name is not sized
  // as twice as long; the stored name is never normalised.
  it("sizes precomposed and decomposed local names to the same tile label length", () => {
    const precomposed = render(
      <EntityAvatar
        avatar={null}
        className="workspace-button-avatar is-space"
        fallback={"é"}
        fallbackMode="compactLabel"
      />
    );
    const precomposedTile = precomposed.container.querySelector<HTMLElement>(".avatar-fallback");
    precomposed.unmount();

    const decomposed = render(
      <EntityAvatar
        avatar={null}
        className="workspace-button-avatar is-space"
        fallback={"e\u0301"}
        fallbackMode="compactLabel"
      />
    );
    const decomposedTile = decomposed.container.querySelector<HTMLElement>(".avatar-fallback");

    expect(precomposedTile?.style.getPropertyValue("--avatar-label-length")).toBe("1");
    expect(decomposedTile?.style.getPropertyValue("--avatar-label-length")).toBe("1");
    expect(decomposedTile?.textContent).toBe("e\u0301");
  });

  // #1218: selection is the button itself, so the menu keeps only its own actions.
  it("offers only Space info and Leave Space in the Space context menu (#1218)", () => {
    const snapshot = readyDesktopSnapshotFixture();
    const onOpenContextMenu = vi.fn();

    render(<WorkspaceRail snapshot={snapshot} {...railProps({ onOpenContextMenu })} />);
    fireEvent.contextMenu(screen.getByRole("button", { name: "Synthetic Workspace" }));

    expect(onOpenContextMenu).toHaveBeenCalledTimes(1);
    const items = onOpenContextMenu.mock.calls[0]?.[2] as Array<{ id: string }>;
    expect(items.map((item) => item.id)).toEqual(["openSpaceInfo", "leaveSpace"]);
  });

  // #1206: selection is exposed as `aria-current`; the browser tier in e2e/
  // asserts the rendered light/dark indicator.
  it("exposes the active Space, and Home, as the current rail item (#1206)", () => {
    const snapshot = readyDesktopSnapshotFixture();
    snapshot.sidebar.account_home.is_active = false;
    snapshot.sidebar.space_rail = [
      railSpace("!alpha:example.invalid", "Alpha Space", true),
      railSpace("!beta:example.invalid", "Beta Space", false)
    ];
    const { unmount } = render(<WorkspaceRail snapshot={snapshot} {...railProps()} />);

    const active = screen.getByRole("button", { name: "Alpha Space" });
    const inactive = screen.getByRole("button", { name: "Beta Space" });
    expect(active.classList.contains("is-active")).toBe(true);
    expect(active.getAttribute("aria-current")).toBe("page");
    expect(inactive.classList.contains("is-active")).toBe(false);
    expect(inactive.getAttribute("aria-current")).toBeNull();
    unmount();

    snapshot.sidebar.account_home.is_active = true;
    snapshot.sidebar.space_rail = snapshot.sidebar.space_rail.map((space) => ({
      ...space,
      is_active: false
    }));
    render(<WorkspaceRail snapshot={snapshot} {...railProps()} />);

    const home = screen.getByRole("button", { name: "Home" });
    expect(home.classList.contains("is-active")).toBe(true);
    expect(home.getAttribute("aria-current")).toBe("page");
  });

  // #1247: the access icon follows the name so every room name keeps one left
  // edge, whether or not an indicator is present.
  it("renders the room access indicator after the display name", () => {
    const snapshot = readyDesktopSnapshotFixture();
    const visible: RoomListItem = { ...room("!public:example.invalid", "Public Room"), access_join_rule: "public" };
    snapshot.sidebar.sections.rooms = [visible];
    snapshot.sidebar.space_rooms = [visible];

    render(<Sidebar snapshot={snapshot} {...sidebarProps()} />);

    const name = screen.getByText("Public Room");
    const shell = name.closest(".room-name-shell")!;
    const icon = shell.querySelector(".room-access-icon");
    expect(icon).toBeTruthy();
    expect(name.compareDocumentPosition(icon!) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    // The name is the first thing in the shell, so its left edge is the row's.
    expect(shell.firstElementChild).toBe(name);
  });

  // #1327: the room list shows access only, and a DM row shows neither an
  // encryption nor an access indicator.
  it("shows no access or encryption indicator on a DM row (#1327)", () => {
    const snapshot = readyDesktopSnapshotFixture();
    snapshot.sidebar.active_space_id = null;
    snapshot.sidebar.account_home.is_active = true;
    snapshot.sidebar.space_rail = [];
    snapshot.sidebar.space_rooms = [];
    const dm: RoomListItem = {
      ...room("!dm:example.invalid", "Synthetic Person"),
      access_join_rule: "invite"
    };
    snapshot.sidebar.global_dms = [dm];
    snapshot.sidebar.sections = {
      favourites: [],
      rooms: [],
      people: [dm],
      low_priority: [],
      not_joined: []
    };

    render(<Sidebar snapshot={snapshot} {...sidebarProps()} />);

    const row = screen.getByRole("button", { name: "Synthetic Person" });
    expect(row.querySelector("[data-room-access]")).toBeNull();
    expect(row.querySelector("[data-room-encryption]")).toBeNull();
    expect(row.getAttribute("aria-describedby")).toBeNull();
    expect(row.getAttribute("data-room-kind")).toBe("dm");
  });

  // #1327: a padlock is the encryption indicator, so an invite-only Space never
  // shows one in the rail or the Space header, whichever lane renders it.
  it("uses the participation vocabulary for an invite-only Space, never a padlock (#1327)", () => {
    const snapshot = readyDesktopSnapshotFixture();
    snapshot.sidebar.space_rail = [
      {
        ...railSpace("!invite-space:example.invalid", "Invite Space", true),
        access_join_rule: "invite"
      }
    ];
    const { unmount } = render(<WorkspaceRail snapshot={snapshot} {...railProps()} />);

    const railItem = screen.getByRole("button", { name: "Invite Space" });
    expect(railItem.querySelector('[data-space-access="userRoundPlus"]')).toBeTruthy();
    expect(railItem.querySelector('[data-space-access="padlock"]')).toBeNull();
    unmount();

    render(<Sidebar snapshot={snapshot} {...sidebarProps()} />);
    const header = screen.getByText("Invite Space").closest(".workspace-header-title") as HTMLElement;
    expect(header.querySelector('[data-space-access="userRoundPlus"]')).toBeTruthy();
    expect(header.querySelector('[data-space-access="padlock"]')).toBeNull();
    expect(within(header).getByText(t("access.inviteOnly"))).toBeTruthy();
  });

  it("preserves Rust section order and performs only text filtering", () => {
    const snapshot = readyDesktopSnapshotFixture();
    snapshot.sidebar.sections.rooms = [
      room("!z:example.invalid", "Zulu"),
      room("!a:example.invalid", "Alpha")
    ];
    snapshot.sidebar.space_rooms = [...snapshot.sidebar.sections.rooms];

    render(<Sidebar snapshot={snapshot} {...sidebarProps()} />);

    const buttons = screen.getAllByRole("button");
    expect(buttons.findIndex((button) => button.textContent?.includes("Zulu")))
      .toBeLessThan(buttons.findIndex((button) => button.textContent?.includes("Alpha")));

    fireEvent.change(screen.getByRole("searchbox", { name: /filter/i }), {
      target: { value: "alp" }
    });
    expect(screen.queryByText("Zulu")).toBeNull();
    expect(screen.getByText("Alpha")).toBeTruthy();
  });

  it("dispatches typed section collapse and sort settings", () => {
    const snapshot = readyDesktopSnapshotFixture();
    snapshot.state.ui.navigation.active_space_id = null;
    snapshot.sidebar.active_space_id = null;
    snapshot.sidebar.account_home.is_active = true;
    snapshot.sidebar.space_rail.forEach((space) => { space.is_active = false; });
    const onUpdateSettings = vi.fn();
    render(
      <Sidebar
        snapshot={snapshot}
        {...sidebarProps()}
        onUpdateSettings={onUpdateSettings}
      />
    );

    fireEvent.click(within(screen.getByRole("region", { name: "DMs" })).getByRole("button", {
      name: /options for dms/i
    }));
    fireEvent.click(screen.getByRole("menuitemradio", { name: "Name" }));
    expect(onUpdateSettings).toHaveBeenCalledWith({
      sidebar_section: {
        scope: "__home__",
        section: "dms",
        sort: { kind: "normalLocale" }
      }
    });

    fireEvent.click(within(screen.getByRole("region", { name: "Rooms" })).getByRole("button", {
      name: "Rooms"
    }));
    expect(onUpdateSettings).toHaveBeenCalledWith({
      sidebar_section: {
        scope: "__home__",
        section: "rooms",
        collapsed: true
      }
    });
  });

  it("renders Low priority below DMs from the Rust section split", () => {
    const snapshot = readyDesktopSnapshotFixture();
    const low = room("!low:example.invalid", "Quiet Room");
    low.tags = { favourite: null, low_priority: { order: null } };
    low.unread_count = 9;
    low.has_unread_content = true;
    snapshot.sidebar.sections.low_priority = [low];

    render(<Sidebar snapshot={snapshot} {...sidebarProps()} />);

    const dms = screen.getByRole("region", { name: "DMs" });
    const lowPriority = screen.getByRole("region", { name: "Low priority" });
    expect(dms.compareDocumentPosition(lowPriority) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    // The row keeps its own raw unread count even though the section is quiet.
    expect(within(lowPriority).getByRole("button", { name: /Quiet Room/ })).toBeTruthy();
    // No create action and no aggregate unread badge on this heading.
    expect(within(lowPriority).queryByRole("button", { name: /create room/i })).toBeNull();
    expect(lowPriority.querySelector(".section-unread-count")).toBeNull();
  });

  it("renders the Rust-marked empty-room placeholder in the active locale", () => {
    // #1050: the SDK's calculated "Empty Room" is English-only caller data.
    setActiveLocaleProfile("ja", "none");
    try {
      const snapshot = readyDesktopSnapshotFixture();
      snapshot.sidebar.sections.rooms = [
        {
          ...room("!empty:example.invalid", "Empty Room"),
          display_name_placeholder: { kind: "empty" }
        },
        room("!named:example.invalid", "Named")
      ];
      snapshot.sidebar.space_rooms = [...snapshot.sidebar.sections.rooms];

      render(<Sidebar snapshot={snapshot} {...sidebarProps()} />);

      expect(screen.getByRole("button", { name: /空のルーム/ })).toBeTruthy();
      expect(screen.queryByText("Empty Room")).toBeNull();

      fireEvent.change(screen.getByRole("searchbox"), { target: { value: "空の" } });
      expect(screen.getByText("空のルーム")).toBeTruthy();
      expect(screen.queryByText("Named")).toBeNull();
    } finally {
      setActiveLocaleProfile("en", "none");
    }
  });

  it("hides Low priority when the Rust section is empty", () => {
    const snapshot = readyDesktopSnapshotFixture();
    snapshot.sidebar.sections.low_priority = [];

    render(<Sidebar snapshot={snapshot} {...sidebarProps()} />);

    expect(screen.queryByRole("region", { name: "Low priority" })).toBeNull();
  });

  it("dispatches a typed Low priority collapse patch", () => {
    const snapshot = readyDesktopSnapshotFixture();
    snapshot.state.ui.navigation.active_space_id = null;
    snapshot.sidebar.active_space_id = null;
    snapshot.sidebar.account_home.is_active = true;
    snapshot.sidebar.space_rail.forEach((space) => { space.is_active = false; });
    snapshot.sidebar.sections.low_priority = [room("!low:example.invalid", "Quiet Room")];
    snapshot.sidebar.low_priority_collapsed = false;
    const onUpdateSettings = vi.fn();

    render(
      <Sidebar snapshot={snapshot} {...sidebarProps()} onUpdateSettings={onUpdateSettings} />
    );

    fireEvent.click(
      within(screen.getByRole("region", { name: "Low priority" })).getByRole("button", {
        name: "Low priority"
      })
    );
    expect(onUpdateSettings).toHaveBeenCalledWith({
      sidebar_section: { scope: "__home__", section: "lowPriority", collapsed: true }
    });
  });

  it("renders Rust unread totals as heading badges independent of visible rows", () => {
    const snapshot = readyDesktopSnapshotFixture();
    snapshot.sidebar.sections.rooms = [
      room("!r1:example.invalid", "Alpha"),
      room("!r2:example.invalid", "Beta")
    ];
    snapshot.sidebar.sections.people = [room("!d1:example.invalid", "Person")];
    // Deliberately unequal to the visible row counts: the badge is the Rust
    // aggregate, not a sum over rendered rows.
    snapshot.sidebar.space_unread_count = 5;
    snapshot.sidebar.dm_unread_count = 3;

    render(<Sidebar snapshot={snapshot} {...sidebarProps()} />);

    const rooms = screen.getByRole("region", { name: "Rooms" });
    const dms = screen.getByRole("region", { name: "DMs" });
    expect(rooms.querySelector(".section-unread-count")?.textContent).toBe("5");
    expect(dms.querySelector(".section-unread-count")?.textContent).toBe("3");
    expect(within(rooms).getByLabelText("Rooms unread: 5")).toBeTruthy();
    expect(within(dms).getByLabelText("DMs unread: 3")).toBeTruthy();
    // The conversation-count meta is replaced, not recoloured.
    expect(rooms.querySelector(".section-count")).toBeNull();

    // Filtering hides rows but must not change the Rust-owned totals.
    fireEvent.change(screen.getByRole("searchbox", { name: /filter/i }), {
      target: { value: "zzz" }
    });
    expect(rooms.querySelector(".section-unread-count")?.textContent).toBe("5");
    expect(dms.querySelector(".section-unread-count")?.textContent).toBe("3");
  });

  // #1827: the guide promises `99+` for every red count over 99, so the rail
  // and the conversation row cap their badge instead of printing the raw number.
  it("clamps the Home and Space rail unread badges to 99+ (#1827)", () => {
    const snapshot = readyDesktopSnapshotFixture();
    snapshot.sidebar.account_home.unread_count = 123;
    snapshot.sidebar.account_home.attention_count = 123;
    snapshot.sidebar.space_rail = [railSpace("!lab:example.invalid", "Lab", false)];
    snapshot.sidebar.space_rail[0].unread_count = 1234;

    render(<WorkspaceRail snapshot={snapshot} {...railProps()} />);

    expect(
      document.querySelector(".workspace-home-button")?.getAttribute("data-count")
    ).toBe("99+");
    expect(screen.getByRole("button", { name: "Lab" }).getAttribute("data-count"))
      .toBe("99+");
  });

  it("clamps a conversation row unread badge to 99+ (#1827)", () => {
    const snapshot = readyDesktopSnapshotFixture();
    snapshot.sidebar.sections.rooms = [
      { ...room("!busy:example.invalid", "Busy Room"), unread_count: 123, display_count: 123 }
    ];

    render(<Sidebar snapshot={snapshot} {...sidebarProps()} />);

    const row = screen.getByRole("button", { name: "Busy Room" });
    expect(row.querySelector(".room-count")?.textContent).toBe("99+");
  });

  it("marks a low-priority count neutral and keeps the aggregate exclusion in its description (#2218)", () => {
    const snapshot = readyDesktopSnapshotFixture();
    const regular = {
      ...room("!regular:example.invalid", "Regular Room"),
      unread_count: 5,
      display_count: 5,
      main_unread_count: 5
    };
    const muted = {
      ...room("!muted:example.invalid", "Muted Room"),
      unread_count: 3,
      display_count: 3,
      main_unread_count: 3,
      is_muted: true
    };
    const low = {
      ...room("!low:example.invalid", "Low Room"),
      tags: { favourite: null, low_priority: { order: null } },
      unread_count: 0,
      display_count: 4,
      main_unread_count: 0,
      thread_unread_count: 4
    };
    snapshot.sidebar.sections.rooms = [regular, muted];
    snapshot.sidebar.sections.low_priority = [low];

    render(<Sidebar snapshot={snapshot} {...sidebarProps()} activeRoomId="!low:example.invalid" />);

    const regularBadge = screen.getByRole("button", { name: "Regular Room" }).querySelector(".room-count");
    const mutedBadge = screen.getByRole("button", { name: "Muted Room" }).querySelector(".room-count");
    const lowRow = screen.getByRole("button", { name: "Low Room" });
    const lowBadge = lowRow.querySelector(".room-count");

    expect(regularBadge?.getAttribute("data-priority")).toBeNull();
    expect(regularBadge?.getAttribute("title")).toBe(
      t("room.unreadBreakdown", { main: 5, threads: 0 })
    );
    expect(mutedBadge?.getAttribute("data-priority")).toBeNull();
    expect(mutedBadge?.getAttribute("title")).toBe(
      t("room.mutedUnreadBreakdown", { main: 3, threads: 0 })
    );
    // The selected low-priority row keeps its local thread-only count, but the
    // badge is neutral and its description names the exclusion instead of mute.
    expect(lowRow.classList.contains("is-active")).toBe(true);
    expect(lowBadge?.getAttribute("data-priority")).toBe("low");
    expect(lowBadge?.textContent).toBe("4");
    expect(lowBadge?.getAttribute("title")).toBe(
      t("room.lowPriorityUnreadBreakdown", { main: 0, threads: 4 })
    );
  });

  it("hides a zero unread badge and clamps large totals to 99+", () => {
    const snapshot = readyDesktopSnapshotFixture();
    snapshot.sidebar.space_unread_count = 100;
    snapshot.sidebar.dm_unread_count = 0;

    render(<Sidebar snapshot={snapshot} {...sidebarProps()} />);

    const rooms = screen.getByRole("region", { name: "Rooms" });
    const dms = screen.getByRole("region", { name: "DMs" });
    expect(rooms.querySelector(".section-unread-count")?.textContent).toBe("99+");
    expect(within(rooms).getByLabelText("Rooms unread: 100")).toBeTruthy();
    expect(dms.querySelector(".section-unread-count")).toBeNull();
  });

  it("renders Rooms above DMs as independent sections", () => {
    const snapshot = readyDesktopSnapshotFixture();

    render(<Sidebar snapshot={snapshot} {...sidebarProps()} />);

    const rooms = screen.getByRole("region", { name: "Rooms" });
    const dms = screen.getByRole("region", { name: "DMs" });
    expect(rooms.compareDocumentPosition(dms) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(within(rooms).getByRole("button", { name: /create room/i })).toBeTruthy();
    expect(within(dms).getByRole("button", { name: /new dm/i })).toBeTruthy();
  });

  it("renders Home-owned account navigation and invite count", () => {
    const snapshot = readyDesktopSnapshotFixture();
    snapshot.state.ui.navigation.active_space_id = null;
    snapshot.sidebar.active_space_id = null;
    snapshot.sidebar.account_home.is_active = true;
    snapshot.sidebar.space_rail.forEach((space) => { space.is_active = false; });
    snapshot.state.domain.invites = [{
      room_id: "!invite:example.invalid",
      display_name: "Invite",
      avatar: null,
      topic: null,
      inviter_display_name: "Alice",
      inviter_user_id: "@alice:example.invalid",
      is_dm: false,
      is_space: false
    }];
    snapshot.sidebar.account_home.invite_count = 1;
    snapshot.sidebar.account_home.attention_count = 1;

    render(<Sidebar snapshot={snapshot} {...sidebarProps()} />);

    expect(screen.getByRole("button", { name: "Activity" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "Explore" })).toBeTruthy();
    expect(screen.getByRole("button", { name: /Invites/ })).toBeTruthy();
  });

  // Issue #961: rooms the account is not in live in their own lane below the
  // joined ones, each saying which relationship it is in, and clicking one
  // joins it instead of trying to open a room the account cannot read.
  it("renders the not-joined lane last, with a membership label and a join action", () => {
    const snapshot = readyDesktopSnapshotFixture();
    const onJoinRoom = vi.fn();
    snapshot.sidebar.sections.rooms = [room("!joined:example.invalid", "Joined Room")];
    snapshot.sidebar.space_rooms = [...snapshot.sidebar.sections.rooms];
    snapshot.sidebar.sections.low_priority = [room("!low:example.invalid", "Low Room")];
    snapshot.sidebar.sections.not_joined = [
      { ...room("!open:example.invalid", "Open Room"), membership: "not_joined", can_join: true },
      {
        ...room("!invited:example.invalid", "Invited Room"),
        membership: "invited",
        can_join: true
      }
    ];

    render(<Sidebar snapshot={snapshot} {...sidebarProps()} onJoinRoom={onJoinRoom} />);

    const open = screen.getByText("Open Room").closest("button") as HTMLButtonElement;
    const invited = screen.getByText("Invited Room").closest("button") as HTMLButtonElement;
    expect(open.textContent).toContain("Not joined");
    expect(invited.textContent).toContain("Invited");

    const buttons = screen.getAllByRole("button");
    expect(buttons.indexOf(open)).toBeGreaterThan(
      buttons.findIndex((button) => button.textContent?.includes("Low Room"))
    );

    fireEvent.click(open);
    expect(onJoinRoom).toHaveBeenCalledWith("!open:example.invalid");
    expect(sidebarProps().onSelectRoom).not.toHaveBeenCalled();
  });

  // #1410: a suggested not-joined child carries the Sparkles marker before its
  // name, announced through the row's description so its name stays the label.
  it("marks a suggested not-joined room before its name and describes it", () => {
    const snapshot = readyDesktopSnapshotFixture();
    snapshot.sidebar.sections.not_joined = [
      {
        ...room("!suggested:example.invalid", "Suggested Room"),
        membership: "not_joined",
        can_join: true,
        suggested: true
      },
      { ...room("!plain:example.invalid", "Plain Room"), membership: "not_joined", can_join: true }
    ];

    render(<Sidebar snapshot={snapshot} {...sidebarProps()} />);

    const suggested = screen.getByRole("button", { name: "Suggested Room" });
    const marker = within(suggested).getByRole("img", { name: t("roomList.suggested") });
    const name = within(suggested).getByText("Suggested Room");
    expect(
      marker.compareDocumentPosition(name) & Node.DOCUMENT_POSITION_FOLLOWING
    ).toBeTruthy();
    const describedBy = suggested.getAttribute("aria-describedby") ?? "";
    expect(
      describedBy
        .split(" ")
        .map((id) => document.getElementById(id)?.textContent)
    ).toContain(t("roomList.suggestedDescription"));

    const plain = screen.getByRole("button", { name: "Plain Room" });
    expect(within(plain).queryByTestId("room-suggested-icon")).toBeNull();
    expect(plain.getAttribute("aria-describedby")).toBeNull();
  });

  // Issue #961: a click must never fire a request the server would reject, and
  // an invitation is answered where accept and decline live, not by a single
  // click that silently joins.
  it("joins only joinable rows and sends an invited row to the invites view", () => {
    const snapshot = readyDesktopSnapshotFixture();
    const onJoinRoom = vi.fn();
    const onOpenInvites = vi.fn();
    snapshot.sidebar.sections.not_joined = [
      { ...room("!open:example.invalid", "Open Room"), membership: "not_joined", can_join: true },
      {
        ...room("!closed:example.invalid", "Invite Only"),
        membership: "not_joined",
        can_join: false
      },
      {
        ...room("!invited:example.invalid", "Invited Room"),
        membership: "invited",
        can_join: true
      }
    ];

    render(
      <Sidebar
        snapshot={snapshot}
        {...sidebarProps()}
        onJoinRoom={onJoinRoom}
        onOpenInvites={onOpenInvites}
      />
    );

    fireEvent.click(screen.getByText("Invite Only").closest("button") as HTMLButtonElement);
    expect(onJoinRoom).not.toHaveBeenCalled();
    expect(onOpenInvites).not.toHaveBeenCalled();

    fireEvent.click(screen.getByText("Invited Room").closest("button") as HTMLButtonElement);
    expect(onOpenInvites).toHaveBeenCalledTimes(1);
    expect(onJoinRoom).not.toHaveBeenCalled();

    fireEvent.click(screen.getByText("Open Room").closest("button") as HTMLButtonElement);
    expect(onJoinRoom).toHaveBeenCalledWith("!open:example.invalid");
  });

  // #1007: the selected Space's Rooms actions offer Add existing room.
  it("offers Add existing room from the Space's Rooms options, not at Home", () => {
    const snapshot = readyDesktopSnapshotFixture();
    const onAddExistingRoom = vi.fn();
    snapshot.sidebar.space_rail = snapshot.sidebar.space_rail.map((space) => ({ ...space, is_active: false }));
    const { unmount } = render(
      <Sidebar snapshot={snapshot} {...sidebarProps()} onAddExistingRoom={onAddExistingRoom} />
    );
    fireEvent.click(screen.getByRole("button", {
      name: t("roomList.sectionOptions", { section: t("roomList.categoryRooms") })
    }));
    expect(screen.queryByRole("menuitem", { name: t("spaceAddRooms.action") })).toBeNull();
    unmount();

    snapshot.sidebar.space_rail = [{
      space_id: "!space:example.invalid",
      display_name: "Synthetic Workspace",
      avatar: null,
      unread_count: 0,
      highlight_count: 0,
      is_active: true,
      leave_candidates: []
    }];
    render(<Sidebar snapshot={snapshot} {...sidebarProps()} onAddExistingRoom={onAddExistingRoom} />);
    fireEvent.click(screen.getByRole("button", {
      name: t("roomList.sectionOptions", { section: t("roomList.categoryRooms") })
    }));
    fireEvent.click(screen.getByRole("menuitem", { name: t("spaceAddRooms.action") }));
    expect(onAddExistingRoom).toHaveBeenCalledWith("!space:example.invalid");
    expect(screen.queryByRole("menu")).toBeNull();
  });
});

describe("account tab avatars (#2059)", () => {
  const tab = (overrides: Partial<AccountTabSummary> & Pick<AccountTabSummary, "id">): AccountTabSummary => ({
    accountKey: `@${overrides.id}:example.invalid`,
    homeserver: "https://example.invalid",
    displayName: overrides.id,
    avatarMxcUri: `mxc://example.invalid/${overrides.id}`,
    avatarSourceRef: null,
    status: "ready",
    unreadCount: 0,
    ...overrides
  });

  function strip(tabs: AccountTabSummary[]) {
    return (
      <AccountTabStrip
        tabs={tabs}
        selectedTabId={tabs[0]?.id ?? null}
        onSelect={vi.fn()}
        onAdd={vi.fn()}
        onRemove={vi.fn()}
      />
    );
  }

  function avatarOf(name: string): Element {
    return screen.getByRole("button", { name }).querySelector(".account-tab-avatar")!;
  }

  it("keeps initials until an account's thumbnail is ready, then shows it", () => {
    // The desktop shell renders Core's thumbnail ref through the Tauri media
    // protocol; the browser preview port passes refs like this through as null.
    vi.stubGlobal("__TAURI_INTERNALS__", {});
    const unready = [
      tab({ id: "Selected" }),
      tab({ id: "Background" })
    ];
    const { rerender } = render(strip(unready));

    // A background account whose avatar Core has not fetched yet: the strip
    // knows the media resource, not a renderable image.
    expect(avatarOf("Selected: Ready").querySelector("img")).toBeNull();
    expect(avatarOf("Background: Ready").textContent).toBe("B");

    rerender(
      strip([
        tab({ id: "Selected", avatarSourceRef: "avatar/0123456789abcdef" }),
        tab({ id: "Background" })
      ])
    );

    expect(avatarOf("Selected: Ready").querySelector("img")?.getAttribute("src")).toMatch(
      /avatar\/0123456789abcdef$/
    );
    expect(avatarOf("Selected: Ready").textContent).toBe("");
    // The account with no fetched thumbnail keeps its initials.
    expect(avatarOf("Background: Ready").textContent).toBe("B");
  });

  it("keeps initials for an account that has no avatar at all", () => {
    render(strip([tab({ id: "Plain", avatarMxcUri: null })]));

    expect(avatarOf("Plain: Ready").querySelector("img")).toBeNull();
    expect(avatarOf("Plain: Ready").textContent).toBe("P");
  });
});

// #2088: the button at the bottom of the rail used to be a painted green circle
// with a green dot, so nothing about it said "account" and it read as a status
// light. It is now the signed-in account's avatar: the profile image when one is
// ready, the account's initial on its fallback colour otherwise, and the same
// initial again when the image fails to load.
describe("rail account avatar (#2088)", () => {
  function tab(overrides: Partial<AccountTabSummary> & Pick<AccountTabSummary, "id">): AccountTabSummary {
    return {
      accountKey: `@${overrides.id}:example.invalid`,
      homeserver: "https://example.invalid",
      displayName: overrides.id,
      avatarMxcUri: `mxc://example.invalid/${overrides.id}`,
      avatarSourceRef: null,
      status: "ready",
      unreadCount: 0,
      ...overrides
    };
  }

  function renderRail(accountTab: AccountTabSummary | null, overrides = {}) {
    return render(
      <WorkspaceRail
        snapshot={readyDesktopSnapshotFixture()}
        accountTab={accountTab}
        {...railProps(overrides)}
      />
    );
  }

  function accountButton(): HTMLElement {
    return screen.getByRole("button", { name: t("workspace.userSettings") });
  }

  it("draws the account's ready avatar image", () => {
    // The desktop shell renders Core's thumbnail ref through the Tauri media
    // protocol; the browser preview port passes such a ref through as null.
    vi.stubGlobal("__TAURI_INTERNALS__", {});
    renderRail(tab({ id: "Member 1", avatarSourceRef: "avatar/0123456789abcdef" }));

    const image = accountButton().querySelector(".rail-account-avatar img");
    expect(image?.getAttribute("src")).toMatch(/avatar\/0123456789abcdef$/);
    expect(accountButton().querySelector(".rail-account-avatar")?.textContent).toBe("");
  });

  it("draws the account's initial on its fallback colour when no avatar is ready", () => {
    const selected = tab({ id: "Member 1", displayName: "Member One", avatarSourceRef: null });
    renderRail(selected);

    const avatar = accountButton().querySelector(".rail-account-avatar");
    expect(avatar?.querySelector("img")).toBeNull();
    expect(avatar?.textContent).toBe("M");
    // The same hash as the account tab, so the two avatars agree.
    expect(avatar?.classList.contains(avatarColorClass(selected.accountKey!))).toBe(true);
  });

  it("returns to the initial when the avatar image fails to load", () => {
    vi.stubGlobal("__TAURI_INTERNALS__", {});
    renderRail(tab({ id: "Member 1", displayName: "Member One", avatarSourceRef: "avatar/0123456789abcdef" }));

    fireEvent.error(accountButton().querySelector("img")!);

    expect(accountButton().querySelector("img")).toBeNull();
    expect(accountButton().querySelector(".rail-account-avatar")?.textContent).toBe("M");
  });

  it("falls back to a generic account glyph for a tab with no bound account", () => {
    renderRail(tab({ id: "new", accountKey: null, status: "addAccount", displayName: null }));

    expect(accountButton().querySelector(".rail-account-avatar")).toBeNull();
    expect(accountButton().querySelector("svg.lucide-user-round")).not.toBeNull();
  });

  it("keeps the click and context menu behaviour", () => {
    const onOpenUserSettings = vi.fn();
    const onOpenContextMenu = vi.fn();
    renderRail(tab({ id: "Member 1" }), { onOpenUserSettings, onOpenContextMenu });

    fireEvent.click(accountButton());
    expect(onOpenUserSettings).toHaveBeenCalledOnce();

    fireEvent.contextMenu(accountButton());
    expect(onOpenContextMenu).toHaveBeenCalledWith(
      expect.anything(),
      { kind: "account" },
      expect.anything()
    );
  });
});

describe("composerSendingAccount", () => {
  const tab = (
    id: string,
    accountKey: string | null,
    status: AccountTabSummary["status"] = "ready"
  ): AccountTabSummary => ({
    id,
    accountKey,
    homeserver: null,
    displayName: "Same Name",
    avatarSourceRef: null,
    avatarMxcUri: null,
    status,
    unreadCount: 0
  });

  it("hides the sender when only one account is signed in", () => {
    expect(composerSendingAccount([tab("a", "@a:one.invalid")], "a")).toBeNull();
    expect(
      composerSendingAccount(
        [tab("a", "@a:one.invalid"), tab("b", "@b:two.invalid", "signedOut"), tab("c", null, "addAccount")],
        "a"
      )
    ).toBeNull();
  });

  it("names the sender by Matrix ID when several accounts are signed in", () => {
    expect(
      composerSendingAccount([tab("a", "@a:one.invalid"), tab("b", "@a:two.invalid")], "b")
    ).toMatchObject({ name: "Same Name", userId: "@a:two.invalid" });
  });
});

  // #1365/#1368: the section options menu renders without a backdrop, so an
  // outside press must dismiss it. The press that dismisses it still performs
  // its own action, and only one section menu may be open at a time.
  describe("section options menu dismissal", () => {
    function sectionTrigger(section: "rooms" | "dms") {
      const label = section === "rooms" ? t("roomList.categoryRooms") : t("roomList.categoryDms");
      return within(screen.getByRole("region", { name: label }))
        .getByRole("button", { name: t("roomList.sectionOptions", { section: label }) });
    }

    it("dismisses the open section options menu on an outside press", () => {
      render(<Sidebar snapshot={readyDesktopSnapshotFixture()} {...sidebarProps()} />);

      fireEvent.click(sectionTrigger("dms"));
      expect(screen.getByRole("menu")).toBeTruthy();

      fireEvent.pointerDown(document.body);

      expect(screen.queryByRole("menu")).toBeNull();
      expect(sectionTrigger("dms").getAttribute("aria-expanded")).toBe("false");
    });

    it("dismisses on the same press that selects another conversation", () => {
      const props = sidebarProps();
      render(<Sidebar snapshot={readyDesktopSnapshotFixture()} {...props} />);

      fireEvent.click(sectionTrigger("dms"));
      const conversation = screen.getByRole("button", { name: "synthetic-room" });

      fireEvent.pointerDown(conversation);
      fireEvent.click(conversation);

      expect(props.onSelectRoom).toHaveBeenCalledWith("!room-alpha:example.invalid", "programmatic");
      expect(screen.queryByRole("menu")).toBeNull();
    });

    it("dismisses the menu from another row, the filter, and a section header", () => {
      render(<Sidebar snapshot={readyDesktopSnapshotFixture()} {...sidebarProps()} />);
      const targets = [
        // Another DM row.
        () => screen.getByRole("button", { name: "Member 1" }),
        // The room-list filter control.
        () => screen.getByRole("searchbox"),
        // A section header outside the menu.
        () => screen.getByRole("button", { name: t("roomList.categoryRooms") })
      ];

      for (const target of targets) {
        fireEvent.click(sectionTrigger("dms"));
        expect(screen.getByRole("menu")).toBeTruthy();

        fireEvent.pointerDown(target());

        expect(screen.queryByRole("menu")).toBeNull();
      }
    });

    it("keeps one section options menu open at a time", () => {
      render(<Sidebar snapshot={readyDesktopSnapshotFixture()} {...sidebarProps()} />);

      fireEvent.click(sectionTrigger("rooms"));
      fireEvent.click(sectionTrigger("dms"));

      expect(screen.getAllByRole("menu")).toHaveLength(1);
      expect(sectionTrigger("rooms").getAttribute("aria-expanded")).toBe("false");
      expect(sectionTrigger("dms").getAttribute("aria-expanded")).toBe("true");
    });

    it("moves focus into the menu and roves over its items", () => {
      render(<Sidebar snapshot={readyDesktopSnapshotFixture()} {...sidebarProps()} />);

      fireEvent.click(sectionTrigger("dms"));
      const options = screen.getAllByRole("menuitemradio");
      expect(document.activeElement).toBe(options[0]);

      fireEvent.keyDown(document.activeElement!, { key: "ArrowDown" });
      expect(document.activeElement).toBe(options[1]);

      fireEvent.keyDown(document.activeElement!, { key: "End" });
      expect(document.activeElement).toBe(options[options.length - 1]);

      fireEvent.keyDown(document.activeElement!, { key: "Home" });
      expect(document.activeElement).toBe(options[0]);
    });

    it("returns focus to the trigger when Escape closes the menu", () => {
      render(<Sidebar snapshot={readyDesktopSnapshotFixture()} {...sidebarProps()} />);

      fireEvent.click(sectionTrigger("dms"));
      fireEvent.keyDown(window, { key: "Escape" });

      expect(screen.queryByRole("menu")).toBeNull();
      expect(document.activeElement).toBe(sectionTrigger("dms"));
    });

    // #1388: choosing an item returns focus to the trigger, and that visit must
    // not leave the trigger's explanation bubble floating over the sidebar.
    it("leaves no explanation over the sidebar after a sort choice", () => {
      render(<Sidebar snapshot={readyDesktopSnapshotFixture()} {...sidebarProps()} />);

      fireEvent.click(sectionTrigger("dms"));
      fireEvent.click(screen.getByRole("menuitemradio", { name: t("roomList.sortName") }));

      expect(screen.queryByRole("menu")).toBeNull();
      expect(document.activeElement).toBe(sectionTrigger("dms"));
      expect(screen.queryByRole("tooltip")).toBeNull();
    });
  });

describe("a person's avatar colour (#2199)", () => {
  it("seeds a one-to-one DM from the other person, so the colour follows them", () => {
    expect(dmPeerUserId({ is_dm: true, dm_user_ids: ["@bob:example.invalid"] })).toBe(
      "@bob:example.invalid"
    );
    expect(avatarColorClass("@bob:example.invalid")).toBe(avatarColorClass("@bob:example.invalid"));
  });

  it("has no person to stand for when the DM partner cannot be resolved", () => {
    expect(dmPeerUserId({ is_dm: true, dm_user_ids: [] })).toBeNull();
    expect(dmPeerUserId({ is_dm: true, dm_user_ids: ["@a:x", "@b:x"] })).toBeNull();
    expect(dmPeerUserId({ is_dm: false, dm_user_ids: ["@a:x"] })).toBeNull();
    expect(dmPeerUserId(null)).toBeNull();
  });
});
