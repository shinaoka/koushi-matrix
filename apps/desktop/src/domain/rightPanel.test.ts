import { describe, expect, test } from "vitest";
import { COMPOSER_DRAFT_REVISION_ZERO } from "./composerDraftRevision";

import {
  effectiveRightPanelModeForSnapshot,
  rightPanelIntentForContextMenuAction,
  rightPanelModeForEventNavigation,
  rightPanelModeForSearchQuery,
  roomOrSpaceForPeoplePanelScope,
  threadPaneIdentityForActiveRoom
} from "./rightPanel";
import type {
  DesktopSnapshot,
  EventNavigationSource,
  RoomSummary,
  SpaceSummary
} from "./types";

describe("right panel context menu routing", () => {
  test("routes room and Space menu actions through selection plus panel mode", () => {
    expect(
      rightPanelIntentForContextMenuAction(
        { kind: "room", roomId: "!room-a:example.invalid" },
        "openRoomInfo"
      )
    ).toEqual({ mode: "roomInfo", selectRoomId: "!room-a:example.invalid" });

    expect(
      rightPanelIntentForContextMenuAction(
        { kind: "space", spaceId: "!space-a:example.invalid" },
        "openSpaceInfo"
      )
    ).toEqual({ mode: "spaceInfo", selectSpaceId: "!space-a:example.invalid" });
  });

  test("routes account menu actions to account settings panels", () => {
    expect(
      rightPanelIntentForContextMenuAction({ kind: "account" }, "openUserSettings")
    ).toEqual({ mode: "userSettings" });
    expect(
      rightPanelIntentForContextMenuAction({ kind: "account" }, "openKeyboardSettings")
    ).toEqual({ mode: "keyboardSettings" });
  });

  test("does not invent panel switches for open and search-only actions", () => {
    expect(
      rightPanelIntentForContextMenuAction(
        { kind: "room", roomId: "!room-a:example.invalid" },
        "searchInRoom"
      )
    ).toEqual({ selectRoomId: "!room-a:example.invalid", focusSearch: true });
    expect(
      rightPanelIntentForContextMenuAction(
        { kind: "message", roomId: "!room-a:example.invalid", eventId: "$event-a" },
        "openRoomInfo"
      )
    ).toBeNull();
  });

  test("opens a search context panel only for non-empty searches", () => {
    expect(rightPanelModeForSearchQuery(" Alpha ")).toBe("search");
    expect(rightPanelModeForSearchQuery("   ")).toBeNull();
  });

  test("maps each anchored event-navigation source to its panel", () => {
    for (const current of ["closed", "thread", "search", "pinned"] as const) {
      expect(rightPanelModeForEventNavigation("activity", current)).toBe("closed");
      expect(rightPanelModeForEventNavigation("notification", current)).toBe("closed");
      expect(rightPanelModeForEventNavigation("search", current)).toBe("search");
      expect(rightPanelModeForEventNavigation("pinned", current)).toBe("pinned");
    }
  });

  test("keeps the current panel for a reply-quote jump except a focused context (#1667)", () => {
    for (const current of ["closed", "thread", "search", "roomInfo"] as const) {
      expect(rightPanelModeForEventNavigation("replyQuote", current)).toBe(current);
    }
    expect(rightPanelModeForEventNavigation("replyQuote", "focusedContext")).toBe("closed");
    expect(
      rightPanelModeForEventNavigation("futureSource" as EventNavigationSource, "thread")
    ).toBe("thread");
  });

  test("resolves People/Profile context from an explicit room or Space scope", () => {
    const room = roomSummary("!room-a:example.invalid", "Room A");
    const space = spaceSummary("!space-a:example.invalid", "Space A");

    expect(
      roomOrSpaceForPeoplePanelScope(
        { kind: "space", spaceId: space.space_id },
        room,
        space,
        [room],
        [space]
      )
    ).toBe(space);

    expect(
      roomOrSpaceForPeoplePanelScope(
        { kind: "room", roomId: room.room_id },
        room,
        space,
        [room],
        [space]
      )
    ).toBe(room);

    expect(roomOrSpaceForPeoplePanelScope(null, room, space, [room], [space])).toBe(room);
  });

  test("#1854: identifies only the thread pane of the active room", () => {
    const snapshot = snapshotForPanelMode("ready", true);

    // No active room yet: a pane from another room must not be revealed.
    expect(threadPaneIdentityForActiveRoom(snapshot)).toBeNull();

    snapshot.state.ui.navigation.active_room_id = "!room:example";
    expect(threadPaneIdentityForActiveRoom(snapshot)).toBe("!room:example\u0000$event");

    snapshot.state.ui.navigation.active_room_id = "!other:example";
    expect(threadPaneIdentityForActiveRoom(snapshot)).toBeNull();

    snapshot.state.ui.navigation.active_room_id = "!room:example";
    snapshot.state.ui.thread = { kind: "closed" };
    expect(threadPaneIdentityForActiveRoom(snapshot)).toBeNull();
  });

  test("forces recovery mode only while recovery is required", () => {
    const snapshot = snapshotForPanelMode("needsRecovery", false);

    expect(effectiveRightPanelModeForSnapshot("roomInfo", snapshot)).toBe("recovery");
    expect(
      effectiveRightPanelModeForSnapshot(
        "search",
        snapshotForPanelMode("recovering", true)
      )
    ).toBe("recovery");
    expect(effectiveRightPanelModeForSnapshot("roomInfo", snapshotForPanelMode("ready", false))).toBe(
      "roomInfo"
    );
  });

  test("closes scheduled messages when the Rust projection is closed", () => {
    expect(
      effectiveRightPanelModeForSnapshot("scheduledMessages", snapshotForPanelMode("ready", false))
    ).toBe("closed");

    const open = snapshotForPanelMode("ready", false);
    open.state.ui.scheduled_sends_list = {
      kind: "open",
      scope: { kind: "home" },
      capability: "unknown",
      items: []
    };
    expect(effectiveRightPanelModeForSnapshot("scheduledMessages", open)).toBe(
      "scheduledMessages"
    );
  });

  test("closes missing thread mode without affecting other ready panels", () => {
    expect(effectiveRightPanelModeForSnapshot("thread", snapshotForPanelMode("ready", false))).toBe(
      "closed"
    );
    expect(effectiveRightPanelModeForSnapshot("thread", snapshotForPanelMode("ready", true))).toBe(
      "thread"
    );
    expect(effectiveRightPanelModeForSnapshot("search", snapshotForPanelMode("ready", false))).toBe(
      "search"
    );
    expect(effectiveRightPanelModeForSnapshot("pinned", snapshotForPanelMode("ready", false))).toBe(
      "pinned"
    );
  });
});

function roomSummary(roomId: string, label: string): RoomSummary {
  return {
    room_id: roomId,
    display_name: label,
    display_label: label,
    original_display_label: label,
    avatar: null,
    is_dm: false,
    dm_user_ids: [],
    tags: { favourite: null, low_priority: null },
    unread_count: 0,
    highlight_count: 0,
    parent_space_ids: [],
    dm_space_ids: [],
    is_encrypted: false
  };
}

function spaceSummary(spaceId: string, label: string): SpaceSummary {
  return {
    space_id: spaceId,
    raw_name: null,
    display_name: label,
    avatar: null,
    join_rule: null,
    topic: null,
    child_room_ids: [],
    parent_side_child_room_ids: []
  };
}

function snapshotForPanelMode(
  sessionKind: "ready" | "needsRecovery" | "recovering",
  hasThread: boolean
): Pick<DesktopSnapshot, "state" | "thread"> {
  return {
    state: {
      schema_version: 8,
      domain: {
        session_lock_reason: null,
        session:
          sessionKind === "ready"
            ? {
                kind: "ready",
                homeserver: "https://example.invalid",
                user_id: "@user:example.invalid",
                device_id: "DEVICE"
              }
            : sessionKind === "needsRecovery"
              ? {
                  kind: "needsRecovery",
                  user_id: "@user:example.invalid",
                  recovery_methods: ["recoveryKey"]
                }
              : { kind: "recovering" },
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
          users: {},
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
        sync: "stopped",
        spaces: [],
        rooms: [],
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
        thread_attention: hasThread
          ? {
              kind: "tracking",
              room_id: "!room:example",
              root_event_id: "$event",
              notification_count: 0,
              highlight_count: 0,
              live_event_marker_count: 0
            }
          : { kind: "closed" },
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
          active_space_id: null,
          active_room_id: null,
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
          room_id: null,
          is_subscribed: false,
          is_paginating_backwards: false,
          composer: { accepted_submission_ids: [], pending_transaction_id: null, draft_revision: COMPOSER_DRAFT_REVISION_ZERO, last_accepted_clear_revision: COMPOSER_DRAFT_REVISION_ZERO, draft: "", document: { version: 2, inlines: [] }, mode: "Plain" },
          submission_registry: { accepted_submission_ids: [], settled_submission_ids: [] },
          scheduled_send_capability: "unknown",
          scheduled_sends: [],
          staged_uploads: [],
          media_gallery: [],
          media_gallery_pagination: "idle",
          media_downloads: {}, reply_quote_thumbnails: {},
          continuity: { kind: "unknown" }
        },
        thread: hasThread
          ? {
              kind: "open",
              room_id: "!room:example",
              root_event_id: "$event",
              intent: "existingThread",
              is_subscribed: true,
              composer: {
                accepted_submission_ids: [],
                pending_transaction_id: null,
                draft_revision: COMPOSER_DRAFT_REVISION_ZERO,
                last_accepted_clear_revision: COMPOSER_DRAFT_REVISION_ZERO,
                draft: "",
                document: { version: 2, inlines: [] },
                mode: "Plain"
              },
              staged_uploads: []
            }
          : { kind: "closed" },
        focused_context: { kind: "closed" },
        files_view: { kind: "closed" }, history_export: { kind: "idle" },
        threads_list: { kind: "closed" },
        scheduled_sends_list: { kind: "closed" },
        errors: [],
        basic_operation: { kind: "idle" },
        room_address_availability: { kind: "idle" }
      }
    },
    // Production always sends the legacy top-level thread as null; the open/closed
    // decision must come from state.thread, never this placeholder.
    thread: null
  };
}
