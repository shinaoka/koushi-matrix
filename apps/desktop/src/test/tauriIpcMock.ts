/**
 * Mock Tauri IPC transport for headless UI tests.
 *
 * Provides:
 *   - A fake `invoke` that records command invocations and can return
 *     controlled responses.
 *   - Utilities to push fake CoreEvent / AppStateSnapshot payloads to
 *     registered listeners (simulating what the real Tauri backend emits on
 *     `koushi-desktop://event` and `koushi-desktop://state-update`).
 *
 * Used by two test tiers (plan changelog 2026-06-13):
 *   - Vitest node-mode logic tests (timelineStore.test.ts);
 *   - the Playwright headless-Chromium harness (src/test/harnessMain.tsx),
 *     which mounts the real TimelineView against this mock and exercises
 *     real-DOM scroll anchoring.
 */

import type { CoreEventPayload } from "../domain/coreEvents";
import { SNAPSHOT_SCHEMA_VERSION } from "../domain/types";
import type { ViewportSyncReceipt } from "../backend/desktopApi";
import { sidebarSectionBoundsForFake } from "./sidebarSectionBoundsFixture";
import { DISPLAY_DEMAND_COMMANDS, FakeDisplayDemandCore } from "./fakeDisplayDemandCore";

// ---------------------------------------------------------------------------
// Invocation record
// ---------------------------------------------------------------------------

export interface IpcInvocation {
  command: string;
   
  args: Record<string, any>;
}

type CommandResponse =
  | unknown
  | ((args: Record<string, any>) => unknown | Promise<unknown>);

const SNAPSHOT_READ_COMMANDS = new Set([
  "get_snapshot",
  "settlement_snapshot",
  "resync_snapshot"
]);
const RESOURCE_COMMANDS = new Set([
  "set_native_editor_history_availability",
  "current_session_access_token",
  "read_receipt_reader_resource",
  "choose_room_key_export_destination",
  "choose_room_key_import_source",
  "save_diagnostics_report"
]);
const REQUEST_COMMANDS = new Set(["download_avatar_thumbnail"]);
const VOID_COMMANDS = new Set([
  "clear_native_attention_notifications",
  "download_avatar_thumbnail",
  "cancel_avatar_thumbnail",
  "download_media",
  "request_reply_quote_thumbnail",
  "paginate_media_gallery",
  "query_mention_candidates",
  "release_composer_draft_lease",
  "send_read_receipt",
  "set_fully_read",
  "set_typing",
  "update_receipt_reader_window",
  "observe_receipt_reader_avatars",
  "ack_receipt_reader",
  "close_receipt_reader"
]);
const ADMISSION_COMMANDS = new Set(
  `retry_sliding_sync_capability change_homeserver cancel_oidc_login submit_recovery start_device_cleanup submit_device_cleanup_uia erase_local_data_anyway restart_sync update_settings import_legacy_settings update_navigation_preference rebuild_search_index set_room_url_preview_override dismiss_directory_preview select_room_list_filter mark_room_as_read mark_room_and_threads_as_read mark_room_as_unread set_room_notification_mode refresh_current_session_status submit_account_management_uia load_account_notifications list_saved_messages save_message unsave_message list_image_packs load_room_image_packs create_image_pack delete_image_pack add_image_pack_image remove_image_pack_image set_image_pack_shortcode import_image_pack export_image_pack download_image_pack_thumbnail load_contact_security close_contact_security request_contact_verification set_notification_category set_account_push_enabled request_notification_email_token resend_notification_email_token confirm_notification_email submit_notification_email_uia cancel_notification_email enable_email_notifications disable_email_notifications set_notification_delivery_secret save_notification_sink clear_notification_delivery_secret test_notification_delivery set_gif_provider_api_key clear_gif_provider_api_key query_gif_picker fetch_remote_gif_media reset_gif_picker_search add_notification_keyword remove_notification_keyword load_account_management_capabilities change_password deactivate_account sign_out_other_sessions probe_local_encryption_health reset_local_data bootstrap_cross_signing enable_key_backup export_room_keys import_room_keys stop_history_export bootstrap_secure_backup recover_secure_backup retry_secure_backup_inspection change_secure_backup_passphrase save_secure_backup_recovery_key confirm_secure_backup_recovery_key_saved accept_verification start_own_user_sas retry_current_device_trust_discovery mismatch_sas_verification start_session_bootstrap confirm_session_bootstrap_saved confirm_sas_verification cancel_verification reset_identity cancel_identity_reset submit_identity_reset_password submit_identity_reset_oauth select_space reorder_spaces cancel_scheduled_send reschedule_scheduled_send retry_send cancel_send send_reaction redact_reaction send_sticker start_poll cast_poll_vote end_poll set_presence set_display_name set_local_user_alias ignore_user unignore_user report_user report_content report_room set_avatar edit_message redact_message load_message_source request_room_key request_history_keys request_late_decryption forward_message load_link_previews hide_link_preview leave_room forget_room open_activity close_activity set_activity_tab paginate_activity retry_activity_resolution mark_activity_read set_composer_draft open_thread close_thread open_threads_list close_threads_list open_scheduled_sends_list close_scheduled_sends_list paginate_threads_list open_files_view close_files_view set_thread_composer_draft start_room_crawl stop_room_crawl repair_room_timeline set_space_child set_space_child_suggested join_suggested_space_rooms dismiss_suggested_space_rooms check_room_address_availability clear_room_address_availability set_composer_reply_target cancel_composer_reply set_thread_composer_reply_target cancel_thread_composer_reply dismiss_assistant_draft_marker`
    .split(" ")
);

function isSnapshot(value: unknown): value is { state_generation?: number } {
  return Boolean(value && typeof value === "object" && "state" in value && "sidebar" in value);
}

function normalizeCommandResponse(command: string, value: unknown, generation = 0): unknown {
  if (REQUEST_COMMANDS.has(command)) return typeof value === "string" ? value : "1";
  if (command === "resolve_composer_shortcodes") {
    return Array.isArray(value) ? value : [];
  }
  // #1871: detection always answers with the full DTO; a spec that cares sets
  // its own through `setCommandResponse`.
  if (command === "migration_detect_sources") {
    // A spec's own response wins; anything else gets the full DTO shape, so an
    // unstubbed renderer never sees a source it cannot read.
    if (value && typeof value === "object" && "element_desktop" in value) {
      return value;
    }
    return {
      element_x: { sessions: 0 },
      element_desktop: {
        installed: false,
        running: false,
        import_supported: false,
        import_enabled: false,
        unavailable_reason: "migration_element_desktop_platform_unsupported"
      },
      unsupported_reason: null
    };
  }
  if (SNAPSHOT_READ_COMMANDS.has(command) || RESOURCE_COMMANDS.has(command)) return value;
  if (VOID_COMMANDS.has(command)) return undefined;
  if (command === "start_oidc_login" && value && typeof value === "object") {
    return {
      ...value,
      settlement: { protocolVersion: 1, publishedGeneration: generation }
    };
  }

  if (
    (command === "export_history" || command === "retry_history_export") &&
    value &&
    typeof value === "object" &&
    "requestId" in value
  ) {
    // The Tauri command answers with the request it submitted and its admission.
    return {
      kind: "submitted",
      requestId: (value as { requestId: number }).requestId,
      admission: { protocolVersion: 1, admittedGeneration: generation }
    };
  }
  if (value && typeof value === "object" && "snapshot" in value) {
    const { snapshot, ...result } = value as Record<string, unknown> & {
      snapshot: { state_generation?: number };
    };
    return {
      ...result,
      settlement: {
        protocolVersion: 1,
        publishedGeneration: snapshot.state_generation ?? 0
      }
    };
  }
  if (!isSnapshot(value)) return value;
  const snapshotGeneration = value.state_generation ?? 0;
  // Mirrors `FrontendCreateRoomSettlement`: creation settles with its
  // parent-Space link result (#1007).
  if (command === "create_room") {
    return { protocolVersion: 1, publishedGeneration: snapshotGeneration, spaceLinkFailure: null };
  }
  // Mirrors `FrontendDirectMessageSettlement` (#1702) and
  // `FrontendAdvisoryDirectMessageSettlement` (#1494): a start reports whether
  // it opened a direct chat or found none.
  if (command === "start_direct_message" || command === "start_advisory_direct_message") {
    const reported = value as { status?: unknown; draft?: unknown };
    const status = reported.status === "missing" ? "missing" : "opened";
    return {
      protocolVersion: 1,
      publishedGeneration: snapshotGeneration,
      status,
      ...(command === "start_advisory_direct_message"
        ? { draft: status === "opened" ? (reported.draft ?? "seeded") : null }
        : {})
    };
  }
  // The Element Desktop import answers with its staged counts, not a bare
  // admission; a test that drives it must not read `undefined` (#1871).
  if (command === "migration_import_element_desktop") {
    return {
      protocolVersion: 1,
      admittedGeneration: snapshotGeneration,
      staged_keys: 0,
      staged_rooms: 0
    };
  }
  return ADMISSION_COMMANDS.has(command)
    ? { protocolVersion: 1, admittedGeneration: snapshotGeneration }
    : { protocolVersion: 1, publishedGeneration: snapshotGeneration };
}

// ---------------------------------------------------------------------------
// Mock IPC state
// ---------------------------------------------------------------------------

type EventListener = (payload: unknown) => void;

export class TauriIpcMock {
  private invocations: IpcInvocation[] = [];
  private listeners: Map<string, EventListener[]> = new Map();
  private commandResponses: Map<string, CommandResponse> = new Map();
  private responseGeneration = 0;
  /** Hook for a released quote source (the harness drops its thumbnail state). */
  onQuoteReleased: (quotedEventId: string) => void = () => undefined;
  /** Hook for a quote source's first grant, before its thumbnail work starts. */
  onQuoteDemanded: (quotedEventId: string) => void = () => undefined;
  /**
   * Core's display demand service (#2545): a quote's first grant runs the same
   * `request_reply_quote_thumbnail` command the Core executor starts, recorded
   * like any other invocation.
   */
  readonly displayDemand = new FakeDisplayDemandCore({
    quoteDemanded: (roomId, quotedEventId, timelineKey) => {
      this.onQuoteDemanded(quotedEventId);
      void this.invoke("request_reply_quote_thumbnail", { roomId, quotedEventId, timelineKey });
    },
    quoteReleased: (quotedEventId) => this.onQuoteReleased(quotedEventId)
  });

  // ---- Recording ----

  recordedInvocations(): readonly IpcInvocation[] {
    return this.invocations;
  }

  invocationsOf(command: string): IpcInvocation[] {
    return this.invocations.filter((inv) => inv.command === command);
  }

  clearInvocations(): void {
    this.invocations = [];
  }

  // ---- Controlled responses ----

  setCommandResponse(command: string, response: CommandResponse): void {
    this.commandResponses.set(command, response);
  }

  private normalizeResponse(command: string, value: unknown): unknown {
    const snapshot = isSnapshot(value)
      ? value
      : value && typeof value === "object" && "snapshot" in value
        ? (value as { snapshot: { state_generation?: number } }).snapshot
        : null;
    if (snapshot) {
      this.responseGeneration = Math.max(
        this.responseGeneration,
        snapshot.state_generation ?? 0
      );
      if (!SNAPSHOT_READ_COMMANDS.has(command) && !VOID_COMMANDS.has(command) && !RESOURCE_COMMANDS.has(command)) {
        this.responseGeneration += 1;
        snapshot.state_generation = this.responseGeneration;
      }
    }
    return normalizeCommandResponse(command, value, this.responseGeneration);
  }

  // ---- The fake invoke function ----

   
  invoke<T>(command: string, args: Record<string, any> = {}): Promise<T> {
    // Strip password/secret fields from log (security: do not trace secrets).
    const safeArgs = sanitiseArgs(args);
    this.invocations.push({ command, args: safeArgs });

    if (this.commandResponses.has(command)) {
      const response = this.commandResponses.get(command);
      const resolved =
        typeof response === "function" ? response(args) : response;
      return Promise.resolve(resolved).then((value) =>
        this.normalizeResponse(command, value) as T
      );
    }

    if (DISPLAY_DEMAND_COMMANDS.has(command)) {
      try {
        return Promise.resolve(this.displayDemand.handle(command, args) as T);
      } catch (error) {
        return Promise.reject(error);
      }
    }

    if (command === "read_receipt_reader_resource" || command === "receive_receipt_reader") {
      return Promise.resolve(null as T);
    }

    if (command === "observe_viewport_sync") {
      const observation = args.observation as {
        trigger?: ViewportSyncReceipt["trigger"];
        density?: NonNullable<ViewportSyncReceipt["density"]>;
      } | undefined;
      return Promise.resolve({
        generation: 1,
        trigger: observation?.trigger ?? "browser_resize",
        density: observation?.density ?? "default",
        nativeSupport: "unsupported",
        decision: "unsupported",
        nativeAligned: false,
        nativeOriginAligned: false,
        nativeSizeAligned: false,
        domAligned: true,
        domJsAligned: true,
        domRootAligned: true,
        parent: null,
        webview: null
      } satisfies ViewportSyncReceipt as T);
    }

    // Default: return a minimal empty snapshot.
    return Promise.resolve(
      this.normalizeResponse(command, defaultSnapshotResponse()) as T
    );
  }

  // ---- Event emission (simulates core backend) ----

  /** Push a CoreEvent as if the Tauri backend emitted koushi-desktop://event */
  emitCoreEvent(event: CoreEventPayload): void {
    const listeners = this.listeners.get("koushi-desktop://event") ?? [];
    for (const listener of listeners) {
      listener({ payload: event });
    }
  }

  /** Push a v1 state snapshot as if the backend emitted koushi-desktop://state-update. */
  emitStateUpdate(snapshot = defaultSnapshotResponse()): void {
    const listeners = this.listeners.get("koushi-desktop://state-update") ?? [];
    const generation = (snapshot as { state_generation?: number }).state_generation ?? 0;
    for (const listener of listeners) {
      listener({
        payload: {
          protocol_version: 1,
          kind: "snapshot",
          generation,
          snapshot,
          reason: "settlement"
        }
      });
    }
  }

  // ---- Listener registration (mirrors @tauri-apps/api/event listen) ----

  listen(eventName: string, listener: EventListener): () => void {
    const existing = this.listeners.get(eventName) ?? [];
    this.listeners.set(eventName, [...existing, listener]);
    return () => {
      const current = this.listeners.get(eventName) ?? [];
      this.listeners.set(
        eventName,
        current.filter((l) => l !== listener)
      );
    };
  }
}

// ---------------------------------------------------------------------------
// Security: strip secret-bearing fields from recorded args
// ---------------------------------------------------------------------------

 
function sanitiseArgs(args: Record<string, any>): Record<string, any> {
  const REDACTED = "[REDACTED]";
  const SECRET_KEYS = new Set([
    "password",
    "passphrase",
    "oldSecret",
    "newPassphrase",
    "secret",
    "apiKey",
    "api_key",
    "recovery_secret",
    "destinationPath",
    "sourcePath",
    "recoveryKeyDestinationPath",
    "access_token",
    "store_key",
    "search_index_key"
  ]);
   
  const result: Record<string, any> = {};
  for (const [key, value] of Object.entries(args)) {
    result[key] = SECRET_KEYS.has(key) ? REDACTED : value;
  }
  return result;
}

// ---------------------------------------------------------------------------
// Minimal default snapshot (matches FrontendDesktopSnapshot serialisation)
// ---------------------------------------------------------------------------

export function defaultSnapshotResponse() {
  // #87 Phase 4: this fixture is returned via an `as unknown as T` cast (so typecheck
  // cannot see its shape). Keep the field values flat here, then partition into the
  // domain/ui sections at runtime so the mock matches the nested IPC contract.
  const flatState: Record<string, unknown> = {
      session: { kind: "signedOut" },
      session_lock_reason: null,
      secure_backup_gate: { kind: "inactive" },
      // #1748: a signed-out default state is never readable.
      conversation_access: { readable: false, listAuthoritative: false, sendAdmitted: false },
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
            message_previews: false,
            send_read_receipts: true,
            send_typing_notifications: true
          },
          // #1460: the device-local delivery settings, with no destination configured.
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
          room_list_sort: { kind: "recentFirst" },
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
      space_children: {
        selected_space_id: null,
        generation: 0,
        children: [],
        load: { kind: "idle" },
        can_edit_suggested: false,
        suggested_edit: { kind: "idle" },
        suggested_offer: { kind: "none" }
      },
      space_members: {
        selected_space_id: null,
        generation: 0,
        power_levels_revision: null,
        can_edit_roles: false,
        space_joined: [],
        space_invited: [],
        child_room_only: [],
        child_room_count: 0,
        complete_child_room_count: 0,
        incomplete_child_room_count: 0,
        operation: { kind: "idle" }
      },
      sync: "stopped",
      navigation: {
        active_space_id: null,
        active_room_id: null,
        home_selection: { kind: "activity" },
        space_local_presentations: {},
        legacy_frontend_preferences_imported: false,
        event_navigation: { kind: "idle" }
      },
      spaces: [],
      rooms: [],
      invites: [],
      invite_workflow: {
        query: { room_id: null, query: "", candidates: [], explicit_user_id: null },
        selected_targets: [],
        scope_plan: null,
        selected_scope: null,
        history_policy: null,
        operation: { kind: "idle" }
      },
      room_list: {
        readiness: { kind: "ready", source: "cache", generation: 0 },
        active_filter: { kind: "rooms" },
        sort: { kind: "recentFirst" },
        items: [
          { room_id: "!room-alpha:example.invalid", kind: "room" },
          { room_id: "!room-beta:example.invalid", kind: "room" },
          { room_id: "!dm-alpha:example.invalid", kind: "room" }
        ]
      },
      room_notification_settings: {},
      room_interactions: {},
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
      contact_security: { user_id: null, load: { kind: "idle" }, summary: null, verification_busy: false },
      sender_device_advisories: { rooms: {} },
      notification_delivery: { sinks: [], presets: [] },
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
      search_crawler: { rooms: {}, last_active: null },
      timeline: {
        room_id: null,
        is_subscribed: false,
        is_paginating_backwards: false,
        composer: {
          accepted_submission_ids: [],
          pending_submission_id: null,
          pending_transaction_id: null,
          draft_revision: "0",
          last_accepted_clear_revision: "0",
          draft: "",
          document: { version: 2, inlines: [] },
          mode: "Plain"
        },
        submission_registry: { accepted_submission_ids: [], settled_submission_ids: [] },
        scheduled_send_capability: "unknown",
        scheduled_sends: [],
        staged_uploads: [],
        media_gallery: []
      },
      thread: { kind: "closed" },
      thread_attention: { kind: "closed" },
      threads_list: { kind: "closed" },
      scheduled_sends_list: { kind: "closed" },
      focused_context: { kind: "closed" },
      search: { kind: "closed" },
      files_view: { kind: "closed" }, history_export: { kind: "idle" },
      errors: [],
      basic_operation: { kind: "idle" },
      room_address_availability: { kind: "idle" },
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
  };
  const DOMAIN_KEYS = new Set([
    "session", "session_lock_reason", "secure_backup_gate", "conversation_access", "current_session_status", "device_cleanup",
    "auth", "account_management_url", "account_management", "account_management_capabilities",
    "account_notifications", "saved_messages", "image_packs", "gif_picker", "contact_security", "sender_device_advisories",
    "soft_logout_reauth", "qr_login", "settings", "link_preview_settings", "room_preferences",
    "locale_profile", "typography_profile", "quick_reactions_profile", "profile", "space_members", "sync", "spaces", "rooms",
    "invites", "invite_workflow", "room_notification_settings", "room_interactions", "directory",
    "room_management", "mention_candidates", "activity", "thread_attention", "search", "search_crawler",
    "live_signals", "e2ee_trust", "local_encryption", "native_attention", "cjk_text_policy"
  ]);
  const domain: Record<string, unknown> = {};
  const ui: Record<string, unknown> = {};
  for (const [key, value] of Object.entries(flatState)) {
    if (DOMAIN_KEYS.has(key)) domain[key] = value;
    else ui[key] = value;
  }
  return {
    state: { schema_version: SNAPSHOT_SCHEMA_VERSION, domain, ui },
    sidebar: {
      active_space_id: null,
      account_home: {
        display_name: "Home",
        unread_count: 0,
        highlight_count: 0,
        invite_count: 0,
        attention_count: 0,
        is_active: true
      },
      space_rail: [],
      space_rooms: [],
      not_joined_space_rooms: [],
      global_dms: [],
      space_unread_count: 0,
      dm_unread_count: 0,
      space_highlight_count: 0,
      dm_highlight_count: 0,
      sections: { favourites: [], rooms: [], people: [], low_priority: [], not_joined: [] },
      // #1363/#1366: the packaged DTO always projects the bound for every
      // visible section, so the default mock snapshot mirrors that shape with
      // the Rust-authored empty-section projection.
      section_bounds: sidebarSectionBoundsForFake({
        sections: { rooms: [], people: [], low_priority: [] },
        expanded: { rooms: false, dms: false, lowPriority: false },
        activeRoomId: null
      })
    },
    timeline: [],
    thread: null
  };
}
