// @vitest-environment jsdom

import { act, cleanup, render, screen } from "@testing-library/react";
import { createElement } from "react";
import { afterEach, beforeEach, describe, expect, test, vi } from "vitest";

import { clearAppStoreSnapshot, getAppStoreSnapshot, setAppStoreSnapshot } from "../domain/appStore";
import { COMPOSER_DRAFT_REVISION_ZERO } from "../domain/composerDraftRevision";
import type { DesktopSnapshot } from "../domain/types";
import { applyTimelineEvent, createTimelineStore } from "../domain/timelineStore";
import { focusedTimelineKey, roomTimelineKey, type TimelineKey } from "../domain/coreEvents";
import { TimelineStoreContext } from "./timelineStoreContext";
import { message, mockMeasuredViewport } from "./timelineViewTestSupport";
import { TimelinePane } from "./panes";
import type { TimelineTransport } from "./TimelineView";

const renderCounts = vi.hoisted(() => ({
  composer: 0,
  timelineView: 0,
  lastTimelineKey: null as unknown
}));

vi.mock("./composer", async () => {
  const actual = await vi.importActual<typeof import("./composer")>("./composer");
  const { memo } = await import("react");

  const ComposerProbe = memo(function ComposerProbe(props: Parameters<typeof actual.Composer>[0]) {
    renderCounts.composer += 1;
    return createElement(actual.Composer, props);
  });

  return {
    ...actual,
    Composer: ComposerProbe
  };
});

vi.mock("./TimelineView", async () => {
  const actual = await vi.importActual<typeof import("./TimelineView")>("./TimelineView");
  const { memo } = await import("react");

  const TimelineViewProbe = memo(
    function TimelineViewProbe(props: Parameters<typeof actual.TimelineView>[0]) {
      renderCounts.timelineView += 1;
      renderCounts.lastTimelineKey = props.timelineKey;
      return createElement(actual.TimelineView, props);
    }
  );

  return {
    ...actual,
    TimelineView: TimelineViewProbe
  };
});

describe("TimelinePane render isolation", () => {
  test("shows the ready own avatar beside messages when self is absent from user profiles", () => {
    mockMeasuredViewport({}, 600, 72);
    const snapshot = makeSnapshot();
    const readyAvatar = {
      mxc_uri: "mxc://example.invalid/own",
      thumbnail: {
        kind: "ready" as const,
        source_ref: "https://example.invalid/own.png",
        width: 32,
        height: 32,
        mime_type: "image/png"
      }
    };
    snapshot.state.domain.profile.own.avatar = readyAvatar;
    const key = roomTimelineKey("@user:example.invalid", "!room-alpha:example.invalid");
    const item = {
      ...message("$own:example.invalid", "Own message"),
      sender: "@user:example.invalid",
      sender_label: "Self",
      sender_avatar: { ...readyAvatar, thumbnail: { kind: "notRequested" as const } }
    };
    const store = applyTimelineEvent(createTimelineStore(), {
      InitialItems: { request_id: null, key, generation: 1, items: [item] }
    });
    const resolveComposerKeyAction = async (): Promise<"noop"> => "noop";
    const noop = () => undefined;
    const emptySearchResults: never[] = [];
    const timelineTransport = noopTimelineTransport();
    setAppStoreSnapshot(snapshot);
    const renderPane = (currentSnapshot: DesktopSnapshot) =>
      createElement(TimelinePane, {
        activeRoomName: "Alpha Room",
        composerDocument: currentSnapshot.state.ui.timeline.composer.document,
        composerMode: { kind: "plain" },
        resolveComposerKeyAction,
        searchQuery: "",
        searchResults: emptySearchResults,
        showSearchResults: false,
        snapshot: currentSnapshot,
        timelineTransport,
        onCancelReply: noop,
        onCancelScheduledSend: noop,
        onAttachFiles: noop,
        onClearUploadStaging: noop,
        onComposerMathModeChange: noop,
        onUpdateStagedUploadCaption: noop,
        onSelectStagedUploadOutput: noop,
        onSendStagedAttachments: noop,
        onLoadStagedUploadPreview: async () => [],
        onComposerDocumentChange: noop,
        onOpenContextMenu: noop,
        onOpenThread: noop,
        onRedactMessage: noop,
        onReply: noop,
        onRescheduleScheduledSend: noop,
        onResultSelect: noop,
        onScheduleSend: noop,
        onSendText: noop,
        onSetLocalUserAlias: noop,
        onUnpinPinnedEvent: noop,
        onOpenPeople: noop,
        onOpenThreads: noop,
        onToggleRoomInfo: noop
      });
    const pendingSnapshot = structuredClone(snapshot);
    pendingSnapshot.state.domain.profile.own.avatar = { ...readyAvatar, thumbnail: { kind: "notRequested" } };
    const renderWithStore = (next: DesktopSnapshot) => createElement(
      TimelineStoreContext.Provider,
      { value: { store, setStore: vi.fn() } },
      renderPane(next)
    );
    const { container, rerender } = render(renderWithStore(pendingSnapshot));
    expect(container.querySelector(".message .avatar img")).toBeNull();
    rerender(renderWithStore(snapshot));
    expect(screen.getByText("Alpha Room").getAttribute("dir")).toBe("auto");
    expect(screen.getByText("Own message")).toBeTruthy();
    expect(snapshot.state.domain.profile.own.avatar.thumbnail.kind).toBe("ready");
    expect(container.querySelector(".message .avatar img")?.getAttribute("src")).toBe("https://example.invalid/own.png");
  });

  test("#1037: accepted send leaving anchored history renders the live Room key with the pending echo", () => {
    const userId = "@user:example.invalid";
    const roomId = "!room-alpha:example.invalid";
    const anchorEventId = "$historical:example.invalid";
    const roomKey = roomTimelineKey(userId, roomId);
    const focusedKey = focusedTimelineKey(userId, roomId, anchorEventId);
    const pendingEcho = {
      ...message("$unused:example.invalid", "Pending hello"),
      id: { Transaction: { transaction_id: "txn-pending" } },
      sender: userId,
      send_state: { kind: "sending" as const }
    };
    let store = applyTimelineEvent(createTimelineStore(), {
      InitialItems: {
        request_id: null,
        key: focusedKey,
        generation: 1,
        items: [message(anchorEventId, "Historical context")]
      }
    });
    store = applyTimelineEvent(store, {
      InitialItems: {
        request_id: null,
        key: roomKey,
        generation: 1,
        items: [message("$live:example.invalid", "Live message"), pendingEcho]
      }
    });
    const anchored = makeSnapshot();
    anchored.state.ui.navigation.main_timeline_anchor = { event_id: anchorEventId };
    anchored.state.ui.navigation.event_navigation = {
      kind: "anchored",
      generation: 1,
      source: "search"
    };
    // Rust reducer output after local acceptance of the main-composer send:
    // the anchor is cleared and event navigation returns to Idle.
    const live = structuredClone(anchored);
    live.state.ui.navigation.main_timeline_anchor = null;
    live.state.ui.navigation.event_navigation = { kind: "idle" };
    const noop = () => undefined;
    const timelineTransport = noopTimelineTransport();
    const renderPane = (currentSnapshot: DesktopSnapshot) => createElement(
      TimelineStoreContext.Provider,
      { value: { store, setStore: vi.fn() } },
      createElement(TimelinePane, {
        activeRoomName: "Alpha Room",
        composerDocument: currentSnapshot.state.ui.timeline.composer.document,
        composerMode: { kind: "plain" },
        resolveComposerKeyAction: async (): Promise<"noop"> => "noop",
        searchQuery: "",
        searchResults: [],
        showSearchResults: false,
        snapshot: currentSnapshot,
        timelineTransport,
        onReturnToLive: noop,
        onCancelReply: noop,
        onCancelScheduledSend: noop,
        onAttachFiles: noop,
        onClearUploadStaging: noop,
        onComposerMathModeChange: noop,
        onUpdateStagedUploadCaption: noop,
        onSelectStagedUploadOutput: noop,
        onSendStagedAttachments: noop,
        onLoadStagedUploadPreview: async () => [],
        onComposerDocumentChange: noop,
        onOpenContextMenu: noop,
        onOpenThread: noop,
        onRedactMessage: noop,
        onReply: noop,
        onRescheduleScheduledSend: noop,
        onResultSelect: noop,
        onScheduleSend: noop,
        onSendText: noop,
        onSetLocalUserAlias: noop,
        onUnpinPinnedEvent: noop,
        onOpenPeople: noop,
        onOpenThreads: noop,
        onToggleRoomInfo: noop
      })
    );
    // jsdom omits scrollIntoView, which the anchored view uses to reveal its target.
    const originalScrollIntoView = Element.prototype.scrollIntoView;
    Element.prototype.scrollIntoView = () => undefined;
    try {
      setAppStoreSnapshot(anchored);

      const { rerender } = render(renderPane(anchored));
      expect(renderCounts.lastTimelineKey as TimelineKey).toEqual(focusedKey);
      expect(screen.getByText("Historical context")).toBeTruthy();
      expect(screen.queryByText("Pending hello")).toBeNull();

      setAppStoreSnapshot(live);
      rerender(renderPane(live));

      expect(renderCounts.lastTimelineKey as TimelineKey).toEqual(roomKey);
      expect(screen.getByText("Pending hello")).toBeTruthy();
      expect(screen.queryByText("Historical context")).toBeNull();
      expect(screen.queryByText("Jump to latest message")).toBeNull();
    } finally {
      Element.prototype.scrollIntoView = originalScrollIntoView;
    }
  });

  beforeEach(() => {
    clearAppStoreSnapshot();
    renderCounts.composer = 0;
    renderCounts.timelineView = 0;
    renderCounts.lastTimelineKey = null;
  });

  afterEach(() => {
    vi.restoreAllMocks();
    cleanup();
    clearAppStoreSnapshot();
  });

  test("keeps hot timeline and composer consumers from rerendering on search crawler updates", async () => {
    const snapshot = makeSnapshot();
    const resolveComposerKeyAction = async (): Promise<"noop"> => "noop";
    const noop = () => undefined;
    const emptySearchResults: never[] = [];
    const timelineTransport = noopTimelineTransport();
    setAppStoreSnapshot(snapshot);

    const renderPane = (currentSnapshot: DesktopSnapshot) =>
      createElement(TimelinePane, {
        activeRoomName: "Alpha Room",
        composerDocument: currentSnapshot.state.ui.timeline.composer.document,
        composerMode: { kind: "plain" },
        resolveComposerKeyAction,
        searchQuery: "",
        searchResults: emptySearchResults,
        showSearchResults: false,
        snapshot: currentSnapshot,
        timelineTransport,
        onCancelReply: noop,
        onCancelScheduledSend: noop,
        onAttachFiles: noop,
        onClearUploadStaging: noop,
        onComposerMathModeChange: noop,
        onUpdateStagedUploadCaption: noop,
        onSelectStagedUploadOutput: noop,
        onSendStagedAttachments: noop,
        onLoadStagedUploadPreview: async () => [],
        onComposerDocumentChange: noop,
        onOpenContextMenu: noop,
        onOpenThread: noop,
        onRedactMessage: noop,
        onReply: noop,
        onRescheduleScheduledSend: noop,
        onResultSelect: noop,
        onScheduleSend: noop,
        onSendText: noop,
        onSetLocalUserAlias: noop,
        onUnpinPinnedEvent: noop,
        onOpenPeople: noop,
        onOpenThreads: noop,
        onToggleRoomInfo: noop
      });

    const { rerender } = render(renderPane(snapshot));

    expect(renderCounts.composer).toBe(1);
    expect(renderCounts.timelineView).toBe(1);

    const searchCrawlerOnly = structuredClone(snapshot);
    searchCrawlerOnly.state.domain.search_crawler = {
      rooms: {
        "!crawler:example.invalid": { kind: "running", processed: 7, indexed: 4 }
      },
      last_active: {
        room_id: "!crawler:example.invalid",
        updated_at_ms: 1_800_000_000_000,
        status: "running",
        processed: 7,
        indexed: 4
      }
    };

    await act(async () => {
      setAppStoreSnapshot(searchCrawlerOnly);
    });

    const projectedSearchCrawlerOnly = getAppStoreSnapshot();
    expect(projectedSearchCrawlerOnly).not.toBeNull();
    if (!projectedSearchCrawlerOnly) {
      return;
    }

    rerender(renderPane(projectedSearchCrawlerOnly));

    expect(renderCounts.composer).toBe(1);
    expect(renderCounts.timelineView).toBe(1);

    const roomsChanged = structuredClone(searchCrawlerOnly);
    roomsChanged.state.domain.rooms = [
      ...roomsChanged.state.domain.rooms,
      {
        room_id: "!room-beta:example.invalid",
        display_name: "Beta Room",
        display_label: "Beta Room",
        original_display_label: "Beta Room",
        avatar: null,
        is_dm: false,
        dm_user_ids: [],
        tags: { favourite: null, low_priority: null },
        unread_count: 0,
        parent_space_ids: [],
        dm_space_ids: [],
        is_encrypted: false
      }
    ];

    await act(async () => {
      setAppStoreSnapshot(roomsChanged);
    });

    const projectedRoomsChanged = getAppStoreSnapshot();
    expect(projectedRoomsChanged).not.toBeNull();
    if (!projectedRoomsChanged) {
      return;
    }

    rerender(renderPane(projectedRoomsChanged));

    expect(renderCounts.timelineView).toBe(2);
    expect(renderCounts.composer).toBe(1);

    const usersChanged = structuredClone(roomsChanged);
    usersChanged.state.domain.profile.users["@beta-user:example.invalid"] = {
      user_id: "@beta-user:example.invalid",
      display_name: "Beta User",
      display_label: "Beta User",
      original_display_label: "Beta User",
      mention_search_terms: ["beta", "@beta-user:example.invalid"],
      avatar: null
    };

    await act(async () => {
      setAppStoreSnapshot(usersChanged);
    });

    const projectedUsersChanged = getAppStoreSnapshot();
    expect(projectedUsersChanged).not.toBeNull();
    if (!projectedUsersChanged) {
      return;
    }

    rerender(renderPane(projectedUsersChanged));

    // Mention candidates are room-scoped Rust projections, so account-wide
    // profile-cache churn must not invalidate the composer.
    expect(renderCounts.composer).toBe(1);
    expect(renderCounts.timelineView).toBe(3);
  });

  test("shows thread attention counts on the timeline header threads button", () => {
    const snapshot = makeSnapshot();
    snapshot.state.domain.rooms[0].thread_unread_count = 3;
    snapshot.state.domain.thread_attention = {
      kind: "tracking",
      room_id: "!room-alpha:example.invalid",
      root_event_id: "$thread-root:example.invalid",
      notification_count: 3,
      highlight_count: 1,
      live_event_marker_count: 2
    };
    const noop = () => undefined;
    const timelineTransport = noopTimelineTransport();
    setAppStoreSnapshot(snapshot);

    const renderPane = (currentSnapshot: DesktopSnapshot) =>
      createElement(TimelinePane, {
        activeRoomName: "Alpha Room",
        composerDocument: currentSnapshot.state.ui.timeline.composer.document,
        composerMode: { kind: "plain" },
        resolveComposerKeyAction: async (): Promise<"noop"> => "noop",
        searchQuery: "",
        searchResults: [],
        showSearchResults: false,
        snapshot: currentSnapshot,
        timelineTransport,
        onCancelReply: noop,
        onCancelScheduledSend: noop,
        onAttachFiles: noop,
        onClearUploadStaging: noop,
        onComposerMathModeChange: noop,
        onUpdateStagedUploadCaption: noop,
        onSelectStagedUploadOutput: noop,
        onSendStagedAttachments: noop,
        onLoadStagedUploadPreview: async () => [],
        onComposerDocumentChange: noop,
        onOpenContextMenu: noop,
        onOpenThread: noop,
        onRedactMessage: noop,
        onReply: noop,
        onRescheduleScheduledSend: noop,
        onResultSelect: noop,
        onScheduleSend: noop,
        onSendText: noop,
        onSetLocalUserAlias: noop,
        onUnpinPinnedEvent: noop,
        onOpenPeople: noop,
        onOpenThreads: noop,
        onToggleRoomInfo: noop
      });
    const { rerender } = render(renderPane(snapshot));

    const threadsButton = screen.getByRole("button", { name: "Threads · Thread unread · 3" });
    expect(threadsButton.getAttribute("data-count")).toBe("3");
    expect(threadsButton.hasAttribute("data-live-count")).toBe(false);
    expect(threadsButton.hasAttribute("data-mention-count")).toBe(false);

    const read = structuredClone(snapshot);
    read.state.domain.rooms[0].thread_unread_count = 0;
    rerender(renderPane(read));
    expect(screen.getByRole("button", { name: "Threads" }).hasAttribute("data-count")).toBe(false);

    const switched = structuredClone(snapshot);
    switched.state.domain.rooms.push({ ...switched.state.domain.rooms[0], room_id: "!other:example.invalid", thread_unread_count: 104 });
    switched.state.ui.timeline.room_id = "!other:example.invalid";
    rerender(renderPane(switched));
    expect(screen.getByRole("button", { name: "Threads · Thread unread · 104" }).getAttribute("data-count")).toBe("99+");
  });
});

function makeSnapshot(): DesktopSnapshot {
  return {
    state: {
      schema_version: 8,
      domain: {
        session_lock_reason: null,
        session: {
          kind: "ready",
          homeserver: "https://example.invalid",
          user_id: "@user:example.invalid",
          device_id: "DEVICE"
        },
        secure_backup_gate: { kind: "ready" },
        conversation_access: { readable: true, listAuthoritative: true, sendAdmitted: true },
        current_session_status: { status: "idle" },
        device_cleanup: { kind: "idle" },
        auth: { kind: "unknown" },
        settings: {
          values: {
            locale: { language_tag: null, text_direction: "auto" },
            appearance: { theme: "system", density: "comfortable" },
            typography: { font: "system", emoji: "system" },
            keyboard: { composer_send_shortcut: "enter" },
            composer: { math_mode: true, recent_emojis: [] },
            quick_reactions: { reactions: null },
            gif_picker: { enabled: false, provider: "giphy", rating: "pg" },
            notifications: {
              desktop_notifications: true,
              sound: true,
              badges: true,
              message_previews: true,
              send_read_receipts: true,
              send_typing_notifications: true
            },
            delivery: {
              sinks: []
            },
            display: {
              code_block_wrap: true,
              hide_redacted: false,
              show_room_and_member_changes: true,
              url_previews_enabled: true,
              encrypted_url_previews_enabled: false
            },
            window: { close_to_tray: true },
            webview: { clear_memory_cache_hourly: true },
            room_history: { inactive_room_capacity: 20 },
            updates: { auto_check: true, include_prereleases: false },
            mcp: { enabled: true, allowed_senders: { added: [], removed: [] } },
            agent_accounts: { accounts: {} },
            media: {
              image_upload_compression_policy: {
                threshold_bytes: 1048576,
                threshold_long_edge: 2560,
                target_long_edge: 2048,
                quality_percent: 82
              }
            },
            search_crawler: {
              speed: "standard",
              include_media_captions: true,
              include_filenames: true
            },
            thread_list_order: { kind: "latestReply" },
            room_list_sort: { kind: "activity" },
            sidebar: {
              category: "rooms",
              collapsed: { favourites: false, low_priority: false, not_joined: false }
            },
            legacy_frontend_preferences_imported: false
          },
          persistence: { kind: "idle" }
        },
        link_preview_settings: { room_overrides: {} },
        room_preferences: { rooms: {} },
        locale_profile: {
          lang: "en",
          dir: "ltr",
          catalog_locale: "en",
          pseudo_locale: "none",
          platform: "linux",
          modifier_labels: { primary: "Ctrl" }
        },
        typography_profile: {
          font: "system",
          emoji: "system",
          platform: "linux",
          font_asset: "systemFallback",
          emoji_asset: "systemFallback"
        },
        quick_reactions_profile: {
          reactions: ["\u{1F44D}\uFE0F", "\u2705\uFE0F", "\u{1F602}", "\u2764\uFE0F", "\u{1F389}", "\u{1F440}"],
          is_customized: false
        },
        profile: {
          own: { display_name: null, avatar: null },
          users: {
            "@alpha-user:example.invalid": {
              user_id: "@alpha-user:example.invalid",
              display_name: "Alpha User",
              display_label: "Alpha User",
              original_display_label: "Alpha User",
              mention_search_terms: ["alpha", "@alpha-user:example.invalid"],
              avatar: null
            }
          },
          room_users: {},
          local_aliases: {},
          local_alias_update: { kind: "idle" },
          ignored_user_ids: [],
          ignored_user_update: { kind: "idle" },
          update: { kind: "idle" }
        },
        space_children: { selected_space_id: null, generation: 0, children: [], load: { kind: "idle" } },
        space_members: {
          selected_space_id: null,
          generation: 0,
          space_joined: [],
          space_invited: [],
          child_room_only: [],
          child_room_count: 0,
          complete_child_room_count: 0,
          incomplete_child_room_count: 0,
          power_levels_revision: null,
          can_edit_roles: false,
          operation: { kind: "idle" }
        },
        sync: "running",
        spaces: [
          {
            space_id: "!space-alpha:example.invalid",
            raw_name: null,
            display_name: "Alpha Space",
            avatar: null,
            join_rule: null,
            topic: null,
            child_room_ids: ["!room-alpha:example.invalid"],
            parent_side_child_room_ids: ["!room-alpha:example.invalid"]
          }
        ],
        rooms: [
          {
            room_id: "!room-alpha:example.invalid",
            display_name: "Alpha Room",
            display_label: "Alpha Room",
            original_display_label: "Alpha Room",
            avatar: null,
            is_dm: false,
            dm_user_ids: [],
            tags: { favourite: null, low_priority: null },
            unread_count: 0,
            parent_space_ids: ["!space-alpha:example.invalid"],
            dm_space_ids: [],
            is_encrypted: false,
            joined_members: 2
          },
          {
            room_id: "!room-beta:example.invalid",
            display_name: "Beta DM",
            display_label: "Beta User",
            original_display_label: "Beta User",
            avatar: null,
            is_dm: true,
            dm_user_ids: ["@beta-user:example.invalid"],
            tags: { favourite: null, low_priority: null },
            unread_count: 1,
            parent_space_ids: [],
            dm_space_ids: ["!space-alpha:example.invalid"],
            is_encrypted: true
          }
        ],
        invites: [],
        room_interactions: {},
        room_notification_settings: {},
        account_management_url: null,
        account_management: { kind: "idle" },
        account_notifications: {
          load: { kind: "notLoaded" },
          snapshot: null,
          pending_email: null,
          operation: { kind: "idle" }
        },
        saved_messages: {
          load: { kind: "idle" },
          items: [],
          operation: { kind: "idle" },
          pending_mutations: []
        },
        image_packs: {
          load: { kind: "idle" },
          room_packs: {},
          thumbnails: {},
          operation: { kind: "idle" },
          pending_mutations: [],
          resolved: {
            default: { emoticon_sections: [], sticker_sections: [], mxc_lookup: {} },
            by_room: {}
          }
        },
        gif_picker: {
          api_key_configured: false,
          key_mutation: { kind: "idle" },
          search: { kind: "idle" },
          media_cache: {}
        },
        notification_delivery: { sinks: [], presets: [] },
        contact_security: { user_id: null, load: { kind: "idle" }, summary: null, verification_busy: false },
        sender_device_advisories: { rooms: {} },
        account_management_capabilities: { change_password: { kind: "unknown" }, deactivate_account: { kind: "unknown" }, sign_out_other_sessions: { kind: "unknown" } },
        soft_logout_reauth: { kind: "idle" },
        qr_login: { kind: "idle" },
        directory: {
        query: { kind: "closed" },
        preview: { kind: "closed" },
        join: { kind: "idle" },
      },
        room_management: { selected_room_id: null, settings: null, operation: { kind: "idle" } },
        mention_candidates: { targets: [] },
        activity: { kind: "closed" },
        thread_attention: { kind: "closed" },
        search: { kind: "closed" },
        search_crawler: { rooms: {}, last_active: null },
        live_signals: { rooms: {}, presence: {} },
        e2ee_trust: {
          verification: { kind: "idle" },
          cross_signing: { kind: "unknown" },
          key_backup: { kind: "unknown" },
          identity_reset: { kind: "idle" },
          key_management: {
            room_key_export: { kind: "idle" },
            room_key_import: { kind: "idle" },
            secure_backup_setup: { kind: "idle" },
            passphrase_change: { kind: "idle" }
          },
          devices: [],
          unverified_own_sessions_alert: null,
          key_upload: "idle"
        },
        local_encryption: { kind: "unknown" },
        native_attention: {
          summary: {
            unread_count: 0,
            highlight_count: 0,
            badge_count: 0,
            candidate: null,
            capabilities: {
              notifications: "unknown",
              badge: "unknown",
              overlay_icon: "unknown",
              sound: "unknown",
              tray: "unknown",
              activation: "unknown"
            }
          },
          dispatch: { kind: "idle" }
        },
        cjk_text_policy: {
          japanese_catalog: {
            catalog_locale: "en",
            complete: true,
            missing_message_ids: []
          },
          normalization: {
            form: "nfkc",
            width_fold: true,
            kana_fold: true
          },
          collation: {
            locale: "ja",
            numeric: true,
            case_first: null
          }
        }
      },
      ui: {
        navigation: {
          active_space_id: "!space-alpha:example.invalid",
          active_room_id: "!room-alpha:example.invalid",
          home_selection: { kind: "activity" },
          space_local_presentations: {},
          legacy_frontend_preferences_imported: false,
          event_navigation: { kind: "idle" }
        },
        room_list: {
          readiness: { kind: "ready", source: "cache", generation: 0 },
          active_filter: { kind: "rooms" },
          sort: { kind: "activity" },
          items: []
        },
        timeline: {
          room_id: "!room-alpha:example.invalid",
          is_subscribed: true,
          is_paginating_backwards: false,
          composer: { accepted_submission_ids: [], pending_transaction_id: null, draft_revision: COMPOSER_DRAFT_REVISION_ZERO, last_accepted_clear_revision: COMPOSER_DRAFT_REVISION_ZERO, draft: "hello", document: { version: 2, inlines: [{ kind: "text", text: "hello" }] }, mode: "Plain" },
          submission_registry: { accepted_submission_ids: [], settled_submission_ids: [] },
          scheduled_send_capability: "unknown",
          scheduled_sends: [],
          staged_uploads: [],
          media_gallery: [],
          media_gallery_pagination: "idle",
          media_downloads: {}, reply_quote_thumbnails: {},
          continuity: { kind: "unknown" }
        },
        thread: {
          kind: "open",
          room_id: "!room-alpha:example.invalid",
          root_event_id: "$thread-root:example.invalid",
          intent: "existingThread",
          is_subscribed: true,
          composer: { accepted_submission_ids: [], pending_transaction_id: null, draft_revision: COMPOSER_DRAFT_REVISION_ZERO, last_accepted_clear_revision: COMPOSER_DRAFT_REVISION_ZERO, draft: "", document: { version: 2, inlines: [] }, mode: "Plain" },
          staged_uploads: []
        },
        focused_context: { kind: "closed" },
        files_view: { kind: "closed" }, history_export: { kind: "idle" },
        threads_list: { kind: "closed" },
        scheduled_sends_list: { kind: "closed" },
        errors: [],
        basic_operation: { kind: "idle" },
        room_address_availability: { kind: "idle" }
      }
    },
    sidebar: {
      active_space_id: "!space-alpha:example.invalid",
      account_home: {
        display_name: "Home",
        unread_count: 0,
        highlight_count: 0,
        invite_count: 0,
        attention_count: 0,
        is_active: true
      },
      space_rail: [
        {
          space_id: "!space-alpha:example.invalid",
          display_name: "Alpha Space",
          avatar: null,
          unread_count: 0,
          highlight_count: 0,
          is_active: true,
          leave_candidates: []
        }
      ],
      space_rooms: [
        {
          room_id: "!room-alpha:example.invalid",
          display_name: "Alpha Room",
          avatar: null,
          tags: { favourite: null, low_priority: null },
          unread_count: 0,
          highlight_count: 0
        }
      ],
      not_joined_space_rooms: [],
      global_dms: [
        {
          room_id: "!room-beta:example.invalid",
          display_name: "Beta User",
          avatar: null,
          tags: { favourite: null, low_priority: null },
          unread_count: 1,
          highlight_count: 0
        }
      ],
      space_unread_count: 0,
      dm_unread_count: 1,
      space_highlight_count: 0,
      dm_highlight_count: 0,
      sections: { favourites: [], rooms: [], people: [], low_priority: [], not_joined: [] }
    },
    timeline: [
      {
        room_id: "!room-alpha:example.invalid",
        event_id: "$event-alpha:example.invalid",
        sender: "@alpha-user:example.invalid",
        timestamp_ms: 1710000000000,
        body: "Hello world",
        attachment_filename: null,
        reply_count: 0
      }
    ],
    thread: {
      room_id: "!room-alpha:example.invalid",
      root_event_id: "$thread-root:example.invalid",
      replies: [
        {
          room_id: "!room-alpha:example.invalid",
          root_event_id: "$thread-root:example.invalid",
          event_id: "$thread-reply:example.invalid",
          sender: "@alpha-user:example.invalid",
          timestamp_ms: 1710000001000,
          body: "Reply"
        }
      ]
    }
  } as DesktopSnapshot;
}

function noopTimelineTransport(): TimelineTransport {
  return {
    listenCoreEvents: () => () => undefined,
    paginateBackwards: async () => undefined,
    sendReaction: async () => undefined,
    retrySend: async () => undefined,
    cancelSend: async () => undefined,
    redactReaction: async () => undefined,
    sendReadReceipt: async () => undefined,
    setFullyRead: async () => undefined,
    setTyping: async () => undefined,
    editMessage: async () => undefined,
    redactMessage: async () => undefined,
    pinEvent: async () => undefined,
    unpinEvent: async () => undefined,
    downloadMedia: async () => undefined,
    downloadAvatarThumbnail: async () => undefined,
    loadMessageSource: async () => undefined,
    requestRoomKey: async () => undefined,
    forwardMessage: async () => undefined,
    loadLinkPreviews: async () => undefined,
    hideLinkPreview: async () => undefined,
    observeViewport: async () => undefined,
    openAtTimestamp: async () => undefined
  };
}
