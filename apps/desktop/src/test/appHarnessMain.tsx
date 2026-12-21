/**
 * Playwright harness entry: mounts the FULL <App /> over a recording mock
 * Tauri IPC transport, so the headless-Chromium spec
 * (the e2e feature specs) can prove that the Task 5 UI drives the
 * right Tauri COMMAND NAMES (create_room, create_space,
 * accept_invite, invite_user, start_direct_message,
 * set_composer_reply_target, send_reply, edit_message).
 *
 * Loaded only by appHarness.html (never part of the production index.html
 * bundle). No Tauri process, no network: everything flows through
 * TauriIpcMock via Tauri's official `mockIPC` (which installs
 * window.__TAURI_INTERNALS__ so isTauriRuntime() is true and the App selects
 * TauriDesktopApi → invoke()).
 *
 * CRITICAL ORDERING: appRuntime's DesktopApi selection and the
 * tauriTimelineTransport constant both run at App MODULE-LOAD time and snapshot
 * isTauriRuntime().
 * So the mock + window.__harness must be installed BEFORE the App module is
 * imported. We therefore set everything up first and dynamically import the
 * App only afterwards.
 */

import { createRoot } from "react-dom/client";
import { flushSync } from "react-dom";
import { mockIPC, mockWindows } from "@tauri-apps/api/mocks";
import { emit } from "@tauri-apps/api/event";

import type {
  CoreEventPayload,
  ReceiptSourceRef,
  ReaderRow,
  StateUpdateEnvelope,
  TimelineItem,
  ViewDelivery
} from "../domain/coreEvents";
import { roomTimelineKey } from "../domain/coreEvents";
import type { DesktopNotificationActivation } from "../domain/desktopNotification";
import { applyDeltaToState, useAppStore } from "../domain/appStore";
import { probeAvifDecodeSupport } from "../backend/imageDecodeSupport";
import {
  SNAPSHOT_SCHEMA_VERSION,
  type ActivityTab,
  type ComposerTarget,
  type ComposerDocument,
  type ComposerKeyEvent,
  type ComposerResolverOptions,
  type ComposerResolvedAction,
  type ComposerMode,
  type ComposerSurface,
  type DesktopSnapshot,
  type DesktopUpdateState,
  type McpAssistantsState,
  type E2eeTrustState,
  type AccountTabsSnapshot,
  type LocaleDisplayProfile,
  type LocaleSettings,
  type NavigationPreferenceUpdate,
  type NotificationDeliverySinkState,
  type NotificationSinkSettings,
  type RoomNotificationMode,
  type RoomNotificationSettings,
  type StageUploadBytesRequestItem,
  type AgentAccounts,
  type SettingsPatch,
  type SettingsState,
  type SidebarScopeSettings,
  type SidebarSectionKind,
  type StagedUploadItem,
  type StagedUploadOutputSelection,
  type StagedUploadCompressionChoice
} from "../domain/types";
import { TauriIpcMock, type IpcInvocation } from "./tauriIpcMock";
import { conversationAccessFixture } from "./conversationAccessFixture";
import { withSectionBounds } from "./withSectionBounds";
import {
  notificationConsentForCurrent,
  notificationContentConsented
} from "../domain/notificationDelivery";
import { documentFromText, plainBodyFromDocument } from "../domain/composerDocument";
import { avatarInitial } from "../app/uiShared";
import {
  COMPOSER_DRAFT_REVISION_ZERO,
  compareComposerDraftRevisions,
  nextComposerDraftRevision
} from "../domain/composerDraftRevision";
import type { ComposerDraftRevision, HistoryExportScope } from "../domain/types";
import type { ComposerDraftLeaseSnapshot } from "../domain/composerDraftLifecycle";
import "../styles.css";

const CORE_EVENT_NAME = "koushi-desktop://event";
const STATE_UPDATE_EVENT_NAME = "koushi-desktop://state-update";

// Identity used across the ready snapshot, timeline key, and CoreEvents.
const HOMESERVER = "https://harness.example.invalid";
const USER_ID = "@harness-user:example.invalid";
const DEVICE_ID = "HARNESSDEVICE";
const SPACE_ID = "!harness-space:example.invalid";
const ROOM_ID = "!harness-room:example.invalid";
const ROOM_NAME = "Harness Room";
const SPACE_NAME = "Harness Space";
const SEED_EVENT_ID = "$seed-event:example.invalid";

function roleOptionsForHarnessResponse(powerLevel: number) {
  const options = [
    { power_level: 0, role: "user" as const, requires_confirmation: powerLevel >= 100 },
    { power_level: 50, role: "moderator" as const, requires_confirmation: powerLevel >= 100 },
    { power_level: 100, role: "administrator" as const, requires_confirmation: true }
  ];
  return options.filter((option) => option.power_level !== powerLevel);
}

// The control surface exposed on window for the Playwright spec. We do NOT
// augment the global Window interface here: src/test/harnessMain.tsx already
// declares a (narrower) window.__harness for the timeline harness, and two
// conflicting global augmentations would break `tsc`. Each harness HTML loads
// exactly one entry module, so a local interface + a single assignment cast is
// sufficient and keeps the two harnesses independent.
interface AppHarnessControl {
  /** Raw Tauri calls, including transport metadata such as accountTabId. */
  invocations(): readonly IpcInvocation[];
  /** Command arguments without transport metadata, for behavior assertions. */
  invocationsOf(command: string): IpcInvocation[];
  clearInvocations(): void;
  /** #2545/#2605: the fake Core's live display demand. */
  displayDemandCounts(): {
    views: number;
    liveGrants: number;
    grantedSources: string[];
    totalEntries: number;
    entriesByPurpose: Record<string, number | undefined>;
    viewsBySurface: Record<string, number | undefined>;
    entries: Array<{
      surface: string;
      row: string;
      slot: string;
      purpose: string;
      source_event_id: string;
    }>;
  };
  invoke(command: string, args?: Record<string, unknown>): Promise<unknown>;
   
  setCommandResponse(command: string, response: any): void;
  deferCommand(command: string): void;
  resolveDeferredCommand(command: string, index: number, value: unknown): void;
  rejectDeferredCommand(command: string, index: number): void;
  setNextTextSendPendingBody(body: string): void;
  /** Test-only: report `consumedDraft: true` for the next prepared send (#1204). */
  setPreparedSendConsumesDraft(value: boolean): void;
  setSnapshot(snapshot: DesktopSnapshot): void;
  /** Mount or unmount the synthetic shell for resource lifecycle cycles. */
  mountApp(): void;
  unmountApp(): void;
  pushCoreEvent(event: CoreEventPayload): Promise<void>;
  pushDesktopMenu(action: string): Promise<void>;
  pushNotificationActivation(activation: DesktopNotificationActivation): Promise<void>;
  pushAccountTabs(snapshot: AccountTabsSnapshot): Promise<void>;
  pushDesktopUpdate(state: DesktopUpdateState): Promise<void>;
  pushMcpAssistants(state: McpAssistantsState): Promise<void>;
  pushStateUpdate(envelope?: StateUpdateEnvelope): void;
  currentSnapshot(): DesktopSnapshot;
  /**
   * The generation the App's store has reached. A delta the store already
   * subsumes is dropped silently (#759), so a spec waits on this to prove the
   * update it pushed landed rather than being ignored (#984).
   */
  appStoreGeneration(): number | null;
  e2eeTrustSnapshot(): DesktopSnapshot;
  replyModeSnapshot(): DesktopSnapshot;
}

// ---------------------------------------------------------------------------
// Ready snapshot factory: a signed-in shell with one space, one selected
// room, and a populated composer mode (Plain by default). The timeline ROWS
// do NOT live here — in Tauri-runtime mode the App renders TimelineView from
// the CoreEvent stream, so the reply target is seeded via pushCoreEvent.
// ---------------------------------------------------------------------------

// A later launch after Rust already recorded the one-shot legacy settings
// import (#1035): `?legacySettingsImported=1` seeds that persisted flag.
function harnessLegacySettingsAlreadyImported(): boolean {
  return new URLSearchParams(window.location.search).get("legacySettingsImported") === "1";
}

const HARNESS_ROOM_HISTORY_STORAGE_KEY = "koushi-harness-room-history.v1";

function harnessPersistedRoomHistoryCapacity(): number {
  try {
    const raw = window.sessionStorage.getItem(HARNESS_ROOM_HISTORY_STORAGE_KEY);
    if (raw === null) {
      return 20;
    }
    const stored = Number(raw);
    return Number.isInteger(stored) && stored >= 0 && stored <= 200 ? stored : 20;
  } catch {
    return 20;
  }
}

function readySnapshot(
  overrides: {
    composerMode?: ComposerMode;
    basicOperation?: DesktopSnapshot["state"]["ui"]["basic_operation"];
    e2eeTrust?: E2eeTrustState;
    extraSpaces?: DesktopSnapshot["state"]["domain"]["spaces"];
    extraRailItems?: DesktopSnapshot["sidebar"]["space_rail"];
  } = {}
): DesktopSnapshot {
  const composerMode = overrides.composerMode ?? "Plain";
  const basicOperation = overrides.basicOperation ?? { kind: "idle" };
  const activeSpaceId = null;
  const spaces = [
    {
      space_id: SPACE_ID,
      raw_name: null,
      display_name: SPACE_NAME,
      avatar: null,
      join_rule: null,
      topic: null,
      child_room_ids: [ROOM_ID],
      parent_side_child_room_ids: [ROOM_ID]
    },
    ...(overrides.extraSpaces ?? [])
  ];
  const railItems = [
    {
      space_id: SPACE_ID,
      display_name: SPACE_NAME,
      avatar: null,
      unread_count: 0,
      highlight_count: 0,
      is_active: false,
      leave_candidates: [{
        room_id: ROOM_ID,
        display_name: ROOM_NAME,
        avatar: null,
        in_other_space: false
      }]
    },
    ...(overrides.extraRailItems ?? [])
  ];
  const rooms = [
    {
      room_id: ROOM_ID,
      display_name: ROOM_NAME,
      display_label: ROOM_NAME,
      original_display_label: ROOM_NAME,
      avatar: null,
      is_dm: false,
      dm_user_ids: [],
      tags: { favourite: null, low_priority: null },
      unread_count: 0,
      notification_count: 0,
      highlight_count: 0,
      parent_space_ids: [SPACE_ID],
      dm_space_ids: [],
      is_encrypted: false,
      latest_event: {
        event_id: SEED_EVENT_ID,
        is_redacted: false,
        relation_type: null,
        relation_event_id: null,
        sender_id: USER_ID,
        sender_label: "Harness User",
        sender_avatar: null,
        preview: "Seed message for reply target",
        timestamp_ms: 1_800_000_000_000
      },
      joined_members: 8
    }
  ];
  const invites = [{
    room_id: "!invite:example.invalid",
    display_name: "Harness Invite",
    avatar: null,
    topic: null,
    inviter_display_name: "Inviter",
    inviter_user_id: "@inviter:example.invalid",
    is_dm: false,
    is_space: false
  }];
  const sidebarRoom = {
    room_id: ROOM_ID,
    display_name: ROOM_NAME,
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
  const sidebar: DesktopSnapshot["sidebar"] = {
    active_space_id: activeSpaceId,
    account_home: {
      display_name: "Home",
      unread_count: 0,
      highlight_count: 0,
      invite_count: 1,
      attention_count: 1,
      is_active: activeSpaceId === null
    },
    space_rail: railItems,
    space_rooms: [sidebarRoom],
    not_joined_space_rooms: [],
    space_add_rooms: null,
    create_room_defaults: { visibility: "private", encrypted: true, invited_only: false },
    global_dms: [],
    space_unread_count: 0,
    dm_unread_count: 0,
    space_highlight_count: 0,
    dm_highlight_count: 0,
    sections: {
      favourites: [],
      rooms: [sidebarRoom],
      people: [],
      low_priority: [],
      not_joined: []
    }
  };
  return {
    state_generation: 0,
    state: {
        schema_version: SNAPSHOT_SCHEMA_VERSION,
        domain: {
          session: { kind: "ready", homeserver: HOMESERVER, user_id: USER_ID, device_id: DEVICE_ID },
          session_lock_reason: null,
          secure_backup_gate: { kind: "ready" },
          conversation_access: { readable: true, listAuthoritative: true, sendAdmitted: true },
          current_session_status: { status: "idle" },
          device_cleanup: { kind: "idle" },
          auth: { kind: "unknown" },
          settings: defaultSettingsState(),
          link_preview_settings: { room_overrides: {} },
          room_preferences: { rooms: {} },
          locale_profile: defaultLocaleDisplayProfile(),
          typography_profile: defaultTypographyDisplayProfile(),
          quick_reactions_profile: defaultQuickReactionsProfile(),
          profile: { own: { display_name: "Harness User", avatar: null }, users: {}, room_users: {}, local_aliases: {}, local_alias_update: { kind: "idle" }, ignored_user_ids: [], ignored_user_update: { kind: "idle" }, update: { kind: "idle" } },
          space_children: {
            selected_space_id: null,
            generation: 0,
            children: [],
            load: { kind: "idle" },
            can_edit_suggested: false,
            suggested_edit: { kind: "idle" },
            suggested_offer: { kind: "none" }
          },
          space_members: { selected_space_id: activeSpaceId, generation: 1, space_joined: [], space_invited: [], child_room_only: [], child_room_count: 0, complete_child_room_count: 0, incomplete_child_room_count: 0, power_levels_revision: null, can_edit_roles: false, operation: { kind: "idle" } },
          sync: "running",
          spaces, rooms, invites,
          invite_workflow: {
            query: { room_id: null, query: "", candidates: [], explicit_user_id: null },
            selected_targets: [],
            scope_plan: null,
            selected_scope: null,
            history_policy: null,
            operation: { kind: "idle" }
          },
          room_notification_settings: {}, room_interactions: {},
          account_management_url: "https://account.example.test/devices",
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
          notification_delivery: { sinks: [], presets: defaultNotificationDeliveryPresets() },
          contact_security: { user_id: null, load: { kind: "idle" }, summary: null, verification_busy: false },
          sender_device_advisories: { rooms: {} },
          account_management_capabilities: { change_password: { kind: "unknown" }, deactivate_account: { kind: "unknown" }, sign_out_other_sessions: { kind: "unknown" } },
          soft_logout_reauth: { kind: "idle" }, qr_login: { kind: "idle" },
          directory: {
        query: { kind: "closed" },
        preview: { kind: "closed" },
        join: { kind: "idle" },
          },
          room_management: { selected_room_id: null, settings: null, operation: { kind: "idle" } },
          mention_candidates: { targets: [] },
          activity: { kind: "closed" }, thread_attention: { kind: "closed" },
          search: { kind: "closed" }, search_crawler: { rooms: {}, last_active: null },
          live_signals: defaultLiveSignalsState(),
          e2ee_trust: overrides.e2eeTrust ?? defaultE2eeTrustState(),
          local_encryption: { kind: "unknown" },
          native_attention: defaultNativeAttentionState(),
          cjk_text_policy: defaultCjkTextPolicyState()
        },
        ui: {
          navigation: {
            active_space_id: activeSpaceId,
            active_room_id: ROOM_ID,
            home_selection: { kind: "activity" },
            space_local_presentations: {},
            legacy_frontend_preferences_imported: false,
            event_navigation: { kind: "idle" },
            last_room_by_space_id: {}
          },
          room_list: {
            readiness: { kind: "ready", source: "cache", generation: 0 },
            active_filter: { kind: "rooms" },
            sort: { kind: "activity" },
            items: [{ room_id: ROOM_ID, kind: "room" }]
          },
          timeline: { room_id: ROOM_ID, is_subscribed: true, is_paginating_backwards: false, composer: { accepted_submission_ids: [], pending_transaction_id: null, draft_revision: COMPOSER_DRAFT_REVISION_ZERO, last_accepted_clear_revision: COMPOSER_DRAFT_REVISION_ZERO, draft: "", document: { version: 2, inlines: [] }, mode: composerMode }, submission_registry: { accepted_submission_ids: [], settled_submission_ids: [] }, scheduled_send_capability: "unknown", scheduled_sends: [], staged_uploads: [], media_gallery: [], media_gallery_pagination: "idle", media_downloads: {}, reply_quote_thumbnails: {}, continuity: { kind: "unknown" } },
          thread: { kind: "closed" }, threads_list: { kind: "closed" }, scheduled_sends_list: { kind: "closed" }, focused_context: { kind: "closed" },
          files_view: { kind: "closed" }, history_export: { kind: "idle" }, errors: [], basic_operation: basicOperation,
          room_address_availability: { kind: "idle" }
        }
      },
      sidebar,
      timeline: [], thread: null
    };
}

function defaultSettingsState(): DesktopSnapshot["state"]["domain"]["settings"] {
  return {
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
        message_previews: false,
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
      room_history: { inactive_room_capacity: harnessPersistedRoomHistoryCapacity() },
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
      legacy_frontend_preferences_imported: harnessLegacySettingsAlreadyImported()
    },
    persistence: { kind: "idle" }
  };
}

function defaultE2eeTrustState(): DesktopSnapshot["state"]["domain"]["e2ee_trust"] {
  return {
    verification: { kind: "idle" },
    cross_signing: { kind: "unknown" },
    key_backup: { kind: "unknown" },
    identity_reset: { kind: "idle" },
    key_management: defaultE2eeKeyManagementState(),
    devices: [],
    unverified_own_sessions_alert: null,
    key_upload: "idle"
  };
}

function defaultE2eeKeyManagementState(): DesktopSnapshot["state"]["domain"]["e2ee_trust"]["key_management"] {
  return {
    room_key_export: { kind: "idle" },
    room_key_import: { kind: "idle" },
    secure_backup_setup: { kind: "idle" },
    passphrase_change: { kind: "idle" }
  };
}

function defaultLiveSignalsState(): DesktopSnapshot["state"]["domain"]["live_signals"] {
  return {
    rooms: {},
    presence: {}
  };
}

function defaultNativeAttentionState(): DesktopSnapshot["state"]["domain"]["native_attention"] {
  return {
    summary: {
      unread_count: 0,
      highlight_count: 0,
      badge_count: 0,
      alert_id: null,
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
  };
}

function defaultCjkTextPolicyState(): DesktopSnapshot["state"]["domain"]["cjk_text_policy"] {
  return {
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
  };
}

const SIDEBAR_SECTION_FIELD = {
  rooms: "rooms",
  dms: "dms",
  lowPriority: "low_priority"
} as const satisfies Record<SidebarSectionKind, keyof SidebarScopeSettings>;

function applySettingsPatch(
  values: DesktopSnapshot["state"]["domain"]["settings"]["values"],
  patch: SettingsPatch
): DesktopSnapshot["state"]["domain"]["settings"]["values"] {
  const sidebar = patch.sidebar ?? values.sidebar;
  const sidebarSection = patch.sidebar_section;
  const nextSidebar = sidebarSection
    ? (() => {
        const scope: SidebarScopeSettings = sidebar.scope_preferences?.[
          sidebarSection.scope
        ] ?? {
          rooms: { collapsed: false, sort: values.room_list_sort, expanded: false },
          dms: { collapsed: false, sort: values.room_list_sort, expanded: false }
        };
        // `SidebarSectionKind` is camelCase on the wire; the stored scope keys
        // are the snake_case Rust field names.
        const field = SIDEBAR_SECTION_FIELD[sidebarSection.section];
        const currentSection = scope[field] ?? {
          collapsed: false,
          sort: scope.rooms?.sort ?? values.room_list_sort,
          expanded: false
        };
        return {
          ...sidebar,
          scope_preferences: {
            ...sidebar.scope_preferences,
            [sidebarSection.scope]: {
              ...scope,
              [field]: {
                ...currentSection,
                ...(sidebarSection.collapsed === undefined
                  ? {}
                  : { collapsed: sidebarSection.collapsed }),
                ...(sidebarSection.sort === undefined ? {} : { sort: sidebarSection.sort }),
                ...(sidebarSection.expanded === undefined
                  ? {}
                  : { expanded: sidebarSection.expanded })
              }
            }
          }
        };
      })()
    : sidebar;
  return {
    locale: patch.locale ?? values.locale,
    appearance: patch.appearance ?? values.appearance,
    typography: patch.typography ?? values.typography,
    keyboard: patch.keyboard ?? values.keyboard,
    composer: patch.composer ?? values.composer,
    quick_reactions: patch.quick_reactions ?? values.quick_reactions,
    gif_picker: patch.gif_picker ?? values.gif_picker,
    notifications: patch.notifications ?? values.notifications,
    delivery: patch.delivery ?? values.delivery,
    display: patch.display ?? values.display,
    window: patch.window ?? values.window,
    webview: patch.webview ?? values.webview,
    room_history: patch.room_history
      ? {
          inactive_room_capacity: Math.min(
            200,
            Math.max(0, Math.trunc(patch.room_history.inactive_room_capacity))
          )
        }
      : values.room_history,
    updates: patch.updates ?? values.updates,
    // `mcp` in a patch carries only the switch; the allow-list has its own field (#2110).
    mcp: {
      ...values.mcp,
      ...(patch.mcp ?? {}),
      allowed_senders: patch.mcp_allowed_senders ?? values.mcp.allowed_senders
    },
    agent_accounts: applyAgentAccountPatch(values.agent_accounts, patch.agent_account),
    media: patch.media ?? values.media,
    search_crawler: patch.search_crawler ?? values.search_crawler,
    thread_list_order: patch.thread_list_order ?? values.thread_list_order,
    room_list_sort: patch.room_list_sort ?? values.room_list_sort,
    sidebar: nextSidebar,
    legacy_frontend_preferences_imported: values.legacy_frontend_preferences_imported
  };
}

function applyAgentAccountPatch(
  current: AgentAccounts,
  change: SettingsPatch["agent_account"]
): AgentAccounts {
  if (!change) return current;
  const accounts = { ...current.accounts };
  if (change.role) accounts[change.user_id] = change.role;
  else delete accounts[change.user_id];
  return { accounts };
}

function defaultLocaleDisplayProfile(): LocaleDisplayProfile {
  return resolveLocaleDisplayProfile({ language_tag: null, text_direction: "auto" });
}

/**
 * #1427: mirrors the relay presets Rust ships. The hosts are reserved names, not any real
 * provider's, because a fixture is not a place to advertise a live relay.
 */
function defaultNotificationDeliveryPresets(): DesktopSnapshot["state"]["domain"]["notification_delivery"]["presets"] {
  return [
    {
      id: "harness-implicit",
      label: "Harness Implicit",
      host: "smtp.example.invalid",
      port: 465,
      tls: "implicit",
      username_is_full_address: true,
      secret_hint: "settings.notificationDeliverySecretHint.gmail"
    },
    {
      id: "harness-starttls",
      label: "Harness STARTTLS",
      host: "relay.example.invalid",
      port: 587,
      tls: "startTls",
      username_is_full_address: false,
      secret_hint: "settings.notificationDeliverySecretHint.icloud"
    }
  ];
}

function defaultTypographyDisplayProfile(): DesktopSnapshot["state"]["domain"]["typography_profile"] {
  return resolveTypographyDisplayProfile({ font: "system", emoji: "system" });
}

const DEFAULT_QUICK_REACTIONS = [
  "\u{1F44D}\uFE0F",
  "\u2705\uFE0F",
  "\u{1F602}",
  "\u2764\uFE0F",
  "\u{1F389}",
  "\u{1F440}"
];

function defaultQuickReactionsProfile(): DesktopSnapshot["state"]["domain"]["quick_reactions_profile"] {
  return {
    reactions: [...DEFAULT_QUICK_REACTIONS],
    is_customized: false
  };
}

function resolveQuickReactionsProfile(
  values: DesktopSnapshot["state"]["domain"]["settings"]["values"]
): DesktopSnapshot["state"]["domain"]["quick_reactions_profile"] {
  if (values.quick_reactions.reactions !== null) {
    return {
      reactions: [...values.quick_reactions.reactions],
      is_customized: true
    };
  }
  const reactions: string[] = [];
  for (const emoji of values.composer.recent_emojis) {
    if (reactions.length === DEFAULT_QUICK_REACTIONS.length) break;
    if (!reactions.includes(emoji)) reactions.push(emoji);
  }
  const stripVs = (value: string) => value.replace(/[\uFE0E\uFE0F]/g, "");
  for (const fallback of DEFAULT_QUICK_REACTIONS) {
    if (reactions.length === DEFAULT_QUICK_REACTIONS.length) break;
    if (!reactions.some((existing) => stripVs(existing) === stripVs(fallback))) {
      reactions.push(fallback);
    }
  }
  return { reactions, is_customized: false };
}

function resolveTypographyDisplayProfile(
  typography: DesktopSnapshot["state"]["domain"]["settings"]["values"]["typography"]
): DesktopSnapshot["state"]["domain"]["typography_profile"] {
  return {
    font: typography.font,
    emoji: typography.emoji,
    platform: "linux",
    font_asset: typography.font === "inter" ? "bundledPreferred" : "systemFallback",
    emoji_asset: typography.emoji === "twemojiColr" ? "bundledPreferred" : "systemFallback"
  };
}

function resolveLocaleDisplayProfile(locale: LocaleSettings): LocaleDisplayProfile {
  const parsed = parseLocale(locale.language_tag);
  const pseudoLocale = parsed?.pseudo_locale ?? "none";
  const catalogLocale =
    pseudoLocale === "accented" || pseudoLocale === "bidi"
      ? "pseudo"
      : parsed && parsed.language !== "rtl"
        ? parsed.language
        : "en";
  const lang =
    pseudoLocale === "accented"
      ? "en-XA"
      : pseudoLocale === "bidi"
        ? "ar-XB"
        : catalogLocale === "pseudo"
          ? "en"
          : catalogLocale;
  const dir =
    locale.text_direction === "ltr" || locale.text_direction === "rtl"
      ? locale.text_direction
      : pseudoLocale === "bidi" || parsed?.direction === "rtl"
        ? "rtl"
        : "ltr";

  return {
    lang,
    dir,
    catalog_locale: catalogLocale,
    pseudo_locale: pseudoLocale,
    platform: "linux",
    modifier_labels: { primary: "Ctrl" }
  };
}

function parseLocale(
  rawTag: string | null
): {
  language: "en" | "ja" | "zh-Hans" | "zh-Hant" | "ko" | "rtl";
  direction: "ltr" | "rtl";
  pseudo_locale: "none" | "accented" | "bidi";
} | null {
  const normalized = rawTag?.trim().replaceAll("_", "-");
  if (!normalized) {
    return null;
  }
  const [primaryRaw, ...rest] = normalized.split("-");
  const primary = primaryRaw.toLowerCase();
  if (
    !/^[a-z]{2,3}$/.test(primary) ||
    rest.some((subtag) => subtag.toLowerCase() === "x")
  ) {
    return null;
  }
  if (!rest.every((subtag) => /^[a-z0-9]{1,8}$/i.test(subtag))) {
    return null;
  }
  const pseudo_locale =
    normalized.toLowerCase() === "en-xa"
      ? "accented"
      : normalized.toLowerCase() === "ar-xb"
        ? "bidi"
        : "none";

  if (primary === "en") {
    return { language: "en", direction: "ltr", pseudo_locale };
  }
  if (primary === "ja") {
    return { language: "ja", direction: "ltr", pseudo_locale };
  }
  if (primary === "ko") {
    return { language: "ko", direction: "ltr", pseudo_locale };
  }
  if (primary === "zh") {
    // Mirror of the Rust #1461 policy: script subtag, then TW/HK/MO region.
    const lower = rest.map((subtag) => subtag.toLowerCase());
    const script = lower.find((subtag) => subtag === "hans" || subtag === "hant");
    const traditional =
      script === "hant" || (!script && lower.some((subtag) => ["tw", "hk", "mo"].includes(subtag)));
    return { language: traditional ? "zh-Hant" : "zh-Hans", direction: "ltr", pseudo_locale };
  }
  if (["ar", "dv", "fa", "he", "ps", "sd", "ug", "ur", "yi"].includes(primary)) {
    return { language: "rtl", direction: "rtl", pseudo_locale };
  }
  return null;
}

function resolveComposerKeyActionFromSettings(
  sendShortcut: DesktopSnapshot["state"]["domain"]["settings"]["values"]["keyboard"]["composer_send_shortcut"],
  surface: ComposerSurface,
  keyEvent: ComposerKeyEvent,
  options: ComposerResolverOptions
): ComposerResolvedAction {
  void surface;
  if (keyEvent.is_composing) {
    return "commitImeCandidate";
  }
  if (keyEvent.key === "escape") {
    return options.autocomplete_open ? "closeAutocomplete" : "cancel";
  }
  if (keyEvent.key !== "enter") {
    return "noop";
  }
  if (keyEvent.modifiers.shift || keyEvent.modifiers.alt) {
    return "insertNewline";
  }
  if (options.autocomplete_open) {
    return "acceptAutocomplete";
  }
  const wantsSend =
    sendShortcut === "enter" ||
    (sendShortcut === "modEnter" && (keyEvent.modifiers.ctrl || keyEvent.modifiers.meta));
  if (!wantsSend) {
    return "insertNewline";
  }
  return options.send_enabled ? "send" : "noop";
}

// A reply-mode composer snapshot (composer.mode = Reply) used as the
// set_composer_reply_target response so the App sees Rust-shaped reply mode and
// routes to send_reply.
function replyModeSnapshot(): DesktopSnapshot {
  return readySnapshot({
    composerMode: { Reply: { in_reply_to_event_id: SEED_EVENT_ID } }
  });
}

function e2eeTrustFixture(): E2eeTrustState {
  return {
    verification: {
      kind: "requested",
      request_id: 9_001,
      target: {
        user_id: "redacted-trust-target",
        device_id: "TRUSTDEVICE"
      },
      initiator: "them"
    },
    cross_signing: { kind: "missing" },
    key_backup: { kind: "disabled" },
    identity_reset: { kind: "idle" },
    key_management: defaultE2eeKeyManagementState(),
    devices: [
      {
        user_id: USER_ID,
        device_id: DEVICE_ID,
        trust_level: "verified",
        display_name: null,
        last_seen_ts: null,
        is_current: true
      },
      {
        user_id: "redacted-trust-target",
        device_id: "TRUSTDEVICE",
        trust_level: "unverified",
        display_name: null,
        last_seen_ts: null,
        is_current: false
      }
    ],
    unverified_own_sessions_alert: null,
    key_upload: "idle"
  };
}

function e2eeTrustSnapshot(): DesktopSnapshot {
  return readySnapshot({ e2eeTrust: e2eeTrustFixture() });
}

// A snapshot where a freshly-created room/space is present + active, so the
// create dialog's success path (which closes on success) is exercised.
function afterCreateRoomSnapshot(): DesktopSnapshot {
  const snapshot = readySnapshot();
  const newRoomId = "!created-room:example.invalid";
  snapshot.state.domain.rooms.push({
    room_id: newRoomId,
    display_name: "Created Room",
    display_label: "Created Room",
    original_display_label: "Created Room",
    avatar: null,
    is_dm: false,
    dm_user_ids: [],
    tags: { favourite: null, low_priority: null },
    unread_count: 0,
    notification_count: 0,
    highlight_count: 0,
    parent_space_ids: [],
    dm_space_ids: [],
    is_encrypted: false
  });
  snapshot.state.ui.navigation.active_room_id = newRoomId;
  snapshot.state.ui.timeline.room_id = newRoomId;
  snapshot.sidebar.space_rooms.push({
    room_id: newRoomId,
    display_name: "Created Room",
    avatar: null,
    tags: { favourite: null, low_priority: null },
    unread_count: 0,
    highlight_count: 0
  });
  snapshot.sidebar.sections.rooms.push(snapshot.sidebar.space_rooms.at(-1)!);
  snapshot.state.ui.room_list.items?.push({ room_id: newRoomId, kind: "room" });
  return snapshot;
}

function afterCreateSpaceSnapshot(): DesktopSnapshot {
  const snapshot = readySnapshot();
  const newSpaceId = "!created-space:example.invalid";
  snapshot.state.domain.spaces.push({
    space_id: newSpaceId,
    raw_name: null,
    display_name: "Created Space",
    avatar: null,
    join_rule: null,
    topic: null,
    child_room_ids: [],
    parent_side_child_room_ids: []
  });
  snapshot.state.ui.navigation.active_space_id = newSpaceId;
  snapshot.sidebar.active_space_id = newSpaceId;
  snapshot.sidebar.space_rail.push({
    space_id: newSpaceId,
    display_name: "Created Space",
    avatar: null,
    unread_count: 0,
    highlight_count: 0,
    is_active: true,
    leave_candidates: []
  });
  return snapshot;
}

// ---------------------------------------------------------------------------
// Mock setup (BEFORE importing App)
// ---------------------------------------------------------------------------

const mock = new TauriIpcMock();
// #2545: Core holds a quote's thumbnail state only while a display grant does:
// the last grant drops it, and nothing publishes for an ungranted source, so a
// state that appeared while ungranted is gone when the source is demanded again.
function dropReplyQuoteThumbnailState(quotedEventId: string): void {
  const thumbnails = currentSnapshot.state.ui.timeline.reply_quote_thumbnails;
  if (!thumbnails || !(quotedEventId in thumbnails)) return;
  const { [quotedEventId]: _released, ...remaining } = thumbnails;
  setCurrentSnapshot({
    ...currentSnapshot,
    state: {
      ...currentSnapshot.state,
      ui: {
        ...currentSnapshot.state.ui,
        timeline: { ...currentSnapshot.state.ui.timeline, reply_quote_thumbnails: remaining }
      }
    }
  });
  harnessControl.pushStateUpdate();
}
mock.onQuoteReleased = (quotedEventId) => {
  queueMicrotask(() => dropReplyQuoteThumbnailState(quotedEventId));
};
mock.onQuoteDemanded = dropReplyQuoteThumbnailState;
const HARNESS_ACCOUNT_TAB_ID = "harness-account-tab";
function harnessAccountTabsSnapshot() {
  return {
    selectedTabId: HARNESS_ACCOUNT_TAB_ID,
    tabs: [{
      id: HARNESS_ACCOUNT_TAB_ID,
      accountKey: "harness-account",
      homeserver: HOMESERVER,
      displayName: USER_ID,
      avatarSourceRef: null,
      avatarMxcUri: null,
      status: "ready" as const,
      unreadCount: 0
    }],
    badgeCount: 0
  };
}
// Native confirmation dialogs are accepted by default in the unattended app
// harness. Individual dialog behavior belongs in focused unit tests; existing
// end-to-end flows should continue past an explicit destructive confirmation.
// A confirmation with a named action (#1504) settles as accepted only when the
// result is that action's label, so echo the requested OK label back.
mock.setCommandResponse(
  "plugin:dialog|message",
  (args: { buttons?: { OkCancelCustom?: [string, string] } | string } | undefined) =>
    typeof args?.buttons === "object" && args.buttons.OkCancelCustom
      ? args.buttons.OkCancelCustom[0]
      : "Ok"
);
mock.setCommandResponse("request_native_attention_notification_permission", true);
let currentSnapshot = withSectionBounds(readySnapshot());
let lastStateUpdateGeneration = currentSnapshot.state_generation ?? 0;

type HarnessReceiptReaderScope = {
  source: ReceiptSourceRef;
  rows: ReaderRow[];
  totalCount: number;
  delivered: boolean;
};
const receiptReaderScopes = new Map<string, HarnessReceiptReaderScope>();
let nextReceiptReaderScope = 0;

function receiptSourceRoomId(source: ReceiptSourceRef): string {
  const kind = source.key.kind;
  if ("Room" in kind) return kind.Room.room_id;
  if ("Thread" in kind) return kind.Thread.room_id;
  return kind.Focused.room_id;
}

function receiptReaderRows(source: ReceiptSourceRef): {
  rows: ReaderRow[];
  totalCount: number;
} {
  const roomSignals =
    currentSnapshot.state.domain.live_signals.rooms[receiptSourceRoomId(source)];
  // Issue #1255: read the summary for this source's own scope.
  const kind = source.key.kind;
  const summary =
    "Thread" in kind
      ? roomSignals?.thread_receipts_by_event?.[kind.Thread.root_event_id]?.[source.event_id]
      : "Focused" in kind
        ? roomSignals?.focused_receipts_by_event?.[kind.Focused.event_id]?.[source.event_id]
        : roomSignals?.receipts_by_event[source.event_id];
  const catalogLocale = currentSnapshot.state.domain.locale_profile.catalog_locale;
  const locale = catalogLocale === "pseudo" ? "en" : catalogLocale;
  const rows = (summary?.readers ?? []).map((reader): ReaderRow => {
    const displayLabel = (reader.display_name ?? reader.original_display_label) || reader.user_id;
    return {
      user_id: reader.user_id,
      display_label: displayLabel,
      original_display_label: reader.original_display_label,
      initials: avatarInitial(displayLabel),
      timestamp:
        reader.timestamp_ms === null
          ? null
          : { unix_ms: String(reader.timestamp_ms), locale },
      avatar: reader.avatar?.thumbnail ?? null
    };
  });
  return { rows, totalCount: summary?.total_count ?? rows.length };
}
mock.setCommandResponse(
  "settlement_snapshot",
  () => new Promise((resolve) => setTimeout(() => resolve(currentSnapshot), 0))
);
mock.setCommandResponse("resync_snapshot", () => currentSnapshot);
let nextGateFlowId = 80;
const preparedUploadBytes = new Map<string, number[]>();
let composerRendererGeneration = 0;
let nextComposerLeaseId = 0;
const composerLeases = new Map<
  string,
  {
    rendererGeneration: string;
    accountHomeserver: string;
    accountUserId: string;
    accountDeviceId: string;
    target: ComposerTarget;
  }
>();

function composerTargetKey(target: ComposerTarget): string {
  return target.kind === "main"
    ? `main:${target.room_id}`
    : `thread:${target.room_id}:${target.root_event_id}`;
}

function composerForTarget(target: ComposerTarget) {
  if (target.kind === "main") {
    return currentSnapshot.state.ui.timeline.room_id === target.room_id
      ? currentSnapshot.state.ui.timeline.composer
      : null;
  }
  const thread = currentSnapshot.state.ui.thread;
  return thread.kind === "open" &&
    thread.room_id === target.room_id &&
    thread.root_event_id === target.root_event_id
    ? thread.composer
    : null;
}

function preparedUploadKey(
  target: ComposerTarget,
  stagedId: string,
  variantId: string
): string {
  return `${composerTargetKey(target)}:${stagedId}:${variantId}`;
}

function stagedUploadsForTarget(
  snapshot: DesktopSnapshot,
  target: ComposerTarget
): StagedUploadItem[] | null {
  if (target.kind === "main") {
    return snapshot.state.ui.timeline.room_id === target.room_id
      ? snapshot.state.ui.timeline.staged_uploads
      : null;
  }
  const thread = snapshot.state.ui.thread;
  return thread.kind === "open" &&
    thread.room_id === target.room_id &&
    thread.root_event_id === target.root_event_id
    ? thread.staged_uploads ?? []
    : null;
}

function replaceStagedUploadsForTarget(
  snapshot: DesktopSnapshot,
  target: ComposerTarget,
  items: StagedUploadItem[]
): DesktopSnapshot {
  if (target.kind === "main") {
    if (snapshot.state.ui.timeline.room_id !== target.room_id) return snapshot;
    return {
      ...snapshot,
      state: {
        ...snapshot.state,
        ui: {
          ...snapshot.state.ui,
          timeline: { ...snapshot.state.ui.timeline, staged_uploads: items }
        }
      }
    };
  }
  const thread = snapshot.state.ui.thread;
  if (
    thread.kind !== "open" ||
    thread.room_id !== target.room_id ||
    thread.root_event_id !== target.root_event_id
  ) {
    return snapshot;
  }
  return {
    ...snapshot,
    state: {
      ...snapshot.state,
      ui: {
        ...snapshot.state.ui,
        thread: { ...thread, staged_uploads: items }
      }
    }
  };
}

/// Stands in for the converted bytes the Rust pipeline produces for an
/// Original+Keep HEIC selection: the selection still uploads the exact HEIC
/// payload, but the preview must be an image the WebView can render (#1147).
/// The production pipeline caches a JPEG, so the harness fabricates a real
/// JPEG rather than an arbitrary renderable image.
const HEIC_ORIGINAL_PREVIEW_FALLBACK_BYTES = [
  137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1, 8, 6, 0,
  0, 0, 31, 21, 196, 137, 0, 0, 0, 13, 73, 68, 65, 84, 120, 156, 99, 248, 207, 192, 240, 31, 0,
  5, 0, 1, 255, 137, 153, 61, 29, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130
];

function heicOriginalPreviewBytes(): number[] {
  const canvas = document.createElement("canvas");
  canvas.width = 2;
  canvas.height = 2;
  const context = canvas.getContext("2d");
  if (!context) {
    // jsdom has no 2d context; the WebKit/Chromium lanes always do.
    return HEIC_ORIGINAL_PREVIEW_FALLBACK_BYTES;
  }
  context.fillStyle = "#2d6fef";
  context.fillRect(0, 0, 2, 2);
  const encoded = canvas.toDataURL("image/jpeg", 0.9).split(",")[1] ?? "";
  return Array.from(atob(encoded), (character) => character.charCodeAt(0));
}

function preparedHarnessItem(
  target: ComposerTarget,
  item: StageUploadBytesRequestItem
): StagedUploadItem {
  const originalMime = item.mimeType.trim() || "application/octet-stream";
  const image = originalMime.startsWith("image/");
  const heicOriginal = image && (originalMime === "image/heic" || originalMime === "image/heif");
  const original = {
    variant_id: "original-keep",
    resize: "original" as const,
    format_choice: "keep" as const,
    filename: item.filename,
    mime_type: originalMime,
    byte_count: item.bytes.length,
    width: image ? 4 : null,
    height: image ? 2 : null,
    format: "original" as const,
    savings_percent: 0,
    metadata_stripped: false,
    thumbnail_refreshed: false
  };
  const variants = image
    ? [
        original,
        {
          variant_id: "half-webp",
          resize: "half" as const,
          format_choice: "webp" as const,
          filename: item.filename.replace(/\.[^.]+$/, "") + ".webp",
          mime_type: "image/webp",
          byte_count: Math.max(1, Math.floor(item.bytes.length / 2)),
          width: 2,
          height: 1,
          format: "webp" as const,
          savings_percent: 50,
          metadata_stripped: true,
          thumbnail_refreshed: true
        }
      ]
    : [original];
  for (const variant of variants) {
    const originalKeep =
      variant.resize === "original" && variant.format_choice === "keep";
    preparedUploadBytes.set(
      preparedUploadKey(target, item.stagedId, variant.variant_id),
      originalKeep
        ? heicOriginal
          ? heicOriginalPreviewBytes()
          : [...item.bytes]
        : item.bytes.slice(0, variant.byte_count)
    );
  }
  // Staging always asks and starts at the untouched output (#305).
  const selected = original;
  return {
    staged_id: item.stagedId,
    room_id: target.room_id,
    position: item.position,
    filename: selected.filename,
    mime_type: selected.mime_type,
    byte_count: selected.byte_count,
    kind: image
      ? { kind: "image", width: selected.width, height: selected.height }
      : { kind: "file" },
    caption: null,
    compression_choice: image ? { kind: "original" } : { kind: "notApplicable" },
    preparation: {
      kind: "ready",
      variants,
      selected: { resize: "original", format: "keep" },
      pending: null,
      generation: 0
    }
  };
}

type ReadyComposerAccount = {
  homeserver: string;
  userId: string;
  deviceId: string;
};

function readyComposerAccount(snapshot: DesktopSnapshot): ReadyComposerAccount | null {
  const session = snapshot.state.domain.session;
  return session.kind === "ready"
    ? {
        homeserver: session.homeserver,
        userId: session.user_id,
        deviceId: session.device_id
      }
    : null;
}

function activeComposerTargets(snapshot: DesktopSnapshot): ComposerTarget[] {
  const targets: ComposerTarget[] = [];
  const roomId = snapshot.state.ui.timeline.room_id;
  if (roomId) {
    targets.push({ kind: "main", room_id: roomId });
  }
  const thread = snapshot.state.ui.thread;
  if (thread.kind === "open" && thread.room_id && thread.root_event_id) {
    targets.push({
      kind: "thread",
      room_id: thread.room_id,
      root_event_id: thread.root_event_id
    });
  }
  return targets;
}

function reconcilePreparedUploadBytes(
  previousSnapshot: DesktopSnapshot,
  nextSnapshot: DesktopSnapshot
): void {
  const previousAccount = readyComposerAccount(previousSnapshot);
  const nextAccount = readyComposerAccount(nextSnapshot);
  if (
    nextAccount === null ||
    previousAccount === null ||
    previousAccount.homeserver !== nextAccount.homeserver ||
    previousAccount.userId !== nextAccount.userId ||
    previousAccount.deviceId !== nextAccount.deviceId
  ) {
    preparedUploadBytes.clear();
    return;
  }

  const retainedKeys = new Set<string>();
  for (const target of activeComposerTargets(nextSnapshot)) {
    for (const item of stagedUploadsForTarget(nextSnapshot, target) ?? []) {
      if (item.preparation.kind !== "ready") {
        continue;
      }
      for (const variant of item.preparation.variants) {
        retainedKeys.add(preparedUploadKey(target, item.staged_id, variant.variant_id));
      }
    }
  }
  for (const key of preparedUploadBytes.keys()) {
    if (!retainedKeys.has(key)) {
      preparedUploadBytes.delete(key);
    }
  }
}

function reconcileComposerLeases(snapshot: DesktopSnapshot): void {
  const account = readyComposerAccount(snapshot);
  const activeTargetKeys = new Set(
    activeComposerTargets(snapshot).map((target) => composerTargetKey(target))
  );
  const generation = composerRendererGeneration.toString();
  for (const [leaseId, lease] of composerLeases) {
    if (
      account === null ||
      lease.rendererGeneration !== generation ||
      lease.accountHomeserver !== account.homeserver ||
      lease.accountUserId !== account.userId ||
      lease.accountDeviceId !== account.deviceId ||
      !activeTargetKeys.has(composerTargetKey(lease.target))
    ) {
      composerLeases.delete(leaseId);
    }
  }
}

function canProjectHarnessSnapshot(value: unknown): value is DesktopSnapshot {
  const candidate = value as {
    state?: {
      domain?: { rooms?: unknown; spaces?: unknown; session?: unknown };
      ui?: { navigation?: unknown };
    };
  };
  return (
    Array.isArray(candidate?.state?.domain?.rooms) &&
    Array.isArray(candidate.state.domain.spaces) &&
    candidate.state.domain.session !== null &&
    typeof candidate.state.domain.session === "object" &&
    candidate.state.ui?.navigation !== null &&
    typeof candidate.state.ui?.navigation === "object"
  );
}

function setCurrentSnapshot(next: DesktopSnapshot): DesktopSnapshot {
  const previousSnapshot = currentSnapshot;
  const rooms = next.state.domain.rooms.map(normalizeHarnessRoomSummary);
  const spaces = next.state.domain.spaces.map((space) => ({
    ...space,
    join_rule: null,
    child_room_ids: space.child_room_ids ?? []
  }));
  const invites = next.state.domain.invites ?? [];
  const roomList = next.state.ui.room_list ?? {
    active_filter: { kind: "rooms" as const },
    sort: { kind: "activity" as const },
    items: []
  };
  currentSnapshot = withSectionBounds({
    ...next,
    state_generation: Math.max(
      previousSnapshot.state_generation ?? 0,
      next.state_generation ?? 0
    ),
    state: {
      ...next.state,
      domain: {
        ...next.state.domain,
        rooms,
        spaces,
        invites,
        // #1748: keep the injected admission consistent with the session, gate
        // and readiness this snapshot carries, exactly as Rust projects it.
        conversation_access: conversationAccessFixture(
          next.state.domain.session,
          next.state.domain.secure_backup_gate,
          roomList
        )
      },
      ui: {
        ...next.state.ui,
        room_list: roomList
      },
    }
  });
  reconcilePreparedUploadBytes(previousSnapshot, currentSnapshot);
  reconcileComposerLeases(currentSnapshot);
  return currentSnapshot;
}

/**
 * #1427: the runtime half of one sink — whether a credential exists, and how the last send
 * went. The harness only ever mirrors a Rust answer; it never invents a stored secret.
 */
function setNotificationDeliverySinkState(
  sinkId: string,
  change: {
    secret_configured?: boolean;
    secret_retired?: boolean;
    last_outcome?: NotificationDeliverySinkState["last_outcome"];
    /** `undefined` keeps Rust's binding rule; `null` records that the credential went away. */
    secret_binding?: string | null;
  }
): DesktopSnapshot {
  const { secret_binding, ...stateChange } = change;
  const existing = currentSnapshot.state.domain.notification_delivery.sinks.find(
    (sink) => sink.sink_id === sinkId
  );
  const next: NotificationDeliverySinkState = {
    sink_id: sinkId,
    secret_configured: existing?.secret_configured ?? false,
    secret_retired: existing?.secret_retired ?? false,
    last_outcome: existing?.last_outcome ?? null,
    ...stateChange
  };
  return setCurrentSnapshot({
    ...currentSnapshot,
    state: {
      ...currentSnapshot.state,
      domain: {
        ...currentSnapshot.state.domain,
        notification_delivery: {
          ...currentSnapshot.state.domain.notification_delivery,
          sinks: [
            ...currentSnapshot.state.domain.notification_delivery.sinks.filter(
              (sink) => sink.sink_id !== sinkId
            ),
            next
          ]
        },
        settings: withNotificationSinkBinding(currentSnapshot.state.domain.settings, sinkId, secret_binding)
      }
    }
  });
}

/**
 * #1427: the harness's mirror of `NotificationSinkSettings::credential_identity` and the
 * binding rule that goes with it. A real runtime owns both; the harness only has to stamp a
 * saved credential with the sink's own server and account, and drop a binding that no longer
 * names them, so the sink stops reading as configured exactly when Rust would say so.
 */
function notificationSinkBinding(sink: NotificationSinkSettings): string {
  switch (sink.config.kind) {
    case "resend":
      return `resend:${sink.config.endpoint}`;
    case "serverChan":
      return `serverchan:${sink.config.endpoint}`;
    case "smtp":
      return `smtp:${sink.config.host}:${sink.config.port}:${sink.config.username}`;
  }
}

/** A binding that names another server or account than the sink's own; `#rev` is ignored. */
function notificationSinkBindingStale(sink: NotificationSinkSettings): boolean {
  if (sink.secret_binding === null) {
    return false;
  }
  const hash = sink.secret_binding.lastIndexOf("#");
  const identity = hash >= 0 ? sink.secret_binding.slice(0, hash) : sink.secret_binding;
  return identity !== notificationSinkBinding(sink);
}

let notificationSinkSecretRevision = 0;

function withNotificationSinkBinding(
  settings: SettingsState,
  sinkId: string,
  binding: string | null | undefined
): SettingsState {
  if (binding === undefined) {
    return settings;
  }
  return {
    ...settings,
    values: {
      ...settings.values,
      delivery: {
        ...settings.values.delivery,
        sinks: settings.values.delivery.sinks.map((sink: NotificationSinkSettings) =>
          sink.id === sinkId ? { ...sink, secret_binding: binding } : sink
        )
      }
    }
  };
}

function sidebarForSelection(activeSpaceId: string | null): DesktopSnapshot["sidebar"] {  return {
    ...currentSnapshot.sidebar,
    active_space_id: activeSpaceId,
    account_home: {
      ...currentSnapshot.sidebar.account_home,
      is_active: activeSpaceId === null
    },
    space_rail: currentSnapshot.sidebar.space_rail.map((space) => ({
      ...space,
      is_active: space.space_id === activeSpaceId
    }))
  };
}

function composerCommandAccountMatches(args: {
  accountHomeserver: string;
  accountUserId: string;
  accountDeviceId: string;
}): boolean {
  const session = currentSnapshot.state.domain.session;
  return (
    session.kind === "ready" &&
    session.homeserver === args.accountHomeserver &&
    session.user_id === args.accountUserId &&
    session.device_id === args.accountDeviceId
  );
}

function normalizeHarnessRoomSummary(
  room: DesktopSnapshot["state"]["domain"]["rooms"][number]
): DesktopSnapshot["state"]["domain"]["rooms"][number] {
  const displayName = room.display_name ?? room.room_id;
  const displayLabel = room.display_label ?? displayName;
  return {
    ...room,
    display_name: displayName,
    display_label: displayLabel,
    original_display_label: room.original_display_label ?? displayLabel,
    avatar: room.avatar ?? null,
    is_dm: room.is_dm ?? false,
    dm_user_ids: room.dm_user_ids ?? [],
    tags: {
      favourite: room.tags?.favourite ?? null,
      low_priority: room.tags?.low_priority ?? null
    },
    unread_count: room.unread_count ?? 0,
    notification_count: room.notification_count ?? 0,
    highlight_count: room.highlight_count ?? 0,
    parent_space_ids: room.parent_space_ids ?? [],
    dm_space_ids: room.dm_space_ids ?? [],
    is_encrypted: room.is_encrypted ?? false
  };
}

function normalizeHarnessCommandResponse(value: unknown): unknown {
  if (isPromiseLike(value)) {
    return value.then(normalizeHarnessCommandResponse);
  }
  if (isDesktopSnapshotLike(value)) {
    return setCurrentSnapshot(value);
  }
  if (value && typeof value === "object" && "snapshot" in value) {
    const response = value as Record<string, unknown> & { snapshot: unknown };
    if (isDesktopSnapshotLike(response.snapshot)) {
      return { ...response, snapshot: setCurrentSnapshot(response.snapshot) };
    }
  }
  return value;
}

function isPromiseLike(value: unknown): value is Promise<unknown> {
  return (
    typeof value === "object" &&
    value !== null &&
    "then" in value &&
    typeof (value as { then?: unknown }).then === "function"
  );
}

function isDesktopSnapshotLike(value: unknown): value is DesktopSnapshot {
  if (typeof value !== "object" || value === null) {
    return false;
  }
  const candidate = value as Partial<DesktopSnapshot> & {
    state?: {
      schema_version?: unknown;
      domain?: {
        rooms?: unknown;
        spaces?: unknown;
        invites?: unknown;
      };
      ui?: unknown;
    };
  };
  return Boolean(
    candidate.state?.schema_version === SNAPSHOT_SCHEMA_VERSION &&
      candidate.sidebar &&
      candidate.state?.ui &&
      Array.isArray(candidate.state.domain?.rooms) &&
      Array.isArray(candidate.state.domain?.spaces) &&
      Array.isArray(candidate.state.domain?.invites)
  );
}

type DeferredCommand = {
  resolve: (value: unknown) => void;
  reject: (reason?: unknown) => void;
};
const deferredCommands = new Map<string, DeferredCommand[]>();

function deferCommand(command: string): void {
  mock.setCommandResponse(command, () =>
    new Promise<unknown>((resolve, reject) => {
      const pending = deferredCommands.get(command) ?? [];
      pending.push({ resolve, reject });
      deferredCommands.set(command, pending);
    })
  );
}

function resolveDeferredCommand(command: string, index: number, value: unknown): void {
  const pending = deferredCommands.get(command) ?? [];
  const [entry] = pending.splice(index, 1);
  if (pending.length === 0) deferredCommands.delete(command);
  if (entry) entry.resolve(value);
}

function rejectDeferredCommand(command: string, index: number): void {
  const pending = deferredCommands.get(command) ?? [];
  const [entry] = pending.splice(index, 1);
  if (pending.length === 0) deferredCommands.delete(command);
  if (entry) entry.reject(new Error("synthetic deferred rejection"));
}

/** A well-formed access outcome for the harness previews (#1177). */
function harnessAccessOutcome() {
  return {
    join: { messageId: "room.accessOutcomeJoinInvite" },
    history: { messageId: "room.accessOutcomeHistoryShared" },
    encryption: { messageId: "room.accessOutcomeNotEncrypted" },
    directory: { messageId: "room.accessOutcomeDirectoryPrivate" },
    nonRetroactive: { messageId: "room.historyNonRetroactive" }
  };
}

// Snapshot-returning commands the App calls. Default snapshot stays ready so
// any unanticipated snapshot read still renders the shell.
mock.setCommandResponse("get_snapshot", () => currentSnapshot);
// #1177 fixture-only browser contract: the harness must not reimplement the
// Rust draft reducer, its canonicalization or Create's normalization. A spec
// seeds the Rust-shaped snapshot/result fixture for the transition it tests and
// asserts on the dispatched command; these defaults only keep an unrelated
// snapshot read rendering a well-formed editor.
mock.setCommandResponse("set_room_access_draft", () => ({
  kind: "admitted",
  request_id: 0
}));
mock.setCommandResponse(
  "preview_room_access",
  ({ scope, context }: { scope: unknown; context: unknown }) => ({
    scope,
    context,
    confirmed: true,
    outcome: harnessAccessOutcome()
  })
);
mock.setCommandResponse("preview_create_room_access", ({ scope }: { scope: unknown }) => ({
  scope,
  confirmed: false,
  outcome: harnessAccessOutcome(),
  effectiveRule: "invite",
  effectiveHistory: "shared",
  rejection: null,
  roomVersionPinned: false
}));
mock.setCommandResponse("list_account_tabs", harnessAccountTabsSnapshot);
mock.setCommandResponse("select_account_tab", harnessAccountTabsSnapshot);
// Explicit adapter projections: tests publish later states rather than emulate the updater.
mock.setCommandResponse("get_desktop_update_state", () => ({ kind: "idle" }));
mock.setCommandResponse("check_for_desktop_update", () => null);
mock.setCommandResponse("download_desktop_update", () => null);
mock.setCommandResponse("restart_to_install_desktop_update", () => null);
mock.setCommandResponse("ignore_desktop_update", () => null);
mock.setCommandResponse("get_mcp_assistants_state", () => ({
  bridge: "running",
  store: "ok",
  launcher: { state: "unavailable", reason: "not_bundled" },
  pending: [],
  assistants: [],
  registrations: [],
  outdated_launchers: []
}));
mock.setCommandResponse("answer_mcp_approval", () => "applied");
mock.setCommandResponse("set_mcp_permission", () => null);
mock.setCommandResponse("remove_mcp_assistant", () => null);
mock.setCommandResponse("register_mcp_client", () => ({ outcome: "registered", output: "" }));
mock.setCommandResponse("create_claude_desktop_extension", () => ({
  outcome: "opened",
  path: "/Users/member1/Downloads/Koushi.mcpb"
}));
mock.setCommandResponse("subscribe_receipt_reader", ({
  source,
}: {
  source: ReceiptSourceRef;
  start: number;
  limit: number;
}) => {
  const scope = `harness-receipt-reader-${++nextReceiptReaderScope}`;
  const { rows, totalCount } = receiptReaderRows(source);
  receiptReaderScopes.set(scope, {
    source,
    rows,
    totalCount,
    delivered: false
  });
  return scope;
});
mock.setCommandResponse("receive_receipt_reader", ({ scope }: { scope: string }): ViewDelivery | null => {
  const entry = receiptReaderScopes.get(scope);
  if (!entry || entry.delivered) return null;
  entry.delivered = true;
  return {
    kind: "model",
    scope,
    revision: "1",
    model: {
      kind: "readerReady",
      source: entry.source,
      total_count: entry.totalCount,
      start: 0,
      rows: entry.rows,
      window_sequence: "0",
      source_revision: "1",
      dependency_revision: "1",
      resolved_anchor: { kind: "notRequested" }
    }
  };
});
mock.setCommandResponse(
  "read_receipt_reader_resource",
  ({ scope, sourceRef }: { scope: string; sourceRef: string }) => {
    const entry = receiptReaderScopes.get(scope);
    const row = entry?.rows.find(
      (candidate) =>
        candidate.avatar?.kind === "ready" && candidate.avatar.source_ref === sourceRef
    );
    return row
      ? {
          bytes: [71, 73, 70, 56, 57, 97, 1, 0, 1, 0, 0, 0, 0, 0, 0, 33, 249, 4, 1, 0, 0, 0, 0, 44, 0, 0, 0, 0, 1, 0, 1, 0, 0, 2, 0, 59],
          mime_type: "image/gif"
        }
      : null;
  }
);
mock.setCommandResponse("update_receipt_reader_window", () => undefined);
mock.setCommandResponse("ack_receipt_reader", () => undefined);
mock.setCommandResponse("close_receipt_reader", ({ scope }: { scope: string }) => {
  receiptReaderScopes.delete(scope);
  return undefined;
});
mock.setCommandResponse("discover_login_methods", () => currentSnapshot);
mock.setCommandResponse("refresh_current_session_status", () =>
  setCurrentSnapshot({
    ...currentSnapshot,
    state: {
      ...currentSnapshot.state,
      domain: {
        ...currentSnapshot.state.domain,
        current_session_status: {
          status: "ready",
          request_id: 1,
          details: {
            device_display_name: "Koushi harness",
            device_id: DEVICE_ID,
            authentication_method: "password",
            sync_state: "running",
            is_cross_signed_by_owner: true,
            own_identity_verification: "verified",
            key_backup: "ready",
            verification: "verified",
            checked_at_ms: Date.UTC(2026, 7, 25, 12, 0, 0)
          }
        }
      }
    }
  })
);
mock.setCommandResponse(
  "query_mention_candidates",
  ({
    roomId,
    surface,
    query
  }: {
    roomId: string;
    surface: "main" | "thread" | "edit";
    query: string;
  }) => {
    const members =
      surface === "thread"
        ? [
            {
              user_id: "@bob:example.invalid",
              display_label: "Bob",
              original_display_label: "Bob",
              avatar: null,
              membership: "joined" as const
            }
          ]
        : surface === "edit"
          ? [
              {
                user_id: "@edit:example.invalid",
                display_label: "Edit Candidate",
                original_display_label: "Edit Candidate",
                avatar: null,
                membership: "joined" as const
              }
            ]
        : [
            {
              user_id: "@alice:example.invalid",
              display_label: "Alice",
              original_display_label: "Alice",
              avatar: null,
              membership: "joined" as const
            }
          ];
    const normalizedQuery = query.toLowerCase();
    const target = {
      room_id: roomId,
      generation: 1,
      request_id: 1,
      query,
      surface,
      completeness: "complete" as const,
      candidates: members.filter((member) =>
        `${member.display_label} ${member.user_id}`.toLowerCase().includes(normalizedQuery)
      ),
      room_mention_allowed: "allowed" as const,
      failure_kind: null
    };
    currentSnapshot = {
      ...currentSnapshot,
      state: {
        ...currentSnapshot.state,
        domain: {
          ...currentSnapshot.state.domain,
          mention_candidates: {
            targets: currentSnapshot.state.domain.mention_candidates.targets
              .filter(
                (candidateTarget) =>
                  candidateTarget.room_id !== roomId ||
                  candidateTarget.surface !== surface
              )
              .concat(target)
          }
        }
      }
    };
    harnessControl.pushStateUpdate();
  }
);
mock.setCommandResponse("get_diagnostic_snapshot", () => ({
  entries: [],
  droppedEntries: 0
}));
mock.setCommandResponse("list_saved_sessions", () => []);
mock.setCommandResponse("retry_sliding_sync_capability", () => currentSnapshot);
mock.setCommandResponse("change_homeserver", () => {
  const next = structuredClone(currentSnapshot);
  next.state.domain.session = { kind: "signedOut" };
  return setCurrentSnapshot(next);
});
mock.setCommandResponse("logout", () => {
  const next = structuredClone(currentSnapshot);
  next.state.domain.session = { kind: "signedOut" };
  return setCurrentSnapshot(next);
});
mock.setCommandResponse("submit_recovery", () => {
  const next = structuredClone(currentSnapshot);
  const session = next.state.domain.session;
  if (session.kind === "awaitingVerification" || session.kind === "verifying") next.state.domain.session = { ...session, kind: "verifying", method: "recoveryKey", flow_id: session.flow_id ?? 72, gate: { ...session.gate, failureKind: null }, sas_emojis: session.kind === "verifying" ? session.sas_emojis : [] };
  return setCurrentSnapshot(next);
});
mock.setCommandResponse("select_space", ({ spaceId }: { spaceId: string | null }) => {
  const nextSpaceId =
    spaceId && currentSnapshot.state.domain.spaces.some((space) => space.space_id === spaceId)
      ? spaceId
      : null;
  const activeRoomId =
    nextSpaceId
      ? currentSnapshot.state.domain.spaces
          .find((space) => space.space_id === nextSpaceId)
          ?.child_room_ids.find((roomId) =>
            currentSnapshot.state.domain.rooms.some((room) => room.room_id === roomId)
          ) ?? currentSnapshot.state.ui.navigation.active_room_id
      : currentSnapshot.state.ui.navigation.active_room_id;
  return setCurrentSnapshot({
    ...currentSnapshot,
    state: {
      ...currentSnapshot.state,
      domain: {
        ...currentSnapshot.state.domain,
        activity: { kind: "closed" },
        space_members:
          currentSnapshot.state.domain.space_members.selected_space_id === nextSpaceId
            ? currentSnapshot.state.domain.space_members
            : {
                selected_space_id: nextSpaceId,
                generation: currentSnapshot.state.domain.space_members.generation + 1,
                space_joined: [],
                space_invited: [],
                child_room_only: [],
                child_room_count: 0,
                complete_child_room_count: 0,
                incomplete_child_room_count: 0,
                power_levels_revision: null,
                can_edit_roles: false,
                operation: { kind: "idle" }
              }
      },
      ui: {
        ...currentSnapshot.state.ui,
        navigation: {
          ...currentSnapshot.state.ui.navigation,
          active_space_id: nextSpaceId,
          active_room_id: activeRoomId
        },
        timeline: {
          ...currentSnapshot.state.ui.timeline,
          room_id: activeRoomId,
          is_subscribed: Boolean(activeRoomId)
        }
      }
    },
    sidebar: sidebarForSelection(nextSpaceId)
  });
});
mock.setCommandResponse("select_room", ({ roomId }: { roomId: string }) => {
  const room = currentSnapshot.state.domain.rooms.find((candidate) => candidate.room_id === roomId);
  if (!room) {
    return currentSnapshot;
  }
  const activeSpaceId = room.is_dm
    ? null
    : (room.parent_space_ids[0] ?? currentSnapshot.state.ui.navigation.active_space_id);
  return setCurrentSnapshot({
    ...currentSnapshot,
    state: {
      ...currentSnapshot.state,
      domain: {
        ...currentSnapshot.state.domain,
        activity: { kind: "closed" },
        thread_attention: { kind: "closed" }
      },
      ui: {
        ...currentSnapshot.state.ui,
        navigation: {
          ...currentSnapshot.state.ui.navigation,
          active_space_id: activeSpaceId,
          active_room_id: roomId
        },
        timeline: {
          ...currentSnapshot.state.ui.timeline,
          room_id: roomId,
          is_subscribed: true,
          composer: {
            accepted_submission_ids: [],
            pending_transaction_id: null,
            draft_revision: COMPOSER_DRAFT_REVISION_ZERO,
            last_accepted_clear_revision: COMPOSER_DRAFT_REVISION_ZERO,
            draft: "",
            document: { version: 2, inlines: [] },
            mode: "Plain"
          }
        },
        thread: { kind: "closed" },
        threads_list: { kind: "closed" },
        scheduled_sends_list: { kind: "closed" },
        focused_context: { kind: "closed" }
      }
    },
    sidebar: sidebarForSelection(activeSpaceId),
    thread: null
  });
});
mock.setCommandResponse("open_activity", () =>
  setCurrentSnapshot({
    ...currentSnapshot,
    state: {
      ...currentSnapshot.state,
      domain: {
        ...currentSnapshot.state.domain,
        activity: {
          kind: "open",
          active_tab: "recent",
          recent: { rows: [], next_batch: null, resolution: { kind: "idle" } },
          unread: { rows: [], next_batch: null, resolution: { kind: "idle" } },
          mark_read: { kind: "idle" }
        }
      }
    }
  })
);
mock.setCommandResponse("close_activity", () =>
  setCurrentSnapshot({
    ...currentSnapshot,
    state: {
      ...currentSnapshot.state,
      domain: {
        ...currentSnapshot.state.domain,
        activity: { kind: "closed" }
      }
    }
  })
);
mock.setCommandResponse("set_activity_tab", ({ tab }: { tab: ActivityTab }) => {
  if (currentSnapshot.state.domain.activity.kind !== "open") {
    return currentSnapshot;
  }
  return setCurrentSnapshot({
    ...currentSnapshot,
    state: {
      ...currentSnapshot.state,
      domain: {
        ...currentSnapshot.state.domain,
        activity: {
          ...currentSnapshot.state.domain.activity,
          active_tab: tab
        }
      }
    }
  });
});
mock.setCommandResponse("paginate_activity", () => currentSnapshot);
mock.setCommandResponse("mark_activity_read", () => currentSnapshot);
mock.setCommandResponse("reorder_spaces", ({ spaceIds }: { spaceIds: string[] }) => {
  const positionBySpaceId = new Map(spaceIds.map((spaceId, index) => [spaceId, index]));
  return setCurrentSnapshot({
    ...currentSnapshot,
    state: {
      ...currentSnapshot.state,
      domain: {
        ...currentSnapshot.state.domain,
        spaces: [...currentSnapshot.state.domain.spaces].sort(
          (left, right) =>
            (positionBySpaceId.get(left.space_id) ?? Number.MAX_SAFE_INTEGER) -
            (positionBySpaceId.get(right.space_id) ?? Number.MAX_SAFE_INTEGER)
        )
      }
    },
    sidebar: {
      ...currentSnapshot.sidebar,
      space_rail: [...currentSnapshot.sidebar.space_rail].sort(
        (left, right) =>
          (positionBySpaceId.get(left.space_id) ?? Number.MAX_SAFE_INTEGER) -
          (positionBySpaceId.get(right.space_id) ?? Number.MAX_SAFE_INTEGER)
      )
    }
  });
});
mock.setCommandResponse(
  "update_navigation_preference",
  ({ update }: { update: NavigationPreferenceUpdate }) => {
    const navigation = structuredClone(currentSnapshot.state.ui.navigation);
    if (update.kind === "setHomeSelection") {
      navigation.home_selection = update.selection;
    } else if (update.kind === "setSpacePresentation") {
      if (update.presentation) {
        navigation.space_local_presentations[update.space_id] = update.presentation;
      } else {
        delete navigation.space_local_presentations[update.space_id];
      }
    } else {
      navigation.home_selection = update.home_selection ?? navigation.home_selection;
      navigation.space_local_presentations = update.space_local_presentations;
      navigation.legacy_frontend_preferences_imported = true;
    }
    const presentations = navigation.space_local_presentations;
    return setCurrentSnapshot({
      ...currentSnapshot,
      state: {
        ...currentSnapshot.state,
        ui: { ...currentSnapshot.state.ui, navigation }
      },
      sidebar: {
        ...currentSnapshot.sidebar,
        space_rail: currentSnapshot.sidebar.space_rail.map((space) => ({
          ...space,
          display_name: presentations[space.space_id]?.name ?? space.display_name,
          local_icon: presentations[space.space_id]?.icon ?? null
        }))
      }
    });
  }
);
mock.setCommandResponse("import_legacy_settings", ({ patch }: { patch: SettingsPatch }) => {
  const values = {
    ...applySettingsPatch(currentSnapshot.state.domain.settings.values, patch),
    legacy_frontend_preferences_imported: true
  };
  return setCurrentSnapshot({
    ...currentSnapshot,
    state: {
      ...currentSnapshot.state,
      domain: {
        ...currentSnapshot.state.domain,
        settings: {
          ...currentSnapshot.state.domain.settings,
          values,
          persistence: { kind: "idle" }
        }
      }
    }
  });
});
mock.setCommandResponse("update_settings", ({ patch }: { patch: SettingsPatch }) => {
  const values = applySettingsPatch(currentSnapshot.state.domain.settings.values, patch);
  if (patch.room_history) {
    try {
      window.sessionStorage.setItem(
        HARNESS_ROOM_HISTORY_STORAGE_KEY,
        String(values.room_history.inactive_room_capacity)
      );
    } catch {
      // The harness still mirrors the Rust-shaped response without browser storage.
    }
  }
  // Rust drops a binding that no longer names the sink's own server and account, and with it
  // the credential the store held; the harness applies the same rule to what it hands back.
  const droppedSinkIds = values.delivery.sinks
    .filter((sink: NotificationSinkSettings) => notificationSinkBindingStale(sink))
    .map((sink: NotificationSinkSettings) => sink.id);
  values.delivery = {
    ...values.delivery,
    sinks: values.delivery.sinks.map((sink: NotificationSinkSettings) =>
      droppedSinkIds.includes(sink.id) ? { ...sink, secret_binding: null } : sink
    )
  };
  const sidebarSection = patch.sidebar_section;
  const appliesToVisibleSidebar =
    sidebarSection && sidebarSection.scope === (currentSnapshot.sidebar.active_space_id ?? "__home__");
  const sidebar =
    appliesToVisibleSidebar
      ? {
          ...currentSnapshot.sidebar,
          ...(sidebarSection.section === "rooms"
            ? {
                rooms_collapsed:
                  sidebarSection.collapsed ?? currentSnapshot.sidebar.rooms_collapsed ?? false,
                rooms_sort: sidebarSection.sort ?? currentSnapshot.sidebar.rooms_sort
              }
            : sidebarSection.section === "lowPriority"
              ? {
                  low_priority_collapsed:
                    sidebarSection.collapsed ??
                    currentSnapshot.sidebar.low_priority_collapsed ??
                    false
                }
              : {
                  dms_collapsed:
                    sidebarSection.collapsed ?? currentSnapshot.sidebar.dms_collapsed ?? false,
                  dms_sort: sidebarSection.sort ?? currentSnapshot.sidebar.dms_sort
                })
        }
      : currentSnapshot.sidebar;
  return setCurrentSnapshot({
    ...currentSnapshot,
    sidebar,
    state: {
      ...currentSnapshot.state,
      domain: {
        ...currentSnapshot.state.domain,
        settings: {
          ...currentSnapshot.state.domain.settings,
          values,
          persistence: { kind: "idle" }
        },
        // The credential Rust retired is no longer in the store, and Rust is what says a
        // retirement happened, so a sink that had one reads as retired rather than as never
        // configured.
        notification_delivery: {
          ...currentSnapshot.state.domain.notification_delivery,
          sinks: currentSnapshot.state.domain.notification_delivery.sinks.map((sink) =>
            droppedSinkIds.includes(sink.sink_id)
              ? { ...sink, secret_configured: false, secret_retired: sink.secret_configured }
              : sink
          )
        },
        locale_profile: resolveLocaleDisplayProfile(values.locale),
        typography_profile: resolveTypographyDisplayProfile(values.typography),
        quick_reactions_profile: resolveQuickReactionsProfile(values),
        gif_picker: values.gif_picker.enabled
          ? currentSnapshot.state.domain.gif_picker
          : {
              ...currentSnapshot.state.domain.gif_picker,
              search: { kind: "idle" },
              media_cache: {}
            }
      }
    }
  });
});
mock.setCommandResponse(
  "set_room_url_preview_override",
  ({ roomId, enabled }: { roomId: string; enabled: boolean }) => {
    const room = currentSnapshot.state.domain.rooms.find((candidate) => candidate.room_id === roomId);
    if (!room) {
      return currentSnapshot;
    }
    const roomOverrides = { ...currentSnapshot.state.domain.link_preview_settings.room_overrides };
    const defaultEnabled = room.is_encrypted
      ? currentSnapshot.state.domain.settings.values.display.encrypted_url_previews_enabled
      : currentSnapshot.state.domain.settings.values.display.url_previews_enabled;
    const roomPreferences = { ...currentSnapshot.state.domain.room_preferences.rooms };
    const preference = { ...roomPreferences[roomId] };
    if (enabled === defaultEnabled) {
      delete roomOverrides[roomId];
      delete preference.url_previews_enabled_override;
    } else {
      roomOverrides[roomId] = enabled;
      preference.url_previews_enabled_override = enabled;
    }
    if (
      preference.url_previews_enabled_override === undefined &&
      preference.notification_mode === undefined
    ) {
      delete roomPreferences[roomId];
    } else {
      roomPreferences[roomId] = preference;
    }
    return setCurrentSnapshot({
      ...currentSnapshot,
      state: {
        ...currentSnapshot.state,
        domain: {
          ...currentSnapshot.state.domain,
          link_preview_settings: {
            room_overrides: roomOverrides
          },
          room_preferences: {
            rooms: roomPreferences
          }
        },
      }
    });
  }
);
mock.setCommandResponse(
  "select_room_list_filter",
  ({ filter }: { filter: DesktopSnapshot["state"]["ui"]["room_list"]["active_filter"] }) =>
    setCurrentSnapshot({
      ...currentSnapshot,
      state: {
        ...currentSnapshot.state,
        ui: {
          ...currentSnapshot.state.ui,
          room_list: {
            ...currentSnapshot.state.ui.room_list,
            active_filter: filter
          }
        },
      }
    })
);
mock.setCommandResponse(
  "query_directory",
  ({ term, serverName, limit, since }: {
    term: string;
    serverName: string | null;
    limit: number | null;
    since: string | null;
  }) => setCurrentSnapshot({
    ...currentSnapshot,
    state: {
      ...currentSnapshot.state,
      domain: {
        ...currentSnapshot.state.domain,
        directory: {
          ...currentSnapshot.state.domain.directory,
          query: {
            kind: "results",
            request_id: 1,
            query: { term, server_name: serverName, limit, since },
            rooms: [
              {
                room_id: "!public-room:example.invalid",
                canonical_alias: "#public:example.invalid",
                room_type: null,
                name: "Public room",
                topic: null,
                avatar_url: null,
                joined_members: 12,
                world_readable: true,
                guest_can_join: true
              },
              {
                room_id: "!public-space:example.invalid",
                canonical_alias: "#space:example.invalid",
                room_type: "m.space",
                name: "Public space",
                topic: null,
                avatar_url: null,
                joined_members: 4,
                world_readable: true,
                guest_can_join: true
              }
            ],
            next_batch: null
          }
        }
      }
    }
  })
);
mock.setCommandResponse("mark_room_as_read", () => currentSnapshot);
mock.setCommandResponse("mark_room_and_threads_as_read", () => currentSnapshot);
mock.setCommandResponse("mark_room_as_unread", () => currentSnapshot);
function applyHarnessLeave(roomId: string): DesktopSnapshot {
  const removedSpace = currentSnapshot.state.domain.spaces.find((space) => space.space_id === roomId);
  const nextSpaces = currentSnapshot.state.domain.spaces.filter((space) => space.space_id !== roomId);
  const nextRooms = removedSpace
    ? currentSnapshot.state.domain.rooms.map((room) => ({
        ...room,
        parent_space_ids: room.parent_space_ids.filter((spaceId) => spaceId !== roomId)
      }))
    : currentSnapshot.state.domain.rooms.filter((room) => room.room_id !== roomId);
  const nextActiveSpaceId =
    currentSnapshot.state.ui.navigation.active_space_id === roomId
      ? null
      : currentSnapshot.state.ui.navigation.active_space_id;
  const nextLastRoomBySpaceId = {
    ...(currentSnapshot.state.ui.navigation.last_room_by_space_id ?? {})
  };
  delete nextLastRoomBySpaceId[roomId];
  return setCurrentSnapshot({
    ...currentSnapshot,
    state: {
      ...currentSnapshot.state,
      ui: {
        ...currentSnapshot.state.ui,
        navigation: {
          ...currentSnapshot.state.ui.navigation,
          active_space_id: nextActiveSpaceId,
          active_room_id:
            removedSpace || currentSnapshot.state.ui.navigation.active_room_id !== roomId
              ? currentSnapshot.state.ui.navigation.active_room_id
              : null,
          last_room_by_space_id: nextLastRoomBySpaceId
        },
        room_list: {
          ...currentSnapshot.state.ui.room_list,
          items: removedSpace
            ? currentSnapshot.state.ui.room_list.items
            : (currentSnapshot.state.ui.room_list.items ?? []).filter((item) => item.room_id !== roomId)
        }
      },
      domain: {
        ...currentSnapshot.state.domain,
        spaces: nextSpaces,
        rooms: nextRooms
      }
    },
    sidebar: {
      ...currentSnapshot.sidebar,
      active_space_id: nextActiveSpaceId,
      space_rail: currentSnapshot.sidebar.space_rail.filter((space) => space.space_id !== roomId),
      space_rooms: removedSpace
        ? currentSnapshot.sidebar.space_rooms
        : currentSnapshot.sidebar.space_rooms.filter((room) => room.room_id !== roomId),
      sections: removedSpace
        ? currentSnapshot.sidebar.sections
        : {
            favourites: currentSnapshot.sidebar.sections.favourites.filter((room) => room.room_id !== roomId),
            rooms: currentSnapshot.sidebar.sections.rooms.filter((room) => room.room_id !== roomId),
            people: currentSnapshot.sidebar.sections.people.filter((room) => room.room_id !== roomId),
            low_priority: currentSnapshot.sidebar.sections.low_priority.filter((room) => room.room_id !== roomId),
            not_joined: currentSnapshot.sidebar.sections.not_joined.filter((room) => room.room_id !== roomId)
          }
    }
  });
}
mock.setCommandResponse("leave_room", ({ roomId }: { roomId: string }) => applyHarnessLeave(roomId));
mock.setCommandResponse(
  "leave_space",
  ({ spaceId, childRoomIds }: { spaceId: string; childRoomIds: string[] }) => {
    for (const roomId of childRoomIds) {
      applyHarnessLeave(roomId);
    }
    return applyHarnessLeave(spaceId);
  }
);
mock.setCommandResponse(
  "set_room_notification_mode",
  ({ roomId, mode }: { roomId: string; mode: RoomNotificationMode }) => {
    const known =
      currentSnapshot.state.domain.rooms.some((room) => room.room_id === roomId) ||
      currentSnapshot.state.domain.invites.some((invite) => invite.room_id === roomId);
    if (!known) {
      return currentSnapshot;
    }
    const next: Record<string, RoomNotificationSettings> = {
      ...currentSnapshot.state.domain.room_notification_settings,
      [roomId]: { mode, operation: { kind: "idle" } }
    };
    const roomPreferences = { ...currentSnapshot.state.domain.room_preferences.rooms };
    const preference = { ...roomPreferences[roomId] };
    if (mode.kind === "all") {
      delete preference.notification_mode;
    } else {
      preference.notification_mode = mode;
    }
    if (
      preference.url_previews_enabled_override === undefined &&
      preference.notification_mode === undefined
    ) {
      delete roomPreferences[roomId];
    } else {
      roomPreferences[roomId] = preference;
    }
    return setCurrentSnapshot({
      ...currentSnapshot,
      state: {
        ...currentSnapshot.state,
        domain: {
          ...currentSnapshot.state.domain,
          room_notification_settings: next,
          room_preferences: {
            rooms: roomPreferences
          }
        },
      }
    });
  }
);
mock.setCommandResponse(
  "submit_account_management_uia",
  ({ flowId }: { flowId: number; password: string }) => {
    void flowId;
    return setCurrentSnapshot({
      ...currentSnapshot,
      state: {
        ...currentSnapshot.state,
        domain: {
          ...currentSnapshot.state.domain,
        account_management: { kind: "idle" }
        },
      }
    });
  }
);
mock.setCommandResponse("load_account_management_capabilities", () =>
  setCurrentSnapshot({
    ...currentSnapshot,
    state: {
      ...currentSnapshot.state,
      domain: {
        ...currentSnapshot.state.domain,
      account_management_capabilities: {
        change_password: { kind: "enabled" }, deactivate_account: { kind: "enabled" },
        sign_out_other_sessions: { kind: "unknown" }
      }
      },
    }
  })
);
// Account notification settings (#981): the harness returns a fixed
// Rust-shaped snapshot for the read-only load and only records writes, so
// the browser tier cannot pass against a second rule state machine.
mock.setCommandResponse("load_account_notifications", () =>
  setCurrentSnapshot({
    ...currentSnapshot,
    state: {
      ...currentSnapshot.state,
      domain: {
        ...currentSnapshot.state.domain,
        account_notifications: {
          load: { kind: "loaded" },
          snapshot: {
            account_push_enabled: true,
            encrypted_event_push: false,
            categories: {
              direct_messages: "on",
              group_messages: "mixed",
              mentions_and_replies: "on",
              invites: "off"
            },
            email_management: "available",
            emails: [{ address: "harness@example.invalid", notifications_active: false }],
            unverified_email_pusher_count: 0,
            server_email_delivery: "unknown",
            // #1427: the keyword editor reads this projection; the harness does
            // not exercise the write commands, so the list starts empty.
            keywords: []
          },
          pending_email: null,
          operation: { kind: "idle" }
        }
      }
    }
  })
);
/**
 * #1427: the harness answers the three write-only sink commands the way they are meant to be
 * answered — with the secret reported as configured, and the secret itself dropped on the
 * floor. Nothing in the harness, in a log, or in a snapshot ever holds the value.
 */
mock.setCommandResponse(
  "set_notification_delivery_secret",
  ({ sinkId, secret }: { sinkId: string; secret: string }) => {
    void secret;
    // Saving a password is also what stamps the identity Rust will check it against. The
    // harness reads the sink's own server and account the way Rust does, so a password saved
    // for the current configuration is the one that stays usable.
    const sink = currentSnapshot.state.domain.settings.values.delivery.sinks.find(
      (candidate) => candidate.id === sinkId
    );
    return setNotificationDeliverySinkState(sinkId, {
      secret_configured: true,
      secret_retired: false,
      secret_binding: sink ? notificationSinkBinding(sink) : null
    });
  }
);
/**
 * #1468: the detail screen's single Save, answered the way Rust answers it. The non-secret
 * sink is upserted (a binding that stopped naming its server or account is dropped, and the
 * credential with it); a given secret is reported as stored and then dropped on the floor,
 * stamping a fresh binding (ServerChan gets a new SendKey revision); and the consent is minted
 * here, never by the renderer, when the plaintext warning was accepted.
 */
mock.setCommandResponse(
  "save_notification_sink",
  ({
    sink,
    secret,
    acceptContentConsent
  }: {
    sink: NotificationSinkSettings;
    secret: string | null;
    acceptContentConsent: boolean;
  }) => {
    const hasSecret = secret !== null && secret !== "";
    void secret;
    const settings = currentSnapshot.state.domain.settings;
    const sinks = settings.values.delivery.sinks;
    const existing = sinks.find((candidate) => candidate.id === sink.id);
    const bindingStale = notificationSinkBindingStale(sink);
    let next: NotificationSinkSettings = bindingStale ? { ...sink, secret_binding: null } : sink;
    if (hasSecret) {
      notificationSinkSecretRevision += 1;
      const identity = notificationSinkBinding(next);
      next = {
        ...next,
        secret_binding:
          next.config.kind === "serverChan"
            ? `${identity}#${notificationSinkSecretRevision.toString(16)}`
            : identity
      };
    }
    next = acceptContentConsent
      ? { ...next, content_consent: notificationConsentForCurrent(next, Date.now()) }
      : notificationContentConsented(next)
        ? next
        : { ...next, content_consent: null };
    setCurrentSnapshot({
      ...currentSnapshot,
      state: {
        ...currentSnapshot.state,
        domain: {
          ...currentSnapshot.state.domain,
          settings: {
            ...settings,
            values: {
              ...settings.values,
              delivery: {
                ...settings.values.delivery,
                sinks: existing
                  ? sinks.map((candidate) => (candidate.id === sink.id ? next : candidate))
                  : [...sinks, next]
              }
            },
            persistence: { kind: "idle" }
          }
        }
      }
    });
    if (hasSecret) {
      return setNotificationDeliverySinkState(sink.id, {
        secret_configured: true,
        secret_retired: false
      });
    }
    if (bindingStale) {
      const previous = currentSnapshot.state.domain.notification_delivery.sinks.find(
        (candidate) => candidate.sink_id === sink.id
      );
      return setNotificationDeliverySinkState(sink.id, {
        secret_configured: false,
        secret_retired: Boolean(previous?.secret_configured)
      });
    }
    return currentSnapshot;
  }
);
mock.setCommandResponse(
  "clear_notification_delivery_secret",
  ({ sinkId }: { sinkId: string }) =>
    setNotificationDeliverySinkState(sinkId, {
      secret_configured: false,
      secret_retired: false,
      last_outcome: null,
      secret_binding: null
    })
);
mock.setCommandResponse(
  "test_notification_delivery",
  ({ sinkId }: { sinkId: string }) =>
    setNotificationDeliverySinkState(sinkId, { last_outcome: { kind: "accepted", at_ms: 1 } })
);
mock.setCommandResponse(
  "change_password",
  ({ newPassword }: { newPassword: string }) => {
    void newPassword;
    return setCurrentSnapshot({
      ...currentSnapshot,
      state: {
        ...currentSnapshot.state,
        domain: {
          ...currentSnapshot.state.domain,
        account_management: {
          kind: "succeeded",
          request_id: 1,
          operation: "changePassword"
        }
        },
      }
    });
  }
);
mock.setCommandResponse(
  "deactivate_account",
  ({ eraseData, password }: { eraseData: boolean; password: string }) => {
    void eraseData;
    void password;
    return setCurrentSnapshot({
      ...currentSnapshot,
      state: {
        ...currentSnapshot.state,
        domain: {
          ...currentSnapshot.state.domain,
        account_management: {
          kind: "succeeded",
          request_id: 2,
          operation: "deactivateAccount"
        }
        },
      }
    });
  }
);
mock.setCommandResponse("probe_local_encryption_health", () =>
  setCurrentSnapshot({
    ...currentSnapshot,
    state: {
      ...currentSnapshot.state,
      domain: {
        ...currentSnapshot.state.domain,
      local_encryption: { kind: "healthy" }
      },
    }
  })
);
mock.setCommandResponse("reset_local_data", () =>
  setCurrentSnapshot({
    ...currentSnapshot,
    state: {
      ...currentSnapshot.state,
      domain: {
        ...currentSnapshot.state.domain,
      session: { kind: "signedOut" },
      sync: "stopped",
      local_encryption: { kind: "unknown" }
      },
    }
  })
);
mock.setCommandResponse("bootstrap_cross_signing", () =>
  setCurrentSnapshot({
    ...currentSnapshot,
    state: {
      ...currentSnapshot.state,
      domain: {
        ...currentSnapshot.state.domain,
      e2ee_trust: {
        ...currentSnapshot.state.domain.e2ee_trust,
        cross_signing: { kind: "trusted" }
      }
      },
    }
  })
);
mock.setCommandResponse("enable_key_backup", () =>
  setCurrentSnapshot({
    ...currentSnapshot,
    state: {
      ...currentSnapshot.state,
      domain: {
        ...currentSnapshot.state.domain,
      e2ee_trust: {
        ...currentSnapshot.state.domain.e2ee_trust,
        key_backup: { kind: "enabled", version: "harness-backup" }
      }
      },
    }
  })
);
// History export: fixed Rust-shaped transitions only. Specs push the room
// progress and settlement snapshots they need.
const HARNESS_HISTORY_EXPORT_REQUEST_ID = 9_300;
let harnessHistoryExportRequestId = HARNESS_HISTORY_EXPORT_REQUEST_ID;
function harnessHistoryExportPreparing(requestId: number, scope: HistoryExportScope) {
  return setCurrentSnapshot({
    ...currentSnapshot,
    state: {
      ...currentSnapshot.state,
      ui: {
        ...currentSnapshot.state.ui,
        history_export: {
          kind: "preparing",
          request_id: requestId,
          scope,
          range: { kind: "allAvailable" },
          stop_requested: false
        }
      }
    }
  });
}
mock.setCommandResponse("history_export_time_zone", () => "Asia/Tokyo");
mock.setCommandResponse("export_history", (args: Record<string, any>) => {
  harnessHistoryExportRequestId = HARNESS_HISTORY_EXPORT_REQUEST_ID;
  const scope: HistoryExportScope =
    args.scope?.kind === "space"
      ? { kind: "space", space_id: String(args.scope.spaceId) }
      : { kind: "room", room_id: String(args.scope?.roomId) };
  return {
    requestId: harnessHistoryExportRequestId,
    snapshot: harnessHistoryExportPreparing(harnessHistoryExportRequestId, scope)
  };
});
mock.setCommandResponse("retry_history_export", () => {
  const current = currentSnapshot.state.ui.history_export;
  harnessHistoryExportRequestId += 1;
  return {
    requestId: harnessHistoryExportRequestId,
    snapshot:
      current.kind === "idle"
        ? currentSnapshot
        : harnessHistoryExportPreparing(harnessHistoryExportRequestId, current.scope)
  };
});
mock.setCommandResponse("stop_history_export", () => {
  const current = currentSnapshot.state.ui.history_export;
  return setCurrentSnapshot({
    ...currentSnapshot,
    state: {
      ...currentSnapshot.state,
      ui: {
        ...currentSnapshot.state.ui,
        history_export:
          current.kind === "preparing" || current.kind === "running" ? { ...current, stop_requested: true } : current
      }
    }
  });
});
mock.setCommandResponse("export_room_keys", () =>
  setCurrentSnapshot({
    ...currentSnapshot,
    state: {
      ...currentSnapshot.state,
      domain: {
        ...currentSnapshot.state.domain,
      e2ee_trust: {
        ...currentSnapshot.state.domain.e2ee_trust,
        key_management: {
          ...currentSnapshot.state.domain.e2ee_trust.key_management,
          room_key_export: {
            kind: "exported",
            request_id: 9_200,
            exported_sessions: null
          }
        }
      }
      },
    }
  })
);
mock.setCommandResponse("import_room_keys", () =>
  setCurrentSnapshot({
    ...currentSnapshot,
    state: {
      ...currentSnapshot.state,
      domain: {
        ...currentSnapshot.state.domain,
      e2ee_trust: {
        ...currentSnapshot.state.domain.e2ee_trust,
        key_management: {
          ...currentSnapshot.state.domain.e2ee_trust.key_management,
          room_key_import: {
            kind: "imported",
            request_id: 9_201,
            imported_count: 1,
            total_count: 1
          }
        }
      }
      },
    }
  })
);
// #927: synthetic, non-secret key shown by the reveal; setup and passphrase
// change never take a destination.
const HARNESS_RECOVERY_KEY = "synthetic-harness-recovery-key";
function withKeyManagement(
  update: (
    keyManagement: DesktopSnapshot["state"]["domain"]["e2ee_trust"]["key_management"]
  ) => DesktopSnapshot["state"]["domain"]["e2ee_trust"]["key_management"]
) {
  return setCurrentSnapshot({
    ...currentSnapshot,
    state: {
      ...currentSnapshot.state,
      domain: {
        ...currentSnapshot.state.domain,
        e2ee_trust: {
          ...currentSnapshot.state.domain.e2ee_trust,
          key_management: update(currentSnapshot.state.domain.e2ee_trust.key_management)
        }
      }
    }
  });
}
mock.setCommandResponse(
  "bootstrap_secure_backup",
  ({ intent }: {
    intent: { kind: "initialSetup" } | { kind: "reenable"; confirmed: boolean };
  }) => {
    void intent;
    return withKeyManagement((keyManagement) => ({
      ...keyManagement,
      secure_backup_setup: {
        kind: "recoveryKeyReady",
        request_id: 9_202,
        recovery_key: HARNESS_RECOVERY_KEY,
        delivery: { kind: "notWritten" },
        confirmation_failed: false
      }
    }));
  }
);
mock.setCommandResponse("change_secure_backup_passphrase", () =>
  withKeyManagement((keyManagement) => ({
    ...keyManagement,
    passphrase_change: {
      kind: "changed",
      request_id: 9_203,
      recovery_key: HARNESS_RECOVERY_KEY,
      delivery: { kind: "notWritten" }
    }
  }))
);
mock.setCommandResponse(
  "save_secure_backup_recovery_key",
  ({ revealRequestId }: { revealRequestId: number }) =>
    withKeyManagement((keyManagement) => {
      const setup = keyManagement.secure_backup_setup;
      const change = keyManagement.passphrase_change;
      return {
        ...keyManagement,
        secure_backup_setup:
          setup.kind === "recoveryKeyReady" && setup.request_id === revealRequestId
            ? { ...setup, delivery: { kind: "written" } }
            : setup,
        passphrase_change:
          change.kind === "changed" && change.request_id === revealRequestId
            ? { ...change, delivery: { kind: "written" } }
            : change
      };
    })
);
mock.setCommandResponse(
  "confirm_secure_backup_recovery_key_saved",
  ({ revealRequestId }: { revealRequestId: number }) =>
    withKeyManagement((keyManagement) => {
      const setup = keyManagement.secure_backup_setup;
      const change = keyManagement.passphrase_change;
      return {
        ...keyManagement,
        secure_backup_setup:
          setup.kind === "recoveryKeyReady" && setup.request_id === revealRequestId
            ? { kind: "enabled", request_id: revealRequestId }
            : setup,
        passphrase_change:
          change.kind === "changed" && change.request_id === revealRequestId
            ? { kind: "idle" }
            : change
      };
    })
);
mock.setCommandResponse("accept_verification", ({ flowId }: { flowId: number }) => {
  const verification = currentSnapshot.state.domain.e2ee_trust.verification;
  if (verification.kind !== "requested" || verification.request_id !== flowId) {
    return currentSnapshot;
  }
  return setCurrentSnapshot({
    ...currentSnapshot,
    state: {
      ...currentSnapshot.state,
      domain: {
        ...currentSnapshot.state.domain,
      e2ee_trust: {
        ...currentSnapshot.state.domain.e2ee_trust,
        verification: {
          kind: "accepted",
          request_id: flowId,
          target: verification.target,
          initiator: "them"
        }
      }
      },
    }
  });
});
mock.setCommandResponse("start_own_user_sas", () => {
  const flowId = nextGateFlowId++;
  const next = structuredClone(currentSnapshot);
  const session = next.state.domain.session;
  if (session.kind === "awaitingVerification") next.state.domain.session = { kind: "verifying", homeserver: session.homeserver, user_id: session.user_id, device_id: session.device_id, gate: { ...session.gate, failureKind: null }, method: "existingDeviceSas", flow_id: flowId, sas_emojis: [] };
  return setCurrentSnapshot(next);
});
mock.setCommandResponse("retry_current_device_trust_discovery", () => {
  const next = structuredClone(currentSnapshot);
  const session = next.state.domain.session;
  if (session.kind === "awaitingVerification" || session.kind === "provisional") next.state.domain.session = { ...session, kind: "provisional", phase: { recheckingTrust: {} } };
  return setCurrentSnapshot(next);
});
mock.setCommandResponse("mismatch_sas_verification", ({ flowId }: { flowId: number }) => {
  const next = structuredClone(currentSnapshot);
  const session = next.state.domain.session;
  if (session.kind === "verifying" && session.flow_id === flowId) next.state.domain.session = { kind: "awaitingVerification", homeserver: session.homeserver, user_id: session.user_id, device_id: session.device_id, gate: { ...session.gate, failureKind: "mismatch" } };
  return setCurrentSnapshot(next);
});
// #1049: the identity bootstrap reveals its key through the #927 reveal slot
// keyed by the flow id; it never takes a destination.
mock.setCommandResponse("start_session_bootstrap", () => {
  const flowId = nextGateFlowId++;
  const next = structuredClone(currentSnapshot);
  const session = next.state.domain.session;
  if (session.kind === "awaitingVerification") {
    next.state.domain.session = { kind: "awaitingBootstrapConfirmation", homeserver: session.homeserver, user_id: session.user_id, device_id: session.device_id, gate: { ...session.gate, failureKind: null }, flow_id: flowId };
    next.state.domain.e2ee_trust.key_management.secure_backup_setup = { kind: "recoveryKeyReady", request_id: flowId, recovery_key: HARNESS_RECOVERY_KEY, delivery: { kind: "notWritten" }, confirmation_failed: false };
  }
  return setCurrentSnapshot(next);
});
mock.setCommandResponse("confirm_session_bootstrap_saved", ({ flowId }: { flowId: number }) => {
  const next = structuredClone(currentSnapshot);
  const session = next.state.domain.session;
  const setup = next.state.domain.e2ee_trust.key_management.secure_backup_setup;
  if (session.kind === "awaitingBootstrapConfirmation" && session.flow_id === flowId) {
    next.state.domain.session = { kind: "provisional", homeserver: session.homeserver, user_id: session.user_id, device_id: session.device_id, phase: { recheckingTrust: {} } };
    if (setup.kind === "recoveryKeyReady" && setup.request_id === flowId) next.state.domain.e2ee_trust.key_management.secure_backup_setup = { kind: "enabled", request_id: flowId };
  }
  return setCurrentSnapshot(next);
});
mock.setCommandResponse("confirm_sas_verification", ({ flowId }: { flowId: number }) => {
  const session = currentSnapshot.state.domain.session;
  if (session.kind === "verifying" && session.method === "existingDeviceSas" && session.flow_id === flowId) {
    const next = structuredClone(currentSnapshot);
    next.state.domain.session = { kind: "provisional", homeserver: session.homeserver, user_id: session.user_id, device_id: session.device_id, phase: { recheckingTrust: { failureKind: null } } };
    next.state.domain.e2ee_trust.verification = { kind: "idle" };
    return setCurrentSnapshot(next);
  }
  const verification = currentSnapshot.state.domain.e2ee_trust.verification;
  if (
    (verification.kind !== "sasPresented" && verification.kind !== "confirming") ||
    verification.request_id !== flowId
  ) {
    return currentSnapshot;
  }
  return setCurrentSnapshot({
    ...currentSnapshot,
    state: {
      ...currentSnapshot.state,
      domain: {
        ...currentSnapshot.state.domain,
      e2ee_trust: {
        ...currentSnapshot.state.domain.e2ee_trust,
        verification: {
          kind: "done",
          request_id: flowId,
          target: verification.target
        }
      }
      },
    }
  });
});
mock.setCommandResponse("cancel_verification", ({ flowId }: { flowId: number }) => {
  const verification = currentSnapshot.state.domain.e2ee_trust.verification;
  if (verification.kind === "idle" || verification.request_id !== flowId) {
    return currentSnapshot;
  }
  return setCurrentSnapshot({
    ...currentSnapshot,
    state: {
      ...currentSnapshot.state,
      domain: {
        ...currentSnapshot.state.domain,
      e2ee_trust: {
        ...currentSnapshot.state.domain.e2ee_trust,
        verification: { kind: "idle" }
      }
      },
    }
  });
});
mock.setCommandResponse("reset_identity", () =>
  setCurrentSnapshot({
    ...currentSnapshot,
    state: {
      ...currentSnapshot.state,
      domain: {
        ...currentSnapshot.state.domain,
      e2ee_trust: {
        ...currentSnapshot.state.domain.e2ee_trust,
        identity_reset: {
          kind: "awaitingAuth",
          request_id: 9_100,
          auth_type: "uiaa"
        }
      }
      },
    }
  })
);
mock.setCommandResponse("cancel_identity_reset", ({ flowId }: { flowId: number }) => {
  const identityReset = currentSnapshot.state.domain.e2ee_trust.identity_reset;
  if (identityReset.kind !== "awaitingAuth" || identityReset.request_id !== flowId) {
    return currentSnapshot;
  }
  return setCurrentSnapshot({
    ...currentSnapshot,
    state: {
      ...currentSnapshot.state,
      domain: {
        ...currentSnapshot.state.domain,
        e2ee_trust: {
          ...currentSnapshot.state.domain.e2ee_trust,
          cross_signing: {
            kind: "failed",
            request_id: flowId,
            failureKind: "cancelled"
          },
          identity_reset: {
            kind: "failed",
            request_id: flowId,
            failureKind: "cancelled"
          }
        }
      },
    }
  });
});
mock.setCommandResponse(
  "submit_identity_reset_password",
  ({ flowId }: { flowId: number; password: string }) => {
    const identityReset = currentSnapshot.state.domain.e2ee_trust.identity_reset;
    if (identityReset.kind !== "awaitingAuth" || identityReset.request_id !== flowId) {
      return currentSnapshot;
    }
    return setCurrentSnapshot({
      ...currentSnapshot,
      state: {
        ...currentSnapshot.state,
        domain: {
          ...currentSnapshot.state.domain,
        e2ee_trust: {
          ...currentSnapshot.state.domain.e2ee_trust,
          cross_signing: { kind: "missing" },
          key_backup: { kind: "disabled" },
          identity_reset: { kind: "idle" },
          devices: currentSnapshot.state.domain.e2ee_trust.devices.map((device) => ({
            ...device,
            trust_level: "unverified"
          }))
        }
        },
      }
    });
  }
);
mock.setCommandResponse("submit_identity_reset_oauth", ({ flowId }: { flowId: number }) => {
  const identityReset = currentSnapshot.state.domain.e2ee_trust.identity_reset;
  if (identityReset.kind !== "awaitingAuth" || identityReset.request_id !== flowId) {
    return currentSnapshot;
  }
  return setCurrentSnapshot({
    ...currentSnapshot,
    state: {
      ...currentSnapshot.state,
      domain: {
        ...currentSnapshot.state.domain,
      e2ee_trust: {
        ...currentSnapshot.state.domain.e2ee_trust,
        cross_signing: { kind: "missing" },
        key_backup: { kind: "disabled" },
        identity_reset: { kind: "idle" },
        devices: currentSnapshot.state.domain.e2ee_trust.devices.map((device) => ({
          ...device,
          trust_level: "unverified"
        }))
      }
      },
    }
  });
});
mock.setCommandResponse(
  "resolve_composer_key_action",
  ({
    surface,
    keyEvent,
    autocompleteOpen,
    sendEnabled
  }: {
    surface: ComposerSurface;
    keyEvent: ComposerKeyEvent;
    autocompleteOpen: boolean;
    sendEnabled: boolean;
  }) =>
    resolveComposerKeyActionFromSettings(
      currentSnapshot.state.domain.settings.values.keyboard.composer_send_shortcut,
      surface,
      keyEvent,
      {
        autocomplete_open: autocompleteOpen,
        send_enabled: sendEnabled
      }
    )
);
// #2341: a fixed shape, not Core's Markdown rendering (that is pinned in Rust):
// the draft's plain text, unformatted, so specs can drive the Preview surface.
mock.setCommandResponse(
  "render_composer_preview",
  ({ document }: { document: Parameters<typeof plainBodyFromDocument>[0] }) => {
    const body = plainBodyFromDocument(document);
    return body.trim()
      ? {
          kind: "message",
          body,
          message_kind: "text",
          sender_label: null,
          spoiler_spans: [],
          formatted: null,
          link_ranges: [],
          mentioned_user_ids: [],
          mentions_room: false
        }
      : { kind: "empty" };
  }
);
mock.setCommandResponse("create_room", () => setCurrentSnapshot(afterCreateRoomSnapshot()));
mock.setCommandResponse("create_space", () => setCurrentSnapshot(afterCreateSpaceSnapshot()));
mock.setCommandResponse("accept_invite", () => currentSnapshot);
mock.setCommandResponse("decline_invite", () => currentSnapshot);
mock.setCommandResponse("start_direct_message", () => ({ ...currentSnapshot, status: "opened" }));
mock.setCommandResponse("start_advisory_direct_message", () => ({
  ...currentSnapshot,
  status: "opened",
  draft: "seeded"
}));
mock.setCommandResponse("invite_user", () => currentSnapshot);
mock.setCommandResponse("open_invite_workflow", () => currentSnapshot);
mock.setCommandResponse("close_invite_workflow", () => currentSnapshot);
mock.setCommandResponse("search_invite_targets", () => currentSnapshot);
mock.setCommandResponse("select_invite_target", () => currentSnapshot);
mock.setCommandResponse("remove_invite_target", () => currentSnapshot);
mock.setCommandResponse("invite_targets", () => currentSnapshot);
mock.setCommandResponse("begin_composer_draft_renderer_generation", () => {
  composerRendererGeneration += 1;
  composerLeases.clear();
  return composerRendererGeneration.toString();
});
mock.setCommandResponse(
  "acquire_composer_draft_lease",
  ({
    accountHomeserver,
    accountUserId,
    accountDeviceId,
    target,
    rendererGeneration
  }: {
    accountHomeserver: string;
    accountUserId: string;
    accountDeviceId: string;
    target: ComposerTarget;
    rendererGeneration: string;
  }): ComposerDraftLeaseSnapshot => {
    if (
      rendererGeneration !== composerRendererGeneration.toString() ||
      currentSnapshot.state.domain.session.homeserver !== accountHomeserver ||
      currentSnapshot.state.domain.session.user_id !== accountUserId ||
      currentSnapshot.state.domain.session.device_id !== accountDeviceId
    ) {
      throw new Error("composer draft renderer generation is not current");
    }
    const composer = composerForTarget(target);
    if (!composer) {
      throw new Error("composer draft target is not active");
    }
    nextComposerLeaseId += 1;
    const leaseId = nextComposerLeaseId.toString();
    composerLeases.set(leaseId, {
      rendererGeneration,
      accountHomeserver,
      accountUserId,
      accountDeviceId,
      target
    });
    return {
      rendererGeneration,
      leaseId,
      revision: composer.draft_revision,
      lastAcceptedClearRevision: composer.last_accepted_clear_revision,
      hasAuthoritativeContent: composer.draft.length > 0
    };
  }
);
mock.setCommandResponse(
  "release_composer_draft_lease",
  ({ leaseId, rendererGeneration }: { leaseId: string; rendererGeneration: string }) => {
    const lease = composerLeases.get(leaseId);
    if (lease?.rendererGeneration !== rendererGeneration) {
      throw new Error("composer draft lease is not current");
    }
    composerLeases.delete(leaseId);
  }
);
mock.setCommandResponse("set_composer_draft", ({
  accountHomeserver,
  accountUserId,
  accountDeviceId,
  roomId,
  document,
  draftRevision
}: {
  accountHomeserver: string;
  accountUserId: string;
  accountDeviceId: string;
  roomId: string;
  document: ComposerDocument;
  draftRevision: ComposerDraftRevision;
}) => {
  if (
    currentSnapshot.state.domain.session.homeserver !== accountHomeserver ||
    currentSnapshot.state.domain.session.user_id !== accountUserId ||
    currentSnapshot.state.domain.session.device_id !== accountDeviceId ||
    currentSnapshot.state.ui.timeline.room_id !== roomId
  ) {
    return currentSnapshot;
  }
  if (
      compareComposerDraftRevisions(
      draftRevision,
      currentSnapshot.state.ui.timeline.composer.draft_revision
    ) <= 0
  ) {
    return currentSnapshot;
  }
  return setCurrentSnapshot({
    ...currentSnapshot,
    state: {
      ...currentSnapshot.state,
      ui: {
        ...currentSnapshot.state.ui,
      timeline: {
        ...currentSnapshot.state.ui.timeline,
        composer: {
          ...currentSnapshot.state.ui.timeline.composer,
          document,
          draft: plainBodyFromDocument(document),
          draft_revision: draftRevision
        }
      }
      },
    }
  });
});
// Clicking reply records set_composer_reply_target AND returns a reply-mode
// snapshot, so the subsequent composer submit dispatches send_reply.
mock.setCommandResponse("set_composer_reply_target", () =>
  setCurrentSnapshot(replyModeSnapshot())
);
mock.setCommandResponse("cancel_composer_reply", () => setCurrentSnapshot(readySnapshot()));
// send_reply / send_text return a correlated accepted response with the
// Rust-shaped revision tombstone.
let nextTextSendPendingBody: string | null = null;
/// Test-only: makes the next prepared send report `consumedDraft: true` (#1204).
let preparedSendConsumesDraftForTesting = false;
for (const command of ["send_reply", "send_text"] as const) {
  mock.setCommandResponse(command, async ({
    accountHomeserver,
    accountUserId,
    accountDeviceId,
    submissionId,
    transactionId: clientTransactionId,
    draftRevision
  }: {
    accountHomeserver: string;
    accountUserId: string;
    accountDeviceId: string;
    submissionId: string;
    transactionId: string;
    draftRevision: ComposerDraftRevision;
  }) => {
    if (!composerCommandAccountMatches({
      accountHomeserver,
      accountUserId,
      accountDeviceId
    })) {
      return { submissionId, outcome: "rejected", snapshot: currentSnapshot };
    }
    const composer = currentSnapshot.state.ui.timeline.composer;
    const next = {
      ...currentSnapshot,
      state: {
        ...currentSnapshot.state,
        ui: {
          ...currentSnapshot.state.ui,
          timeline: {
            ...currentSnapshot.state.ui.timeline,
            submission_registry: {
              accepted_submission_ids:
                currentSnapshot.state.ui.timeline.submission_registry.accepted_submission_ids.filter(
                  (id) => id !== submissionId
                ),
              settled_submission_ids: [
                ...currentSnapshot.state.ui.timeline.submission_registry.settled_submission_ids.filter(
                  (id) => id !== submissionId
                ),
                submissionId
              ]
            },
            composer: {
              ...composer,
              draft:
                compareComposerDraftRevisions(composer.draft_revision, draftRevision) > 0
                  ? composer.draft
                  : "",
              document:
                compareComposerDraftRevisions(composer.draft_revision, draftRevision) > 0
                  ? composer.document
                  : documentFromText(""),
              draft_revision: nextComposerDraftRevision(
                composer.draft_revision,
                draftRevision
              ),
              last_accepted_clear_revision:
                compareComposerDraftRevisions(composer.draft_revision, draftRevision) <= 0
                  ? nextComposerDraftRevision(composer.draft_revision, draftRevision)
                  : composer.last_accepted_clear_revision,
              mode: "Plain" as const
            }
          }
        }
      }
    };
    const sdkTransactionId = `harness-${submissionId}`;
    if (command === "send_text" && nextTextSendPendingBody !== null) {
      const body = nextTextSendPendingBody;
      nextTextSendPendingBody = null;
      externalCoreEventPushSeen = true;
      await emit(CORE_EVENT_NAME, {
        kind: "Timeline",
        event: {
          ItemsUpdated: {
            key: roomTimelineKey(USER_ID, ROOM_ID),
            generation: 1,
            batch_id: 9_000,
            diffs: [
              {
                PushBack: {
                  item: {
                    id: { Transaction: { transaction_id: clientTransactionId } },
                    sender: USER_ID,
                    body,
                    timestamp_ms: 1_800_000_003_000,
                    in_reply_to_event_id: null,
                    thread_root: null,
                    thread_summary: null,
                    reactions: [],
                    can_react: false,
                    is_redacted: false,
                    is_hidden: false,
                    can_redact: false,
                    is_edited: false,
                    can_edit: false,
                    send_state: { kind: "sending" }
                  }
                }
              }
            ]
          }
        }
      });
    }
    return {
      submissionId,
      outcome: "accepted",
      transactionId: sdkTransactionId,
      snapshot: setCurrentSnapshot(next)
    };
  });
}
mock.setCommandResponse(
  "open_thread",
  ({ roomId, rootEventId }: { roomId: string; rootEventId: string }) => {
    const next: DesktopSnapshot = {
      ...currentSnapshot,
      state: {
        ...currentSnapshot.state,
        ui: {
          ...currentSnapshot.state.ui,
          thread: {
            kind: "open",
            room_id: roomId,
            root_event_id: rootEventId,
            intent: "existingThread",
            is_subscribed: true,
            staged_uploads: [],
          composer: {
            accepted_submission_ids: [],
            pending_transaction_id: null,
              draft_revision: COMPOSER_DRAFT_REVISION_ZERO,
              last_accepted_clear_revision: COMPOSER_DRAFT_REVISION_ZERO,
              draft: "",
              document: { version: 2, inlines: [] },
              mode: "Plain"
            }
          }
        },
        domain: {
          ...currentSnapshot.state.domain,
          thread_attention: {
            kind: "tracking",
            room_id: roomId,
            root_event_id: rootEventId,
            notification_count: 0,
            highlight_count: 0,
            live_event_marker_count: 0
          }
        }
      },
      thread: null
    };
    return setCurrentSnapshot(next);
  }
);
mock.setCommandResponse(
  "set_thread_composer_draft",
  ({
    accountHomeserver,
    accountUserId,
    accountDeviceId,
    roomId,
    rootEventId,
    document,
    draftRevision
  }: {
    accountHomeserver: string;
    accountUserId: string;
    accountDeviceId: string;
    roomId: string;
    rootEventId: string;
    document: ComposerDocument;
    draftRevision: ComposerDraftRevision;
  }) => {
    const thread = currentSnapshot.state.ui.thread;
    if (
      thread.kind !== "open" ||
      currentSnapshot.state.domain.session.homeserver !== accountHomeserver ||
      currentSnapshot.state.domain.session.user_id !== accountUserId ||
      currentSnapshot.state.domain.session.device_id !== accountDeviceId ||
      thread.room_id !== roomId ||
      thread.root_event_id !== rootEventId ||
      !thread.composer
    ) {
      return currentSnapshot;
    }
    if (compareComposerDraftRevisions(draftRevision, thread.composer.draft_revision) <= 0) {
      return currentSnapshot;
    }
    const next: DesktopSnapshot = {
      ...currentSnapshot,
      state: {
        ...currentSnapshot.state,
        ui: {
          ...currentSnapshot.state.ui,
        thread: {
          ...thread,
          composer: {
            ...thread.composer,
            document,
            draft: plainBodyFromDocument(document),
            draft_revision: draftRevision
          }
        }
        },
      }
    };
    return setCurrentSnapshot(next);
  }
);
mock.setCommandResponse(
  "send_thread_reply",
  ({ accountHomeserver, accountUserId, accountDeviceId, submissionId, roomId, rootEventId, document, draftRevision }: {
    accountHomeserver: string;
    accountUserId: string;
    accountDeviceId: string;
    submissionId: string;
    roomId: string;
    rootEventId: string;
    document: ComposerDocument;
    draftRevision: ComposerDraftRevision;
  }) => {
    if (!composerCommandAccountMatches({
      accountHomeserver,
      accountUserId,
      accountDeviceId
    })) {
      return { submissionId, outcome: "rejected", snapshot: currentSnapshot };
    }
    const thread = currentSnapshot.state.ui.thread;
    if (
      thread.kind !== "open" ||
      thread.room_id !== roomId ||
      thread.root_event_id !== rootEventId ||
      !thread.composer ||
      thread.composer.pending_transaction_id ||
      plainBodyFromDocument(document).trim().length === 0
    ) {
      return { submissionId, outcome: "rejected", snapshot: currentSnapshot };
    }
    const next: DesktopSnapshot = {
      ...currentSnapshot,
      state: {
        ...currentSnapshot.state,
        ui: {
          ...currentSnapshot.state.ui,
        thread: {
          ...thread,
          composer: {
            ...thread.composer,
            draft:
              compareComposerDraftRevisions(thread.composer.draft_revision, draftRevision) > 0
                ? thread.composer.draft
                : "",
            document:
              compareComposerDraftRevisions(thread.composer.draft_revision, draftRevision) > 0
                ? thread.composer.document
                : documentFromText(""),
            draft_revision: nextComposerDraftRevision(
              thread.composer.draft_revision,
              draftRevision
            ),
            last_accepted_clear_revision:
              compareComposerDraftRevisions(thread.composer.draft_revision, draftRevision) <= 0
                ? nextComposerDraftRevision(thread.composer.draft_revision, draftRevision)
                : thread.composer.last_accepted_clear_revision,
            pending_transaction_id: null
          }
        }
        },
      }
    };
    return {
      submissionId,
      outcome: "accepted",
      transactionId: `harness-${submissionId}`,
      snapshot: setCurrentSnapshot(next)
    };
  }
);
mock.setCommandResponse("close_thread", () => {
  const next: DesktopSnapshot = {
    ...currentSnapshot,
    state: {
      ...currentSnapshot.state,
      ui: {
        ...currentSnapshot.state.ui,
        thread: { kind: "closed" }
      },
      domain: {
        ...currentSnapshot.state.domain,
        thread_attention: { kind: "closed" }
      }
    },
    thread: null
  };
  return setCurrentSnapshot(next);
});
mock.setCommandResponse("submit_search", ({ query }: { query?: string }) => {
  const next = readySnapshot();
  next.state.domain.search = {
    kind: "results",
    request_id: 1,
    query: String(query ?? "Alpha"),
    scope: "currentRoom",
    results: [
      {
        room_id: ROOM_ID,
        event_id: SEED_EVENT_ID,
        sender: USER_ID,
        timestamp_ms: 1_800_000_000_000,
        score_millis: 950,
        snippet: "Alpha keyword update from demo coordinator.",
        match_field: "messageBody",
        highlights: [{ start_utf16: 0, end_utf16: 5 }],
        match_kind: "exact"
      }
    ]
  };
  return setCurrentSnapshot(next);
});
mock.setCommandResponse(
  "select_search_result",
  ({ roomId, eventId }: { roomId: string; eventId: string }) => {
    const next: DesktopSnapshot = {
      ...currentSnapshot,
      state: {
        ...currentSnapshot.state,
        ui: {
          ...currentSnapshot.state.ui,
          navigation: {
            ...currentSnapshot.state.ui.navigation,
            active_room_id: roomId,
            main_timeline_anchor: { event_id: eventId },
            event_navigation: {
              kind: "anchored",
              generation: (currentSnapshot.state.ui.navigation.event_navigation.kind === "idle"
                ? 0
                : currentSnapshot.state.ui.navigation.event_navigation.generation) + 1,
              source: "search"
            }
          },
          timeline: {
            ...currentSnapshot.state.ui.timeline,
            room_id: roomId,
            is_subscribed: true
          },
          thread: { kind: "closed" },
          focused_context: { kind: "closed" }
        },
        domain: {
          ...currentSnapshot.state.domain,
          thread_attention: { kind: "closed" }
        }
      }
    };
    return setCurrentSnapshot(next);
  }
);
mock.setCommandResponse("close_search", () => {
  const next: DesktopSnapshot = {
    ...currentSnapshot,
    state: {
      ...currentSnapshot.state,
      domain: {
        ...currentSnapshot.state.domain,
        search: { kind: "closed" }
      }
    }
  };
  return setCurrentSnapshot(next);
});
mock.setCommandResponse(
  "open_activity_event",
  ({ roomId, eventId }: { roomId: string; eventId: string }) => {
    const next: DesktopSnapshot = {
      ...currentSnapshot,
      state: {
        ...currentSnapshot.state,
        ui: {
          ...currentSnapshot.state.ui,
          navigation: {
            ...currentSnapshot.state.ui.navigation,
            active_room_id: roomId,
            main_timeline_anchor: { event_id: eventId },
            event_navigation: {
              kind: "anchored",
              generation: (currentSnapshot.state.ui.navigation.event_navigation.kind === "idle"
                ? 0
                : currentSnapshot.state.ui.navigation.event_navigation.generation) + 1,
              source: "activity"
            },
            room_scroll_anchors: {
              ...(currentSnapshot.state.ui.navigation.room_scroll_anchors ?? {}),
              [roomId]: {
                event_id: eventId,
                edge: "bottom",
                offset_px: 0,
                updated_at_ms: Date.now()
              }
            }
          },
          timeline: {
            ...currentSnapshot.state.ui.timeline,
            room_id: roomId,
            is_subscribed: true
          },
          thread: { kind: "closed" },
          focused_context: { kind: "closed" }
        },
        domain: {
          ...currentSnapshot.state.domain,
          thread_attention: { kind: "closed" }
        }
      }
    };
    return setCurrentSnapshot(next);
  }
);
mock.setCommandResponse(
  "open_pinned_event",
  ({ roomId, eventId }: { roomId: string; eventId: string }) => {
    const next = currentSnapshot;
    next.state.ui.navigation.active_room_id = roomId;
    next.state.ui.navigation.main_timeline_anchor = { event_id: eventId };
    next.state.ui.navigation.event_navigation = {
      kind: "anchored",
      generation: (next.state.ui.navigation.event_navigation.kind === "idle"
        ? 0
        : next.state.ui.navigation.event_navigation.generation) + 1,
      source: "pinned"
    };
    next.state.ui.timeline.room_id = roomId;
    next.state.ui.timeline.is_subscribed = true;
    next.state.ui.focused_context = { kind: "closed" };
    return setCurrentSnapshot(next);
  }
);
mock.setCommandResponse("close_focused_context", () => {
  const next: DesktopSnapshot = {
    ...currentSnapshot,
    state: {
      ...currentSnapshot.state,
      ui: {
        ...currentSnapshot.state.ui,
        navigation: {
          ...currentSnapshot.state.ui.navigation,
          main_timeline_anchor: null
        },
        focused_context: { kind: "closed" }
      },
    }
  };
  return setCurrentSnapshot(next);
});
mock.setCommandResponse("send_reaction", () => currentSnapshot);
mock.setCommandResponse("start_poll", () => currentSnapshot);
mock.setCommandResponse("cast_poll_vote", () => currentSnapshot);
mock.setCommandResponse("end_poll", () => currentSnapshot);
mock.setCommandResponse("redact_reaction", () => currentSnapshot);
mock.setCommandResponse("edit_message", () => currentSnapshot);
mock.setCommandResponse("redact_message", () => currentSnapshot);
mock.setCommandResponse("set_room_tag", () => currentSnapshot);
mock.setCommandResponse("remove_room_tag", () => currentSnapshot);
mock.setCommandResponse("load_room_settings", ({ roomId }: { roomId: string }) => {
  const room = currentSnapshot.state.domain.rooms.find((candidate) => candidate.room_id === roomId);
  const next: DesktopSnapshot = {
    ...currentSnapshot,
    state: {
      ...currentSnapshot.state,
      domain: {
        ...currentSnapshot.state.domain,
      room_management: {
        selected_room_id: roomId,
        settings: {
          room_id: roomId,
          name: room?.display_name ?? null,
          topic: null,
          avatar_url: null,
          join_rule: "invite",
          history_visibility: "shared",
          permissions: {
            can_edit_settings: true,
            can_change_join_rule: true,
            can_change_topic: true,
            can_edit_roles: true,
            can_invite: true,
            can_kick: true,
            can_ban: true,
            can_unban: true
          },
          members: [
            {
              user_id: "@harness-ada:example.invalid",
              display_name: "Harness Ada",
              display_label: "Harness Ada",
              original_display_label: "Harness Ada",
              avatar_url: null,
              power_level: 100,
              role: "administrator",
              membership: "joined" as const,
              role_options: [
                { power_level: 50, role: "moderator", requires_confirmation: true },
                { power_level: 0, role: "user", requires_confirmation: true }
              ]
            },
            {
              user_id: "@harness-grace:example.invalid",
              display_name: "Harness Grace",
              display_label: "Harness Grace",
              original_display_label: "Harness Grace",
              avatar_url: null,
              power_level: 50,
              role: "moderator",
              membership: "joined" as const,
              role_options: [
                { power_level: 100, role: "administrator", requires_confirmation: true },
                { power_level: 0, role: "user", requires_confirmation: false }
              ]
            },
            {
              user_id: "@harness-linus:example.invalid",
              display_name: "Harness Linus",
              display_label: "Harness Linus",
              original_display_label: "Harness Linus",
              avatar_url: null,
              power_level: 0,
              role: "user",
              membership: "joined" as const,
              role_options: [
                { power_level: 100, role: "administrator", requires_confirmation: true },
                { power_level: 50, role: "moderator", requires_confirmation: false }
              ]
            }
          ]
        },
        operation: { kind: "idle" }
      }
      },
    }
  };
  return setCurrentSnapshot(next);
});
mock.setCommandResponse(
  "load_space_members",
  ({ spaceId, generation }: { spaceId: string; generation: number }) => {
    if (spaceId !== SPACE_ID || currentSnapshot.state.ui.navigation.active_space_id !== spaceId) {
      return currentSnapshot;
    }
    return setCurrentSnapshot({
      ...currentSnapshot,
      state: {
        ...currentSnapshot.state,
        domain: {
          ...currentSnapshot.state.domain,
          space_members: {
            selected_space_id: spaceId,
            generation,
            space_joined: [
              {
                user_id: "@harness-ada:example.invalid",
                display_name: "Harness Ada",
                display_label: "Harness Ada",
                original_display_label: "Harness Ada",
                avatar_url: null,
                power_level: 100,
                role: "administrator",
                membership: "space_joined",
                child_room_ids: [],
                invite_pending: false,
                role_options: []
              },
              {
                user_id: "@harness-role-target:example.invalid",
                display_name: "Harness Role Target",
                display_label: "Harness Role Target",
                original_display_label: "Harness Role Target",
                avatar_url: null,
                power_level: 0,
                role: "user",
                membership: "space_joined",
                child_room_ids: [],
                invite_pending: false,
                role_options: roleOptionsForHarnessResponse(0)
              }
            ],
            space_invited: [
              {
                user_id: "@harness-grace:example.invalid",
                display_name: "Harness Grace",
                display_label: "Harness Grace",
                original_display_label: "Harness Grace",
                avatar_url: null,
                power_level: null,
                role: "user",
                membership: "space_invited",
                child_room_ids: [],
                invite_pending: true,
                role_options: []
              }
            ],
            child_room_only: [
              {
                user_id: "@harness-linus:example.invalid",
                display_name: "Harness Linus",
                display_label: "Harness Linus",
                original_display_label: "Harness Linus",
                avatar_url: null,
                power_level: 0,
                role: "user",
                membership: "child_room_only",
                child_room_ids: [ROOM_ID],
                invite_pending: false,
                role_options: []
              }
            ],
            child_room_count: 1,
            complete_child_room_count: 0,
            incomplete_child_room_count: 1,
            power_levels_revision: "revision-1",
            can_edit_roles: true,
            operation: { kind: "idle" }
          }
        }
      }
    });
  }
);
mock.setCommandResponse(
  "update_space_member_role",
  ({ spaceId, userId, generation, powerLevel }: { spaceId: string; userId: string; generation: number; powerLevel: number }) => {
    const members = currentSnapshot.state.domain.space_members;
    const target = members.space_joined.find((entry) => entry.user_id === userId);
    if (
      !target ||
      members.selected_space_id !== spaceId ||
      members.generation !== generation
    ) {
      return currentSnapshot;
    }
    const role = powerLevel === 100 ? "administrator" : powerLevel === 50 ? "moderator" : "user";
    return setCurrentSnapshot({
      ...currentSnapshot,
      state: {
        ...currentSnapshot.state,
        domain: {
          ...currentSnapshot.state.domain,
          space_members: {
            ...members,
            power_levels_revision: `revision-${generation + 1}`,
            space_joined: members.space_joined.map((entry) =>
              entry.user_id === userId
                ? {
                    ...entry,
                    power_level: powerLevel,
                    role,
                    role_options: roleOptionsForHarnessResponse(powerLevel)
                  }
                : entry
            ),
            operation: { kind: "idle" }
          }
        }
      }
    });
  }
);
mock.setCommandResponse("invite_user_to_space", ({ userId }: { userId: string }) => {
  const members = currentSnapshot.state.domain.space_members;
  const candidate = members.child_room_only.find((member) => member.user_id === userId);
  if (!candidate) {
    return currentSnapshot;
  }
  return setCurrentSnapshot({
    ...currentSnapshot,
    state: {
      ...currentSnapshot.state,
      domain: {
        ...currentSnapshot.state.domain,
        space_members: {
          ...members,
          space_invited: [
            ...members.space_invited,
            { ...candidate, membership: "space_invited", invite_pending: true }
          ],
          child_room_only: members.child_room_only.filter((member) => member.user_id !== userId),
          operation: { kind: "idle" }
        }
      }
    }
  });
});
mock.setCommandResponse("cancel_space_invite", ({ userId }: { userId: string }) => {
  const members = currentSnapshot.state.domain.space_members;
  const candidate = members.space_invited.find((member) => member.user_id === userId);
  if (!candidate) {
    return currentSnapshot;
  }
  return setCurrentSnapshot({
    ...currentSnapshot,
    state: {
      ...currentSnapshot.state,
      domain: {
        ...currentSnapshot.state.domain,
        space_members: {
          ...members,
          space_invited: members.space_invited.filter((member) => member.user_id !== userId),
          child_room_only:
            candidate.child_room_ids.length > 0
              ? [
                  ...members.child_room_only,
                  { ...candidate, membership: "child_room_only", invite_pending: false }
                ]
              : members.child_room_only,
          operation: { kind: "idle" }
        }
      }
    }
  });
});
mock.setCommandResponse("start_room_crawl", ({ roomId }: { roomId: string }) => {
  return setCurrentSnapshot({
    ...currentSnapshot,
    state: {
      ...currentSnapshot.state,
      domain: {
        ...currentSnapshot.state.domain,
        search_crawler: {
          rooms: {
            ...currentSnapshot.state.domain.search_crawler.rooms,
            [roomId]: { kind: "queued" }
          },
          last_active: {
            room_id: roomId,
            updated_at_ms: Date.now(),
            status: "queued",
            processed: 0,
            indexed: 0
          }
        }
      },
    }
  });
});
mock.setCommandResponse("stop_room_crawl", ({ roomId }: { roomId: string }) => {
  // Transition to idle (matching Rust contract) so the status row stays visible
  // with a Start button instead of disappearing from the list.
  return setCurrentSnapshot({
    ...currentSnapshot,
    state: {
      ...currentSnapshot.state,
      domain: {
        ...currentSnapshot.state.domain,
        search_crawler: {
          rooms: {
            ...currentSnapshot.state.domain.search_crawler.rooms,
            [roomId]: { kind: "idle" }
          },
          last_active: currentSnapshot.state.domain.search_crawler.last_active
        }
      },
    }
  });
});
mock.setCommandResponse("update_room_setting", () => currentSnapshot);
mock.setCommandResponse("moderate_room_member", () => currentSnapshot);
mock.setCommandResponse("update_room_member_role", () => currentSnapshot);
mock.setCommandResponse("pin_event", () => currentSnapshot);
mock.setCommandResponse("unpin_event", () => currentSnapshot);
mock.setCommandResponse("list_saved_messages", () => currentSnapshot);
mock.setCommandResponse("save_message", () => currentSnapshot);
mock.setCommandResponse("unsave_message", () => currentSnapshot);
mock.setCommandResponse("list_image_packs", () => currentSnapshot);
mock.setCommandResponse("load_room_image_packs", () => currentSnapshot);
mock.setCommandResponse("create_image_pack", () => currentSnapshot);
mock.setCommandResponse("delete_image_pack", () => currentSnapshot);
mock.setCommandResponse("add_image_pack_image", () => currentSnapshot);
mock.setCommandResponse("remove_image_pack_image", () => currentSnapshot);
mock.setCommandResponse("set_image_pack_shortcode", () => currentSnapshot);
mock.setCommandResponse("import_image_pack", () => currentSnapshot);
mock.setCommandResponse("export_image_pack", () => currentSnapshot);
mock.setCommandResponse("download_image_pack_thumbnail", () => currentSnapshot);
mock.setCommandResponse("resolve_composer_shortcodes", () => []);
mock.setCommandResponse("send_sticker", () => currentSnapshot);
let harnessGifRequestSeq = 1;
const HARNESS_GIF_CATALOG = [
  {
    id: "harness-gif-1",
    title: "Synthetic Celebration",
    preview_url: "https://media.giphy.com/media/harness1/200w.gif",
    media_url: "https://media.giphy.com/media/harness1/giphy.gif",
    width: 320,
    height: 240,
    preview_width: 200,
    preview_height: 150
  },
  {
    id: "harness-gif-2",
    title: "Synthetic Wave",
    preview_url: "https://media.giphy.com/media/harness2/200w.gif",
    media_url: "https://media.giphy.com/media/harness2/giphy.gif",
    width: 280,
    height: 200,
    preview_width: 200,
    preview_height: 142
  }
];
const HARNESS_ANIMATED_GIF_DATA_URL =
  "data:image/gif;base64,R0lGODlhAgACAIAHAP8AAAD/ACH5BAkKAAEALAAAAAACAAIAAgIElI+pBwA7";
mock.setCommandResponse("set_gif_provider_api_key", ({ apiKey }: { apiKey: string }) => {
  const valid = apiKey.trim().length > 0;
  return setCurrentSnapshot({
    ...currentSnapshot,
    state: {
      ...currentSnapshot.state,
      domain: {
        ...currentSnapshot.state.domain,
        gif_picker: {
          ...currentSnapshot.state.domain.gif_picker,
          api_key_configured: valid ? true : currentSnapshot.state.domain.gif_picker.api_key_configured,
          key_mutation: valid ? { kind: "idle" } : { kind: "failed", failure_kind: "invalid_secret" }
        }
      }
    }
  });
});
mock.setCommandResponse("clear_gif_provider_api_key", () =>
  setCurrentSnapshot({
    ...currentSnapshot,
    state: {
      ...currentSnapshot.state,
      domain: {
        ...currentSnapshot.state.domain,
        gif_picker: {
          ...currentSnapshot.state.domain.gif_picker,
          api_key_configured: false,
          key_mutation: { kind: "idle" },
          search: { kind: "idle" }
        }
      }
    }
  })
);
mock.setCommandResponse(
  "query_gif_picker",
  ({ kind, query }: { kind: "trending" | "search"; query: string }) => {
    const reqId = harnessGifRequestSeq++;
    const gp = currentSnapshot.state.domain.gif_picker;
    const enabled = currentSnapshot.state.domain.settings.values.gif_picker.enabled;
    let search: DesktopSnapshot["state"]["domain"]["gif_picker"]["search"];
    if (!enabled) {
      search = { kind: "failed", request_id: reqId, query_kind: kind, failure_kind: "disabled" };
    } else if (!gp.api_key_configured) {
      search = { kind: "failed", request_id: reqId, query_kind: kind, failure_kind: "missing_api_key" };
    } else if (query.trim().toLowerCase() === "__offline__") {
      search = { kind: "failed", request_id: reqId, query_kind: kind, failure_kind: "offline_or_unreachable" };
    } else {
      const term = query.trim().toLowerCase();
      const filtered =
        kind === "search" && term
          ? HARNESS_GIF_CATALOG.filter((item) => item.title.toLowerCase().includes(term))
          : HARNESS_GIF_CATALOG;
      search = {
        kind: "ready",
        request_id: reqId,
        query_kind: kind,
        results: filtered,
        has_more: false,
        next_offset: filtered.length
      };
    }
    return setCurrentSnapshot({
      ...currentSnapshot,
      state: {
        ...currentSnapshot.state,
        domain: {
          ...currentSnapshot.state.domain,
          gif_picker: {
            ...gp,
            search
          }
        }
      }
    });
  }
);
mock.setCommandResponse("fetch_remote_gif_media", ({ url }: { url: string }) => {
  const gp = currentSnapshot.state.domain.gif_picker;
  const enabled = currentSnapshot.state.domain.settings.values.gif_picker.enabled;
  const nextEntry: DesktopSnapshot["state"]["domain"]["gif_picker"]["media_cache"][string] = !enabled
    ? { kind: "failed", failure_kind: "disabled" }
    : {
        kind: "ready",
        source_ref: HARNESS_ANIMATED_GIF_DATA_URL,
        width: 320,
        height: 240,
        byte_count: 1024
      };
  return setCurrentSnapshot({
    ...currentSnapshot,
    state: {
      ...currentSnapshot.state,
      domain: {
        ...currentSnapshot.state.domain,
        gif_picker: {
          ...gp,
          media_cache: {
            ...gp.media_cache,
            [url]: nextEntry
          }
        }
      }
    }
  });
});
mock.setCommandResponse("reset_gif_picker_search", () =>
  setCurrentSnapshot({
    ...currentSnapshot,
    state: {
      ...currentSnapshot.state,
      domain: {
        ...currentSnapshot.state.domain,
        gif_picker: {
          ...currentSnapshot.state.domain.gif_picker,
          search: { kind: "idle" }
        }
      }
    }
  })
);
mock.setCommandResponse("stage_upload_bytes", ({ target, items }: {
  target: ComposerTarget;
  items: StageUploadBytesRequestItem[];
}) => {
  const existing = stagedUploadsForTarget(currentSnapshot, target);
  if (existing === null) return currentSnapshot;
  // Caption seeding is Core's decision (#1194); this fake only stages, so the
  // harness never grows a second implementation of that policy.
  const next = replaceStagedUploadsForTarget(currentSnapshot, target, [
    ...existing,
    ...items.map((item) => preparedHarnessItem(target, item))
  ]);
  return setCurrentSnapshot(next);
});
mock.setCommandResponse("select_staged_upload_output", ({ target, stagedId, selection }: {
  target: ComposerTarget;
  stagedId: string;
  selection: StagedUploadOutputSelection;
}) => {
  const items = stagedUploadsForTarget(currentSnapshot, target);
  if (items === null) return currentSnapshot;
  const nextItems = items.map((item) => {
    if (item.staged_id !== stagedId || item.preparation.kind !== "ready") return item;
    const prepared = item.preparation.variants.find(
      (variant) =>
        variant.resize === selection.resize && variant.format_choice === selection.format
    );
    // Mirrors the Rust store: an already-prepared pair is adopted immediately,
    // an unprepared pair becomes pending under a fresh generation.
    if (!prepared) {
      return {
        ...item,
        preparation: {
          ...item.preparation,
          selected: selection,
          pending: selection,
          generation: item.preparation.generation + 1
        }
      };
    }
    return {
      ...item,
      filename: prepared.filename,
      mime_type: prepared.mime_type,
      byte_count: prepared.byte_count,
      kind:
        item.kind.kind === "image"
          ? { kind: "image" as const, width: prepared.width, height: prepared.height }
          : item.kind,
      preparation: {
        ...item.preparation,
        selected: selection,
        pending: null
      }
    };
  });
  return setCurrentSnapshot(replaceStagedUploadsForTarget(currentSnapshot, target, nextItems));
});
mock.setCommandResponse("prepared_upload_preview", ({ target, stagedId, variantId }: {
  target: ComposerTarget;
  stagedId: string;
  variantId: string;
}) => preparedUploadBytes.get(preparedUploadKey(target, stagedId, variantId)) ?? []);
mock.setCommandResponse("retry_staged_upload_preparation", () => currentSnapshot);
mock.setCommandResponse("use_original_staged_upload", ({ target, stagedId }: {
  target: ComposerTarget;
  stagedId: string;
}) => {
  const items = stagedUploadsForTarget(currentSnapshot, target);
  if (items === null) return currentSnapshot;
  const nextItems = items.map((item) => {
    if (item.staged_id !== stagedId || item.preparation.kind !== "ready") return item;
    const original = item.preparation.variants.find(
      (variant) => variant.resize === "original" && variant.format_choice === "keep"
    );
    return original
      ? {
          ...item,
          filename: original.filename,
          mime_type: original.mime_type,
          byte_count: original.byte_count,
          preparation: {
            ...item.preparation,
            selected: { resize: "original" as const, format: "keep" as const },
            pending: null
          }
        }
      : item;
  });
  return setCurrentSnapshot(replaceStagedUploadsForTarget(currentSnapshot, target, nextItems));
});
mock.setCommandResponse("send_prepared_uploads", ({
  accountHomeserver,
  accountUserId,
  accountDeviceId,
  target,
  draftRevision
}: {
  accountHomeserver: string;
  accountUserId: string;
  accountDeviceId: string;
  target: ComposerTarget;
  draftRevision: ComposerDraftRevision;
}) => {
  if (!composerCommandAccountMatches({
    accountHomeserver,
    accountUserId,
    accountDeviceId
  })) {
    return currentSnapshot;
  }
  for (const key of preparedUploadBytes.keys()) {
    if (key.startsWith(`${composerTargetKey(target)}:`)) preparedUploadBytes.delete(key);
  }
  // #1130: the staged-attachment send settles the composer draft revision
  // without consuming its text, so it removes the sent items and leaves the
  // typed draft in the composer.
  const withoutUploads = replaceStagedUploadsForTarget(currentSnapshot, target, []);
  const settled =
    target.kind === "main"
      ? {
          ...withoutUploads,
          state: {
            ...withoutUploads.state,
            ui: {
              ...withoutUploads.state.ui,
              timeline: {
                ...withoutUploads.state.ui.timeline,
                composer: {
                  ...withoutUploads.state.ui.timeline.composer,
                  draft_revision: nextComposerDraftRevision(
                    withoutUploads.state.ui.timeline.composer.draft_revision,
                    draftRevision
                  )
                }
              }
            }
          }
        }
      : withoutUploads;
  // #1130/#1204: Core owns whether a send consumed the draft; this fake reports the
  // switch below — never a policy of its own. A consuming send is modelled as the
  // Rust-shaped settlement it is: the composer draft is empty and the accepted clear
  // token has advanced, so the renderer's fallback agrees with the cleared overlay.
  const settledSnapshot =
    preparedSendConsumesDraftForTesting && target.kind === "main"
      ? {
          ...settled,
          state: {
            ...settled.state,
            ui: {
              ...settled.state.ui,
              timeline: {
                ...settled.state.ui.timeline,
                composer: {
                  ...settled.state.ui.timeline.composer,
                  draft: "",
                  document: { version: 2 as const, inlines: [] },
                  last_accepted_clear_revision:
                    settled.state.ui.timeline.composer.draft_revision
                }
              }
            }
          }
        }
      : settled;
  setCurrentSnapshot(settledSnapshot);
  // Publish the settled snapshot through the harness's own state update (which bumps
  // the generation the receipt must carry), so the renderer applies it through the
  // real receipt reconciliation path.
  harnessControl.pushStateUpdate();
  return {
    protocolVersion: 1,
    publishedGeneration: currentSnapshot.state_generation ?? 0,
    consumedDraft: preparedSendConsumesDraftForTesting
  };
});
mock.setCommandResponse("update_staged_upload_caption", ({ target, stagedId, document }: {
  target: ComposerTarget;
  stagedId: string;
  document: ComposerDocument | null;
}) => {
  const normalized = document && plainBodyFromDocument(document).trim() ? document : null;
  const items = stagedUploadsForTarget(currentSnapshot, target);
  if (items === null) return currentSnapshot;
  const nextItems = items.map((item) =>
    item.staged_id === stagedId
      ? {
          ...item,
          caption: normalized
        }
      : item
  );
  return setCurrentSnapshot(replaceStagedUploadsForTarget(currentSnapshot, target, nextItems));
});
mock.setCommandResponse("update_staged_upload_compression", ({ stagedId, compressionChoice }: {
  stagedId: string;
  compressionChoice: StagedUploadCompressionChoice;
}) =>
  setCurrentSnapshot({
    ...currentSnapshot,
    state: {
      ...currentSnapshot.state,
      ui: {
        ...currentSnapshot.state.ui,
      timeline: {
        ...currentSnapshot.state.ui.timeline,
        staged_uploads: currentSnapshot.state.ui.timeline.staged_uploads.map((item) =>
          item.staged_id === stagedId ? { ...item, compression_choice: compressionChoice } : item
        )
      }
      },
    }
  })
);
mock.setCommandResponse("clear_upload_staging", ({ target }: { target: ComposerTarget }) =>
  setCurrentSnapshot(replaceStagedUploadsForTarget(currentSnapshot, target, []))
);
mock.setCommandResponse("download_media", () => currentSnapshot);
mock.setCommandResponse("load_message_source", () => currentSnapshot);
mock.setCommandResponse("forward_message", () => currentSnapshot);
mock.setCommandResponse("send_read_receipt", () => currentSnapshot);
mock.setCommandResponse("set_fully_read", () => currentSnapshot);
mock.setCommandResponse("set_typing", () => currentSnapshot);
mock.setCommandResponse("set_presence", () => currentSnapshot);
mock.setCommandResponse("set_display_name", ({ displayName }: { displayName: string | null }) => {
  const normalized = displayName?.trim() ? displayName.trim() : null;
  return setCurrentSnapshot({
    ...currentSnapshot,
    state: {
      ...currentSnapshot.state,
      domain: {
        ...currentSnapshot.state.domain,
      profile: {
        ...currentSnapshot.state.domain.profile,
        own: {
          ...currentSnapshot.state.domain.profile.own,
          display_name: normalized
        },
        update: { kind: "idle" }
      }
      },
    }
  });
});
mock.setCommandResponse(
  "set_local_user_alias",
  ({ userId, alias }: { userId: string; alias: string | null }) => {
    const normalizedUserId = userId.trim();
    const normalizedAlias = alias?.trim() ? alias.trim() : null;
    if (!normalizedUserId) {
      return currentSnapshot;
    }
    return setCurrentSnapshot(projectAliasSnapshot(currentSnapshot, normalizedUserId, normalizedAlias));
  }
);
mock.setCommandResponse("set_avatar", () =>
  setCurrentSnapshot({
    ...currentSnapshot,
    state: {
      ...currentSnapshot.state,
      domain: {
        ...currentSnapshot.state.domain,
      profile: {
        ...currentSnapshot.state.domain.profile,
        own: {
          ...currentSnapshot.state.domain.profile.own,
          avatar: {
            mxc_uri: "mxc://harness/avatar",
            thumbnail: { kind: "notRequested" }
          }
        },
        update: { kind: "idle" }
      }
      },
    }
  })
);
mock.setCommandResponse("paginate_timeline_backwards", () => currentSnapshot);
mock.setCommandResponse("paginate_thread_timeline_backwards", () => currentSnapshot);
mock.setCommandResponse("paginate_timeline", () => currentSnapshot);

function projectAliasSnapshot(
  snapshot: DesktopSnapshot,
  userId: string,
  alias: string | null
): DesktopSnapshot {
  const existingProfile = snapshot.state.domain.profile.users[userId];
  const dmRoom = snapshot.state.domain.rooms.find(
    (room) => room.is_dm && room.dm_user_ids.includes(userId)
  );
  const originalDisplayLabel =
    existingProfile?.original_display_label.trim() ||
    existingProfile?.display_name?.trim() ||
    dmRoom?.original_display_label.trim() ||
    dmRoom?.display_name.trim() ||
    userId;
  const displayLabel = alias ?? originalDisplayLabel;
  const localAliases = { ...snapshot.state.domain.profile.local_aliases };
  if (alias) {
    localAliases[userId] = alias;
  } else {
    delete localAliases[userId];
  }
  const profile = {
    user_id: userId,
    display_name:
      existingProfile?.display_name ??
      (originalDisplayLabel === userId ? null : originalDisplayLabel),
    display_label: displayLabel,
    original_display_label: originalDisplayLabel,
    mention_search_terms: uniqueNonBlank([displayLabel, originalDisplayLabel, userId]),
    avatar: existingProfile?.avatar ?? null
  };
  return {
    ...snapshot,
    state: {
      ...snapshot.state,
      domain: {
        ...snapshot.state.domain,
      profile: {
        ...snapshot.state.domain.profile,
        users: {
          ...snapshot.state.domain.profile.users,
          [userId]: profile
        },
        local_aliases: localAliases,
        local_alias_update: { kind: "idle" }
      },
      rooms: snapshot.state.domain.rooms.map((room) =>
        room.is_dm && room.dm_user_ids.includes(userId)
          ? {
              ...room,
              display_label: displayLabel,
              original_display_label: originalDisplayLabel
            }
          : room
      ),
      room_management:
        snapshot.state.domain.room_management.settings === null
          ? snapshot.state.domain.room_management
          : {
              ...snapshot.state.domain.room_management,
              settings: {
                ...snapshot.state.domain.room_management.settings,
                members: snapshot.state.domain.room_management.settings.members.map((member) =>
                  member.user_id === userId
                    ? {
                        ...member,
                        display_label: displayLabel,
                        original_display_label: originalDisplayLabel
                      }
                    : member
                )
              }
            }
      },
    },
    sidebar: {
      ...snapshot.sidebar,
      global_dms: snapshot.sidebar.global_dms.map((room) =>
        room.room_id === dmRoom?.room_id ? { ...room, display_name: displayLabel } : room
      ),
      space_rooms: snapshot.sidebar.space_rooms.map((room) =>
        room.room_id === dmRoom?.room_id ? { ...room, display_name: displayLabel } : room
      ),
      sections: {
        favourites: snapshot.sidebar.sections.favourites.map((room) =>
          room.room_id === dmRoom?.room_id ? { ...room, display_name: displayLabel } : room
        ),
        rooms: snapshot.sidebar.sections.rooms.map((room) =>
          room.room_id === dmRoom?.room_id ? { ...room, display_name: displayLabel } : room
        ),
        people: snapshot.sidebar.sections.people.map((room) =>
          room.room_id === dmRoom?.room_id ? { ...room, display_name: displayLabel } : room
        ),
        low_priority: snapshot.sidebar.sections.low_priority.map((room) =>
          room.room_id === dmRoom?.room_id ? { ...room, display_name: displayLabel } : room
        ),
        not_joined: snapshot.sidebar.sections.not_joined.map((room) =>
          room.room_id === dmRoom?.room_id ? { ...room, display_name: displayLabel } : room
        )
      }
    }
  };
}

function uniqueNonBlank(values: Array<string | null | undefined>): string[] {
  const terms: string[] = [];
  for (const value of values) {
    const normalized = value?.trim();
    if (normalized && !terms.includes(normalized)) {
      terms.push(normalized);
    }
  }
  return terms;
}

// Route ALL Tauri IPC through the recording mock. Plugin commands
// (window setTitle/setBadge, notifications, etc.) must NOT throw: they are
// not snapshot commands, so return a harmless value. Event-plugin commands
// (plugin:event|*) are handled internally by mockIPC's shouldMockEvents.
mockIPC(
  (cmd, args) => {
    if (cmd.startsWith("plugin:dialog|") || cmd.startsWith("plugin:opener|")) {
      return mock.invoke(cmd, (args ?? {}) as Record<string, unknown>);
    }
    if (cmd.startsWith("plugin:")) {
      // Window/notification/other plugin calls: return a benign value.
      return null;
    }
    return mock.invoke(cmd, (args ?? {}) as Record<string, unknown>);
  },
  { shouldMockEvents: true }
);

// getCurrentWindow() (used by the title effect) reads __TAURI_INTERNALS__.metadata.
mockWindows("main");

// Set once a spec pushes its own CoreEvent through the harness control. The
// boot seed retry loop keys its exit on the SEED row being visible in the
// DOM, so a spec that replaces the timeline before that loop has finished
// would otherwise be overwritten by a late seed re-emit (flaky "row vanished
// mid-assertion" failures). Checked at the top of each retry iteration —
// same JS task, so check-then-emit cannot interleave with a spec push.
let externalCoreEventPushSeen = false;

let resolveBootSettlement: () => void = () => {};
const bootSettlement = new Promise<void>((resolve) => {
  resolveBootSettlement = resolve;
});

let appRoot: ReturnType<typeof createRoot> | null = null;
let AppComponent: typeof import("../App").App | null = null;

const harnessControl: AppHarnessControl = {
  invocations: () => mock.recordedInvocations(),
  invocationsOf: (command) =>
    mock.invocationsOf(command).map((invocation) => ({
      ...invocation,
      args: Object.fromEntries(
        Object.entries(invocation.args).filter(([key]) => key !== "accountTabId")
      )
    })),
  clearInvocations: () => mock.clearInvocations(),
  displayDemandCounts: () => mock.displayDemand.counts(),
  invoke: async (command, args = {}) => {
    await bootSettlement;
    return mock.invoke(command, args);
  },
  setCommandResponse: (command, response) =>
    mock.setCommandResponse(command, (args: Record<string, any>) => {
      const value = typeof response === "function" ? response(args) : response;
      return normalizeHarnessCommandResponse(value);
    }),
  deferCommand,
  resolveDeferredCommand,
  rejectDeferredCommand,
  setNextTextSendPendingBody: (body) => {
    nextTextSendPendingBody = body;
  },
  setPreparedSendConsumesDraft: (value) => {
    preparedSendConsumesDraftForTesting = value;
  },
  setSnapshot: (snapshot) => {
    setCurrentSnapshot(snapshot);
    mock.setCommandResponse("get_snapshot", () => currentSnapshot);
  },
  mountApp: () => {
    const Component = AppComponent;
    if (!Component || !appRoot) throw new Error("app harness has not booted");
    flushSync(() => appRoot!.render(<Component />));
  },
  unmountApp: () => {
    if (!appRoot) return;
    flushSync(() => appRoot!.render(null));
  },
  pushDesktopMenu: (action) => emit("koushi-desktop://menu", action),
  pushNotificationActivation: (activation) =>
    emit("koushi-desktop://notification-activated", activation),
  pushAccountTabs: (snapshot) => emit("koushi-desktop://account-tabs-update", snapshot),
  pushDesktopUpdate: (state) => emit("koushi-desktop://update", state),
  pushMcpAssistants: (state) => emit("koushi-desktop://mcp", state),
  pushCoreEvent: (event) => {
    // Records that a test now owns the CoreEvent stream so the boot seed
    // loop below stops re-emitting its generation-1 timeline over test data.
    externalCoreEventPushSeen = true;
    return emit(CORE_EVENT_NAME, event);
  },
  pushStateUpdate: (envelope) => {
    let update = envelope;
    if (!update) {
      const generation = Math.max(
        lastStateUpdateGeneration + 1,
        currentSnapshot.state_generation ?? 0
      );
      currentSnapshot = { ...currentSnapshot, state_generation: generation };
      update = {
        protocol_version: 1,
        kind: "snapshot",
        generation,
        snapshot: currentSnapshot,
        reason: "settlement"
      };
    }
    lastStateUpdateGeneration = Math.max(lastStateUpdateGeneration, update.generation);
    if (update.kind === "snapshot") {
      if (canProjectHarnessSnapshot(update.snapshot)) {
        setCurrentSnapshot(update.snapshot);
      }
    } else if (
      update.generation === (currentSnapshot.state_generation ?? 0) + 1
    ) {
      const next = applyDeltaToState(currentSnapshot, {
        generation: update.generation,
        changed: update.changed
      });
      if (next) setCurrentSnapshot(next);
    }
    void emit(STATE_UPDATE_EVENT_NAME, update);
  },
  currentSnapshot: () => currentSnapshot,
  appStoreGeneration: () => useAppStore.getState().stateGeneration,
  e2eeTrustSnapshot,
  replyModeSnapshot
};
(window as unknown as { __harness: AppHarnessControl }).__harness =
  harnessControl;

// ---------------------------------------------------------------------------
// Boot: dynamically import App AFTER the mock is installed, then seed the
// timeline (one real event row so a reply target exists) and render.
// ---------------------------------------------------------------------------

async function boot() {
  try {
    document.body.style.visibility = "hidden";
    void probeAvifDecodeSupport();
    const { App } = await import("../App");

  const root = document.getElementById("root");
  if (!root) {
    throw new Error("appHarness root element missing");
  }
  AppComponent = App;
  appRoot = createRoot(root);
  flushSync(() => appRoot!.render(<App />));

  // After the App mounts and TimelineView subscribes to koushi-desktop://event,
  // push one InitialItems batch carrying a single event-backed row so the
  // "Reply to message" action renders.
  const seedItem: TimelineItem = {
    id: { Event: { event_id: SEED_EVENT_ID } },
    sender: USER_ID,
    body: "Seed message for reply target",
    timestamp_ms: 1_800_000_000_000,
    in_reply_to_event_id: null,
    thread_root: null,
    thread_summary: {
      reply_count: 2,
      latest_event_id: "$thread-panel-reply:example.invalid",
      latest_sender: "@thread-user:example.invalid",
      latest_body_preview: "Thread panel reply from keyed event stream",
      latest_timestamp_ms: 1_800_000_000_200
    },
    can_react: true,
    is_redacted: false,
    is_hidden: false,
    can_redact: true,
    is_edited: false,
    can_edit: true,
    actions: {
      can_copy: true,
      can_forward: true,
      can_reply: true,
      can_permalink: true,
      can_view_source: true,
      can_pin: true,
      permalink: "https://matrix.to/#/!harness-room%3Aexample.invalid/%24seed-event%3Aexample.invalid"
    },
    reactions: [
      {
        key: "👍",
        count: 1,
        reacted_by_me: false,
        my_reaction_event_id: null,
        sender_preview: [
          {
            user_id: "@other-user:example.invalid",
            display_label: "Other User"
          }
        ]
      }
    ]
  };
  const payload: CoreEventPayload = {
    kind: "Timeline",
    event: {
      InitialItems: {
        request_id: null,
        key: roomTimelineKey(USER_ID, ROOM_ID),
        generation: 1,
        items: [seedItem]
      }
    }
  };
  // Retry-emit until the App's listener is registered (listen() is async).
  // Stop as soon as a spec has pushed its own CoreEvent: from that point the
  // spec owns the timeline and a late seed re-emit would overwrite its rows.
  for (let attempt = 0; attempt < 40; attempt += 1) {
    if (externalCoreEventPushSeen) {
      break;
    }
    await emit(CORE_EVENT_NAME, payload);
    await new Promise((resolve) => setTimeout(resolve, 25));
    if (
      externalCoreEventPushSeen ||
      document.querySelector(`[data-event-id="${SEED_EVENT_ID}"]`)
    ) {
      break;
    }
    }
  } finally {
    mock.clearInvocations();
    resolveBootSettlement();
    document.body.style.removeProperty("visibility");
  }
}

void boot();
