use serde_json::json;

use super::{
    FrontendCommandAdmission, FrontendCommandSettlement, FrontendCreateRoomSettlement,
    FrontendDesktopSnapshot, FrontendDesktopSnapshotDelta, FrontendImagePacksState,
    FrontendSyncState, frontend_display_platform,
};
use koushi_state::{
    AppState, AvatarImage, AvatarThumbnailState, EmojiPreference, FontPreference, InvitePreview,
    LocaleSettings, OwnProfile, RoomSummary, RoomTags, SessionInfo, SessionLockReason,
    SessionState, SpaceSummary, SyncState, TextDirectionPreference, TypographySettings,
    UserProfile, native_attention_capabilities_for_platform,
};

fn booted_app_state() -> AppState {
    AppState {
        session: SessionState::Ready(SessionInfo {
            homeserver: "https://matrix.org".to_owned(),
            user_id: "@user:matrix.org".to_owned(),
            device_id: "DEVICE".to_owned(),
            authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
        }),
        sync: SyncState::Running,
        account_management_url: Some(koushi_state::AccountManagementUrl::from_validated(
            "https://account.example.test/devices".to_owned(),
        )),
        ..AppState::default()
    }
}

#[test]
fn frontend_snapshot_serializes_to_the_typescript_contract() {
    let state = booted_app_state();
    let value = serde_json::to_value(FrontendDesktopSnapshot::from(state))
        .expect("snapshot should serialize");

    assert_eq!(value["state"]["domain"]["session"]["kind"], json!("ready"));
    assert_eq!(
        value["state"]["domain"]["session"]["homeserver"],
        json!("https://matrix.org")
    );
    assert_eq!(value["state"]["domain"]["sync"], json!("running"));
    assert_eq!(
        value["state"]["domain"]["space_members"]["generation"],
        json!(0)
    );
    // invites must be present even when empty; React must not synthesize
    // invite state outside the Rust-owned state machine.
    assert_eq!(value["state"]["domain"]["invites"], json!([]));
    // Core Batch A skeletons must be present in the real Tauri DTO, not
    // only in browser fakes.
    assert_eq!(value["state"]["domain"]["room_interactions"], json!({}));
    assert_eq!(
        value["state"]["domain"]["account_management_url"],
        json!("https://account.example.test/devices")
    );
    assert_eq!(
        value["state"]["domain"]["device_cleanup"]["kind"],
        json!("idle")
    );
    assert_eq!(
        value["state"]["domain"]["account_management"]["kind"],
        json!("idle")
    );
    assert_eq!(
        value["state"]["domain"]["account_management_capabilities"]["change_password"]["kind"],
        json!("unknown")
    );
    assert_eq!(
        value["state"]["domain"]["soft_logout_reauth"]["kind"],
        json!("idle")
    );
    assert_eq!(value["state"]["domain"]["qr_login"]["kind"], json!("idle"));
    assert_eq!(
        value["state"]["domain"]["directory"]["query"]["kind"],
        json!("closed")
    );
    assert_eq!(
        value["state"]["domain"]["directory"]["join"]["kind"],
        json!("idle")
    );
    assert_eq!(
        value["state"]["domain"]["room_management"]["selected_room_id"],
        json!(null)
    );
    assert_eq!(
        value["state"]["domain"]["room_management"]["operation"]["kind"],
        json!("idle")
    );
    assert_eq!(
        value["state"]["domain"]["activity"]["kind"],
        json!("closed")
    );
    assert_eq!(
        value["state"]["domain"]["saved_messages"],
        json!({
            "load": { "kind": "idle" },
            "items": [],
            "operation": { "kind": "idle" },
            "pending_mutations": []
        })
    );
    assert_eq!(
        value["state"]["domain"]["image_packs"],
        json!({
            "load": { "kind": "idle" },
            "room_packs": {},
            "thumbnails": {},
            "operation": { "kind": "idle" },
            "pending_mutations": [],
            "resolved": {
                "default": {
                    "emoticon_sections": [],
                    "sticker_sections": [],
                    "mxc_lookup": {}
                },
                "by_room": {}
            }
        })
    );
    // Phase 7: timeline is always [] (items flow as diffs)
    assert_eq!(value["timeline"], json!([]));
    // Phase 7: the legacy top-level thread is always null...
    assert_eq!(value["thread"], json!(null));
    // ...product thread state lives in state.thread (default Closed). The UI
    // reads the open/closed decision from here, not the legacy placeholder.
    assert_eq!(value["state"]["ui"]["thread"]["kind"], json!("closed"));
    assert_eq!(
        value["state"]["domain"]["thread_attention"]["kind"],
        json!("closed")
    );
    // focused_context must be present (default Closed) so the UI can drive
    // the focused search context view from the Rust-owned state machine.
    assert_eq!(
        value["state"]["ui"]["focused_context"]["kind"],
        json!("closed")
    );
    // basic_operation must be present (default Idle) so the UI can read
    // snapshot.state.basic_operation.kind without crashing.
    assert_eq!(
        value["state"]["ui"]["basic_operation"]["kind"],
        json!("idle")
    );
    // room_list must be present so the UI renders the Rust-owned filtered
    // room-list projection instead of computing filters locally.
    assert_eq!(
        value["state"]["ui"]["room_list"]["active_filter"]["kind"],
        json!("rooms")
    );
    assert_eq!(value["state"]["ui"]["room_list"]["items"], json!([]));
    // live_signals must be present so Phase B GUI renders Rust-owned live
    // signal state without inventing receipts, typing, or presence locally.
    assert_eq!(value["state"]["domain"]["live_signals"]["rooms"], json!({}));
    assert_eq!(
        value["state"]["domain"]["live_signals"]["presence"],
        json!({})
    );
    // e2ee_trust must be present (default private-data-free unknowns) so
    // later GUI work consumes the Rust-owned trust state machine.
    assert_eq!(
        value["state"]["domain"]["e2ee_trust"]["verification"]["kind"],
        json!("idle")
    );
    assert_eq!(
        value["state"]["domain"]["e2ee_trust"]["cross_signing"]["kind"],
        json!("unknown")
    );
    assert_eq!(
        value["state"]["domain"]["e2ee_trust"]["key_backup"]["kind"],
        json!("unknown")
    );
    assert_eq!(
        value["state"]["domain"]["e2ee_trust"]["identity_reset"]["kind"],
        json!("idle")
    );
    assert_eq!(
        value["state"]["domain"]["e2ee_trust"]["key_management"]["room_key_export"]["kind"],
        json!("idle")
    );
    assert_eq!(
        value["state"]["domain"]["e2ee_trust"]["key_management"]["room_key_import"]["kind"],
        json!("idle")
    );
    assert_eq!(
        value["state"]["domain"]["e2ee_trust"]["key_management"]["secure_backup_setup"]["kind"],
        json!("idle")
    );
    assert_eq!(
        value["state"]["domain"]["e2ee_trust"]["key_management"]["passphrase_change"]["kind"],
        json!("idle")
    );
    assert_eq!(
        value["state"]["domain"]["local_encryption"]["kind"],
        json!("unknown")
    );
    assert_eq!(
        value["state"]["domain"]["native_attention"]["dispatch"]["kind"],
        json!("idle")
    );
    assert_eq!(
        value["state"]["domain"]["native_attention"]["summary"]["capabilities"],
        serde_json::to_value(native_attention_capabilities_for_platform(
            frontend_display_platform()
        ))
        .expect("capability profile serializes")
    );
    assert_eq!(
        value["state"]["domain"]["cjk_text_policy"]["japanese_catalog"]["catalog_locale"],
        json!("en")
    );
    assert_eq!(
        value["state"]["domain"]["cjk_text_policy"]["normalization"]["form"],
        json!("nfkc")
    );
    assert_eq!(
        value["state"]["domain"]["cjk_text_policy"]["collation"]["locale"],
        json!("ja")
    );
    // settings must be present so React can consume Rust-owned product
    // preferences instead of owning theme/locale/shortcut state.
    assert_eq!(
        value["state"]["domain"]["settings"]["values"]["appearance"]["theme"],
        json!("system")
    );
    assert_eq!(
        value["state"]["domain"]["settings"]["values"]["keyboard"]["composer_send_shortcut"],
        json!("enter")
    );
    assert_eq!(
        value["state"]["domain"]["settings"]["values"]["composer"],
        json!({ "math_mode": true, "recent_emojis": [] })
    );
    assert_eq!(
        value["state"]["domain"]["settings"]["values"]["appearance"]["density"],
        json!("comfortable")
    );
    assert_eq!(
        value["state"]["domain"]["settings"]["values"]["sidebar"]["category"],
        json!("rooms")
    );
    assert_eq!(
        value["state"]["domain"]["settings"]["values"]["notifications"],
        json!({
                "desktop_notifications": true,
                "sound": true,
                "badges": true,
                "message_previews": false,
                "send_read_receipts": true,
                "send_typing_notifications": true
        })
    );
    // room_notification_settings must be present (default empty) so the UI
    // renders per-room notification modes from Rust-owned state.
    assert_eq!(
        value["state"]["domain"]["room_notification_settings"],
        json!({})
    );
    // #305 retired the stored compression mode; only the encoder policy
    // crosses the boundary now.
    assert!(
        value["state"]["domain"]["settings"]["values"]["media"]["image_upload_compression"]
            .is_null(),
        "the retired compression mode must not reappear in the snapshot"
    );
    assert_eq!(
        value["state"]["domain"]["settings"]["values"]["media"]["image_upload_compression_policy"],
        json!({
                "threshold_bytes": 1048576,
                "threshold_long_edge": 2560,
                "target_long_edge": 2048,
                "quality_percent": 82
        })
    );
    assert_eq!(
        value["state"]["domain"]["settings"]["persistence"]["kind"],
        json!("idle")
    );
    // locale_profile must be present so React applies root lang/dir and
    // catalog selection from Rust-owned settings/profile resolution.
    assert_eq!(
        value["state"]["domain"]["locale_profile"]["lang"],
        json!("en")
    );
    assert_eq!(
        value["state"]["domain"]["locale_profile"]["dir"],
        json!("ltr")
    );
    assert_eq!(
        value["state"]["domain"]["locale_profile"]["catalog_locale"],
        json!("en")
    );
    assert_eq!(
        value["state"]["domain"]["locale_profile"]["pseudo_locale"],
        json!("none")
    );
    // typography_profile must be present so React applies font and emoji
    // behavior from Rust-owned settings/profile resolution.
    assert_eq!(
        value["state"]["domain"]["typography_profile"]["font"],
        json!("inter")
    );
    assert_eq!(
        value["state"]["domain"]["typography_profile"]["emoji"],
        json!("system")
    );
    assert_eq!(
        value["state"]["domain"]["typography_profile"]["font_asset"],
        json!("bundledPreferred")
    );
    assert_eq!(
        value["state"]["domain"]["typography_profile"]["emoji_asset"],
        json!("systemFallback")
    );
    // profile must be present so React displays and submits profile updates
    // from the Rust-owned profile state machine, never local component state.
    assert_eq!(
        value["state"]["domain"]["profile"]["own"]["display_name"],
        json!(null)
    );
    assert_eq!(
        value["state"]["domain"]["profile"]["own"]["avatar"],
        json!(null)
    );
    assert_eq!(value["state"]["domain"]["profile"]["users"], json!({}));
    assert_eq!(
        value["state"]["domain"]["profile"]["update"]["kind"],
        json!("idle")
    );
    // composer.mode must be present (default Plain) for the same reason.
    assert_eq!(
        value["state"]["ui"]["timeline"]["composer"]["mode"],
        json!("Plain")
    );
    // The keyed draft backing store can contain non-visible unsent message
    // bodies. It stays Rust/core-internal; the webview receives only the
    // selected room/thread active composer.
    assert_eq!(value["state"]["domain"]["composer_drafts"], json!(null));
    // Scheduled-send backing state follows the same privacy boundary:
    // the full queue can contain future message bodies for non-visible
    // rooms, so only the selected timeline projection is serialized.
    assert_eq!(value["state"]["domain"]["scheduled_sends"], json!(null));
    // Upload staging and media-gallery backing stores follow the same
    // selected-room projection boundary. Hidden room filenames, captions,
    // and MXC URIs must not leak through the root AppState DTO.
    assert_eq!(value["state"]["domain"]["upload_staging"], json!(null));
    assert_eq!(value["state"]["domain"]["media_gallery"], json!(null));
    assert_eq!(
        value["state"]["ui"]["timeline"]["scheduled_send_capability"],
        json!("unknown")
    );
    assert_eq!(
        value["state"]["ui"]["timeline"]["scheduled_sends"],
        json!([])
    );
    assert_eq!(
        value["state"]["ui"]["timeline"]["staged_uploads"],
        json!([])
    );
    assert_eq!(value["state"]["ui"]["timeline"]["media_gallery"], json!([]));
}

#[test]
fn session_lock_reason_state_delta_crosses_the_frontend_boundary_and_clears_explicitly() {
    let previous = booted_app_state();
    let mut locked = previous.clone();
    locked.session_lock_reason = Some(SessionLockReason::UnknownToken { soft_logout: false });
    let delta = koushi_core::build_state_delta(9, &previous, &locked)
        .expect("session lock reason changes should produce a state delta");
    let value = serde_json::to_value(FrontendDesktopSnapshotDelta::from(delta))
        .expect("session lock reason delta should serialize");
    assert_eq!(
        value["changed"]["state"]["domain"]["session_lock_reason"],
        json!({"kind": "unknownToken", "soft_logout": false})
    );

    let clear = koushi_core::build_state_delta(10, &locked, &previous)
        .expect("clearing the lock reason should produce a state delta");
    let clear_value = serde_json::to_value(FrontendDesktopSnapshotDelta::from(clear))
        .expect("lock reason clear should serialize");
    assert_eq!(
        clear_value["changed"]["state"]["domain"]["session_lock_reason"],
        json!(null)
    );
}

#[test]
fn unrelated_delta_omits_the_open_contact_security_slice() {
    // #1024: a `null` slice overwrites the frontend's copy on merge, which
    // closed the open User info security details on any unrelated delta.
    let mut previous = booted_app_state();
    previous.contact_security.user_id = Some("@contact:example.invalid".to_owned());
    previous.contact_security.load =
        koushi_state::ContactSecurityLoadState::Loaded { request_id: 3 };
    let mut next = previous.clone();
    next.live_signals.rooms.insert(
        "!room:example.invalid".to_owned(),
        koushi_state::RoomLiveSignals::default(),
    );
    let delta = koushi_core::build_state_delta(11, &previous, &next)
        .expect("room live-signal changes should produce a state delta");
    let value = serde_json::to_value(FrontendDesktopSnapshotDelta::from(delta))
        .expect("delta should serialize");
    let domain = value["changed"]["state"]["domain"]
        .as_object()
        .expect("domain slices");
    assert!(domain.contains_key("live_signals_rooms"));
    assert!(!domain.contains_key("contact_security"), "{domain:?}");

    let mut closed = previous.clone();
    closed.contact_security = koushi_state::ContactSecurityState::default();
    let delta = koushi_core::build_state_delta(12, &previous, &closed)
        .expect("contact security changes should produce a state delta");
    let value = serde_json::to_value(FrontendDesktopSnapshotDelta::from(delta))
        .expect("delta should serialize");
    assert_eq!(
        value["changed"]["state"]["domain"]["contact_security"]["user_id"],
        json!(null)
    );
}

#[test]
fn unrelated_delta_omits_saved_messages_slice_and_changed_delta_includes_it() {
    let mut previous = booted_app_state();
    previous.saved_messages = koushi_state::SavedMessagesState {
        load: koushi_state::SavedMessagesLoadState::Loaded,
        items: vec![koushi_state::SavedMessageItem {
            room_id: "!room:example.invalid".to_owned(),
            event_id: "$saved-1:example.invalid".to_owned(),
            ts: 1_760_000_000_000,
        }],
        operation: koushi_state::SavedMessagesOperationState::Idle,
        pending_mutations: Vec::new(),
    };
    let mut unrelated = previous.clone();
    unrelated.live_signals.rooms.insert(
        "!room:example.invalid".to_owned(),
        koushi_state::RoomLiveSignals::default(),
    );
    let delta = koushi_core::build_state_delta(21, &previous, &unrelated)
        .expect("room live-signal changes should produce a state delta");
    let value = serde_json::to_value(FrontendDesktopSnapshotDelta::from(delta))
        .expect("delta should serialize");
    let domain = value["changed"]["state"]["domain"]
        .as_object()
        .expect("domain slices");
    assert!(domain.contains_key("live_signals_rooms"));
    assert!(!domain.contains_key("saved_messages"), "{domain:?}");

    let mut updated = previous.clone();
    updated.saved_messages.items.insert(
        0,
        koushi_state::SavedMessageItem {
            room_id: "!room:example.invalid".to_owned(),
            event_id: "$saved-2:example.invalid".to_owned(),
            ts: 1_760_000_120_000,
        },
    );
    updated.saved_messages.operation = koushi_state::SavedMessagesOperationState::Succeeded {
        request_id: 9,
        operation: koushi_state::SavedMessagesOperation::Save,
    };
    let delta = koushi_core::build_state_delta(22, &previous, &updated)
        .expect("saved_messages changes should produce a state delta");
    let value = serde_json::to_value(FrontendDesktopSnapshotDelta::from(delta))
        .expect("delta should serialize");
    assert_eq!(
        value["changed"]["state"]["domain"]["saved_messages"]["items"][0]["event_id"],
        json!("$saved-2:example.invalid")
    );
    assert_eq!(
        value["changed"]["state"]["domain"]["saved_messages"]["operation"],
        json!({ "kind": "succeeded", "request_id": 9, "operation": "save" })
    );
}

/// Structural guard for every delta slice: an unchanged (`None`) slice is
/// omitted from the wire. The frontend merges slices with object spread, so a
/// serialized `null` would replace its copy. `Option<Option<_>>` slices still
/// serialize `Some(None)` as an explicit `null` clear.
#[test]
fn every_unchanged_delta_slice_is_omitted_from_the_wire() {
    use super::{
        FrontendAppStateChangedSlices, FrontendDesktopSnapshotChangedSlices,
        FrontendDomainStateChangedSlices, FrontendUiStateChangedSlices,
    };
    assert_eq!(
        serde_json::to_value(FrontendDomainStateChangedSlices::default()).unwrap(),
        json!({})
    );
    assert_eq!(
        serde_json::to_value(FrontendUiStateChangedSlices::default()).unwrap(),
        json!({})
    );
    assert_eq!(
        serde_json::to_value(FrontendDesktopSnapshotChangedSlices::default()).unwrap(),
        json!({})
    );
    assert_eq!(
        serde_json::to_value(FrontendAppStateChangedSlices {
            schema_version: None,
            domain: None,
            ui: None,
        })
        .unwrap(),
        json!({})
    );
}

#[test]
fn room_live_signal_delta_crosses_the_frontend_boundary() {
    let previous = booted_app_state();
    let mut next = previous.clone();
    next.live_signals.rooms.insert(
        "!room:example.invalid".to_owned(),
        koushi_state::RoomLiveSignals::default(),
    );

    let delta = koushi_core::build_state_delta(10, &previous, &next)
        .expect("room live-signal changes should produce a state delta");
    let value = serde_json::to_value(FrontendDesktopSnapshotDelta::from(delta))
        .expect("room live-signal delta should serialize");

    assert_eq!(
        value["changed"]["state"]["domain"]["live_signals_rooms"]["!room:example.invalid"],
        json!({
            "receipts_by_event": {},
            "focused_receipts_by_event": {},
            "thread_receipts_by_event": {},
            "fully_read_event_id": null,
            "typing_user_ids": [],
            "typing_users": []
        })
    );
    assert!(value["changed"]["state"]["domain"]["live_signals"].is_null());
}

#[test]
fn room_live_signal_metadata_delta_crosses_the_frontend_boundary() {
    let mut previous = booted_app_state();
    previous.live_signals.rooms.insert(
        "!room:example.invalid".to_owned(),
        koushi_state::RoomLiveSignals {
            receipts_by_event: std::collections::BTreeMap::from([(
                "$event:example.invalid".to_owned(),
                koushi_state::LiveEventReceiptSummary {
                    total_count: 1,
                    ..Default::default()
                },
            )]),
            ..Default::default()
        },
    );
    let mut next = previous.clone();
    next.live_signals
        .rooms
        .get_mut("!room:example.invalid")
        .unwrap()
        .fully_read_event_id = Some("$read:example.invalid".to_owned());

    let delta = koushi_core::build_state_delta(10, &previous, &next)
        .expect("room metadata changes should produce a state delta");
    let value = serde_json::to_value(FrontendDesktopSnapshotDelta::from(delta))
        .expect("room metadata delta should serialize");
    let domain = &value["changed"]["state"]["domain"];

    assert_eq!(
        domain["live_signals_room_metadata_by_id"]["!room:example.invalid"]["fully_read_event_id"],
        json!("$read:example.invalid")
    );
    assert!(domain["live_signals_rooms"].is_null());
    assert!(domain["live_signals_receipts_by_room_event"].is_null());
    assert!(
        domain["live_signals_focused_receipts_by_room_event"].is_null(),
        "a metadata-only change must not publish a focused receipt slice"
    );
    assert!(
        domain["live_signals_thread_receipts_by_room_event"].is_null(),
        "a metadata-only change must not publish a thread receipt slice"
    );
}

#[test]
fn receipt_event_delta_crosses_the_frontend_boundary_without_full_room() {
    let mut previous = booted_app_state();
    previous.live_signals.rooms.insert(
        "!room:example.invalid".to_owned(),
        koushi_state::RoomLiveSignals {
            receipts_by_event: std::collections::BTreeMap::from([(
                "$event:example.invalid".to_owned(),
                koushi_state::LiveEventReceiptSummary {
                    total_count: 1,
                    ..Default::default()
                },
            )]),
            ..Default::default()
        },
    );
    let mut next = previous.clone();
    next.live_signals
        .rooms
        .get_mut("!room:example.invalid")
        .unwrap()
        .receipts_by_event
        .get_mut("$event:example.invalid")
        .unwrap()
        .total_count = 2;

    let delta = koushi_core::build_state_delta(10, &previous, &next)
        .expect("receipt event changes should produce a state delta");
    let value = serde_json::to_value(FrontendDesktopSnapshotDelta::from(delta))
        .expect("receipt event delta should serialize");
    let domain = &value["changed"]["state"]["domain"];

    assert_eq!(
        domain["live_signals_receipts_by_room_event"]["!room:example.invalid"]["$event:example.invalid"]
            ["total_count"],
        json!(2)
    );
    assert!(domain["live_signals_rooms"].is_null());
    assert!(domain["live_signals"].is_null());
    assert!(domain["live_signals_focused_receipts_by_room_event"].is_null());
    assert!(domain["live_signals_thread_receipts_by_room_event"].is_null());
}

#[test]
fn thread_scoped_receipt_delta_crosses_the_frontend_boundary_without_full_room() {
    let mut previous = booted_app_state();
    previous.live_signals.rooms.insert(
        "!room:example.invalid".to_owned(),
        koushi_state::RoomLiveSignals {
            thread_receipts_by_event: std::collections::BTreeMap::from([(
                "$root:example.invalid".to_owned(),
                std::collections::BTreeMap::from([(
                    "$reply:example.invalid".to_owned(),
                    koushi_state::LiveEventReceiptSummary {
                        total_count: 1,
                        ..Default::default()
                    },
                )]),
            )]),
            ..Default::default()
        },
    );
    let mut next = previous.clone();
    next.live_signals
        .rooms
        .get_mut("!room:example.invalid")
        .unwrap()
        .thread_receipts_by_event
        .get_mut("$root:example.invalid")
        .unwrap()
        .get_mut("$reply:example.invalid")
        .unwrap()
        .total_count = 2;

    let delta =
        koushi_core::build_state_delta(10, &previous, &next).expect("thread receipt change");
    let value = serde_json::to_value(FrontendDesktopSnapshotDelta::from(delta))
        .expect("thread receipt delta should serialize");
    let domain = &value["changed"]["state"]["domain"];

    assert_eq!(
        domain["live_signals_thread_receipts_by_room_event"]["!room:example.invalid"]["$root:example.invalid"]
            ["$reply:example.invalid"]["total_count"],
        json!(2)
    );
    assert!(domain["live_signals_focused_receipts_by_room_event"].is_null());
    assert!(domain["live_signals_receipts_by_room_event"].is_null());
    assert!(domain["live_signals_rooms"].is_null());
    assert!(domain["live_signals"].is_null());
}

#[test]
fn focused_scoped_receipt_delta_crosses_the_frontend_boundary_without_full_room() {
    let mut previous = booted_app_state();
    previous.live_signals.rooms.insert(
        "!room:example.invalid".to_owned(),
        koushi_state::RoomLiveSignals {
            focused_receipts_by_event: std::collections::BTreeMap::from([(
                "$target:example.invalid".to_owned(),
                std::collections::BTreeMap::from([(
                    "$reply:example.invalid".to_owned(),
                    koushi_state::LiveEventReceiptSummary {
                        total_count: 1,
                        ..Default::default()
                    },
                )]),
            )]),
            // A same-room thread scope that is unchanged must stay out of this
            // delta: the two scopes are never folded together.
            thread_receipts_by_event: std::collections::BTreeMap::from([(
                "$root:example.invalid".to_owned(),
                std::collections::BTreeMap::from([(
                    "$reply:example.invalid".to_owned(),
                    koushi_state::LiveEventReceiptSummary {
                        total_count: 5,
                        ..Default::default()
                    },
                )]),
            )]),
            ..Default::default()
        },
    );
    let mut next = previous.clone();
    next.live_signals
        .rooms
        .get_mut("!room:example.invalid")
        .unwrap()
        .focused_receipts_by_event
        .get_mut("$target:example.invalid")
        .unwrap()
        .get_mut("$reply:example.invalid")
        .unwrap()
        .total_count = 3;

    let delta =
        koushi_core::build_state_delta(10, &previous, &next).expect("focused receipt change");
    let value = serde_json::to_value(FrontendDesktopSnapshotDelta::from(delta))
        .expect("focused receipt delta should serialize");
    let domain = &value["changed"]["state"]["domain"];

    assert_eq!(
        domain["live_signals_focused_receipts_by_room_event"]["!room:example.invalid"]["$target:example.invalid"]
            ["$reply:example.invalid"]["total_count"],
        json!(3)
    );
    assert!(domain["live_signals_thread_receipts_by_room_event"].is_null());
    assert!(domain["live_signals_receipts_by_room_event"].is_null());
    assert!(domain["live_signals_rooms"].is_null());
    assert!(domain["live_signals"].is_null());
}

#[test]
fn profile_scalar_delta_crosses_the_frontend_boundary_without_full_profile() {
    let previous = booted_app_state();
    let mut next = previous.clone();
    next.profile.own.display_name = Some("Own User".to_owned());
    next.profile
        .local_aliases
        .insert("@user:example.invalid".to_owned(), "Alias".to_owned());
    next.profile
        .ignored_user_ids
        .insert("@ignored:example.invalid".to_owned());
    next.profile.update = koushi_state::ProfileUpdateState::SettingDisplayName {
        request_id: 9,
        display_name: Some("Own User".to_owned()),
    };

    let delta = koushi_core::build_state_delta(10, &previous, &next)
        .expect("profile changes should produce a state delta");
    let value = serde_json::to_value(FrontendDesktopSnapshotDelta::from(delta))
        .expect("profile delta should serialize");
    let domain = &value["changed"]["state"]["domain"];

    assert_eq!(domain["profile_own"]["display_name"], json!("Own User"));
    assert_eq!(
        domain["profile_local_aliases_by_id"]["@user:example.invalid"],
        json!("Alias")
    );
    assert_eq!(
        domain["profile_ignored_user_ids_by_id"]["@ignored:example.invalid"],
        json!(true)
    );
    assert_eq!(
        domain["profile_update"]["kind"],
        json!("settingDisplayName")
    );
    assert!(domain["profile"].is_null());
}

#[test]
fn live_signal_presence_delta_crosses_the_frontend_boundary() {
    let previous = booted_app_state();
    let mut next = previous.clone();
    next.live_signals.presence.insert(
        "@reader:example.invalid".to_owned(),
        koushi_state::PresenceKind::Online,
    );

    let delta = koushi_core::build_state_delta(10, &previous, &next)
        .expect("presence changes should produce a state delta");
    let value = serde_json::to_value(FrontendDesktopSnapshotDelta::from(delta))
        .expect("presence delta should serialize");

    assert_eq!(
        value["changed"]["state"]["domain"]["live_signals_presence_by_user"]["@reader:example.invalid"],
        json!("online")
    );
    assert!(value["changed"]["state"]["domain"]["live_signals"].is_null());
}

#[test]
fn search_crawler_room_delta_crosses_the_frontend_boundary() {
    let previous = booted_app_state();
    let mut next = previous.clone();
    next.search_crawler.rooms.insert(
        "!room-crawler:example.invalid".to_owned(),
        koushi_state::SearchCrawlerRoomState::Running {
            processed: 4,
            indexed: 3,
        },
    );

    let delta = koushi_core::build_state_delta(10, &previous, &next)
        .expect("search crawler room changes should produce a state delta");
    let value = serde_json::to_value(FrontendDesktopSnapshotDelta::from(delta))
        .expect("search crawler room delta should serialize");

    assert_eq!(
        value["changed"]["state"]["domain"]["search_crawler_rooms_by_id"]["!room-crawler:example.invalid"],
        json!({"kind": "running", "processed": 4, "indexed": 3})
    );
    assert!(value["changed"]["state"]["domain"]["search_crawler"].is_null());
}

#[test]
fn search_crawler_last_active_delta_crosses_the_frontend_boundary() {
    let previous = booted_app_state();
    let mut next = previous.clone();
    next.search_crawler.last_active = Some(koushi_state::SearchCrawlerLastActive {
        room_id: "!room-crawler:example.invalid".to_owned(),
        updated_at_ms: 1_800_000_001_000,
        status: koushi_state::SearchCrawlerLastActiveStatus::Completed,
        processed: 4,
        indexed: 3,
    });

    let delta = koushi_core::build_state_delta(11, &previous, &next)
        .expect("search crawler last-active changes should produce a state delta");
    let value = serde_json::to_value(FrontendDesktopSnapshotDelta::from(delta))
        .expect("search crawler last-active delta should serialize");

    assert_eq!(
        value["changed"]["state"]["domain"]["search_crawler_last_active"],
        json!({
            "room_id": "!room-crawler:example.invalid",
            "updated_at_ms": 1_800_000_001_000_u64,
            "status": "completed",
            "processed": 4,
            "indexed": 3
        })
    );
    assert!(value["changed"]["state"]["domain"]["search_crawler"].is_null());
}

#[test]
fn account_management_url_clear_crosses_the_frontend_boundary_as_null() {
    let previous = booted_app_state();
    let mut next = previous.clone();
    next.account_management_url = None;
    let delta = koushi_core::build_state_delta(10, &previous, &next)
        .expect("destination clear should produce a state delta");
    let value = serde_json::to_value(FrontendDesktopSnapshotDelta::from(delta))
        .expect("destination clear delta should serialize");

    assert_eq!(
        value["changed"]["state"]["domain"]["account_management_url"],
        json!(null)
    );
}

#[test]
fn space_member_state_delta_crosses_the_frontend_boundary() {
    let previous = booted_app_state();
    let mut next = previous.clone();
    next.space_members.selected_space_id = Some("!space:example.invalid".to_owned());
    next.space_members.generation = 4;

    let delta = koushi_core::build_state_delta(9, &previous, &next)
        .expect("Space member changes should produce a state delta");
    let value = serde_json::to_value(FrontendDesktopSnapshotDelta::from(delta))
        .expect("Space member delta should serialize");

    assert_eq!(
        value["changed"]["state"]["domain"]["space_members"]["generation"],
        json!(4)
    );
    assert_eq!(
        value["changed"]["state"]["domain"]["space_members"]["selected_space_id"],
        json!("!space:example.invalid")
    );
}

#[test]
fn frontend_snapshot_serializes_invite_previews() {
    let mut state = booted_app_state();
    state.invites.push(InvitePreview {
        room_id: "!invite:matrix.org".to_owned(),
        display_name: "Empty Room".to_owned(),
        display_name_placeholder: Some(koushi_state::RoomNamePlaceholder::Empty),
        avatar: None,
        topic: Some("Project topic".to_owned()),
        inviter_display_name: Some("Inviter".to_owned()),
        inviter_user_id: Some("@inviter:matrix.org".to_owned()),
        is_dm: true,
        is_space: false,
    });

    let value = serde_json::to_value(FrontendDesktopSnapshot::from(state))
        .expect("snapshot should serialize");

    assert_eq!(
        value["state"]["domain"]["invites"],
        json!([
            {
                    "room_id": "!invite:matrix.org",
                    "display_name": "Empty Room",
                    "display_name_placeholder": { "kind": "empty" },
                    "avatar": null,
                    "topic": "Project topic",
                    "inviter_display_name": "Inviter",
                    "inviter_user_id": "@inviter:matrix.org",
                    "is_dm": true,
                    "is_space": false
            }
        ])
    );
}

#[test]
fn frontend_snapshot_can_carry_state_delta_generation_for_reset_recovery() {
    let state = booted_app_state();
    let value = serde_json::to_value(FrontendDesktopSnapshot::from_versioned(state, 7))
        .expect("versioned snapshot should serialize");

    assert_eq!(value["state_generation"], json!(7));
    assert_eq!(value["state"]["domain"]["session"]["kind"], json!("ready"));
}

#[test]
fn frontend_snapshot_serializes_profile_and_summary_avatars() {
    let mut state = booted_app_state();
    let ready_avatar = AvatarImage {
        mxc_uri: "mxc://matrix.org/avatar".to_owned(),
        thumbnail: AvatarThumbnailState::Ready {
            source_ref: "avatar/1111111111111111".to_owned(),
            width: Some(64),
            height: Some(64),
            mime_type: Some("image/png".to_owned()),
        },
    };
    let room_avatar = AvatarImage {
        mxc_uri: "mxc://matrix.org/room".to_owned(),
        thumbnail: AvatarThumbnailState::NotRequested,
    };
    state.profile.own = OwnProfile {
        display_name: Some("Alice".to_owned()),
        avatar: Some(ready_avatar.clone()),
    };
    state.profile.users.insert(
        "@bob:matrix.org".to_owned(),
        UserProfile {
            user_id: "@bob:matrix.org".to_owned(),
            display_name: Some("Bob".to_owned()),
            display_label: "Bob".to_owned(),
            original_display_label: "Bob".to_owned(),
            mention_search_terms: vec!["Bob".to_owned(), "@bob:matrix.org".to_owned()],
            avatar: Some(ready_avatar),
        },
    );
    state.spaces.push(SpaceSummary {
        space_id: "!space:matrix.org".to_owned(),
        raw_name: None,
        display_name: "Space".to_owned(),
        avatar: Some(room_avatar.clone()),
        join_rule: None,
        topic: None,
        child_room_ids: vec![],
        parent_side_child_room_ids: vec![],
        order: None,
    });
    state.rooms.push(RoomSummary {
        display_name_placeholder: None,
        display_label_placeholder: None,
        room_id: "!room:matrix.org".to_owned(),
        display_name: "Room".to_owned(),
        display_label: "Room".to_owned(),
        original_display_label: "Room".to_owned(),
        avatar: Some(room_avatar),
        is_dm: false,
        dm_user_ids: Vec::new(),
        tags: RoomTags::default(),
        unread_count: 2,
        notification_count: 2,
        highlight_count: 1,
        thread_unread_count: 0,
        thread_highlight_count: 0,
        marked_unread: false,
        recency_stamp: None,
        conversation_activity: None,
        latest_event: None,
        parent_space_ids: vec![],
        dm_space_ids: vec![],
        is_encrypted: false,
        joined_members: 0,
    });

    let value = serde_json::to_value(FrontendDesktopSnapshot::from(state))
        .expect("snapshot should serialize");

    assert_eq!(
        value["state"]["domain"]["profile"]["own"],
        json!({
                "display_name": "Alice",
                "avatar": {
                    "mxc_uri": "mxc://matrix.org/avatar",
                    "thumbnail": {
                        "kind": "ready",
                        "source_ref": "avatar/1111111111111111",
                        "width": 64,
                        "height": 64,
                        "mime_type": "image/png"
                }
            }
        })
    );
    assert_eq!(
        value["state"]["domain"]["profile"]["users"]["@bob:matrix.org"]["avatar"]["thumbnail"]["kind"],
        json!("ready")
    );
    assert_eq!(
        value["state"]["domain"]["profile"]["users"]["@bob:matrix.org"]["original_display_label"],
        json!("Bob")
    );
    assert_eq!(
        value["state"]["domain"]["spaces"][0]["avatar"],
        json!({
                "mxc_uri": "mxc://matrix.org/room",
                "thumbnail": { "kind": "notRequested" }
        })
    );
    assert_eq!(
        value["state"]["domain"]["rooms"][0]["avatar"],
        json!({
                "mxc_uri": "mxc://matrix.org/room",
                "thumbnail": { "kind": "notRequested" }
        })
    );
    assert_eq!(
        value["state"]["domain"]["rooms"][0]["original_display_label"],
        json!("Room")
    );
    assert_eq!(
        value["state"]["domain"]["rooms"][0]["dm_space_ids"],
        json!([])
    );
    assert_eq!(
        value["sidebar"]["account_home"]["highlight_count"],
        json!(1)
    );
    assert_eq!(
        value["sidebar"]["space_rooms"][0]["highlight_count"],
        json!(1)
    );
    assert_eq!(value["sidebar"]["space_highlight_count"], json!(1));
}

#[test]
fn frontend_snapshot_serializes_home_invite_and_attention_counts() {
    // #330: the Home rail badge renders `attention_count`, and its accessible
    // label names unread messages and invites separately, so all three have
    // to cross the Tauri boundary.
    let mut state = booted_app_state();
    for room_id in ["!invite-one:matrix.org", "!invite-two:matrix.org"] {
        state.invites.push(InvitePreview {
            room_id: room_id.to_owned(),
            display_name: "Invite".to_owned(),
            display_name_placeholder: None,
            avatar: None,
            topic: None,
            inviter_display_name: None,
            inviter_user_id: None,
            is_dm: false,
            is_space: false,
        });
    }

    let value = serde_json::to_value(FrontendDesktopSnapshot::from(state))
        .expect("snapshot should serialize");
    let home = &value["sidebar"]["account_home"];
    let unread = home["unread_count"].as_u64().expect("unread count");

    assert_eq!(home["invite_count"], json!(2));
    assert_eq!(
        home["attention_count"],
        json!(unread + 2),
        "the badge total is unread messages plus pending invites"
    );
    assert_eq!(
        home["unread_count"],
        json!(unread),
        "invites must not be folded into the unread message count"
    );
}

#[test]
fn frontend_snapshot_sidebar_respects_muted_rooms_like_the_delta_path() {
    // The full-snapshot and delta transports must agree. Composing the
    // snapshot sidebar from rooms and spaces alone dropped mute filtering,
    // so the same state produced a different Home badge depending on which
    // transport delivered it.
    let mut state = booted_app_state();
    state.rooms.push(RoomSummary {
        display_name_placeholder: None,
        display_label_placeholder: None,
        room_id: "!muted:matrix.org".to_owned(),
        display_name: "Muted".to_owned(),
        display_label: "Muted".to_owned(),
        original_display_label: "Muted".to_owned(),
        avatar: None,
        is_dm: false,
        dm_user_ids: Vec::new(),
        tags: RoomTags::default(),
        unread_count: 4,
        notification_count: 4,
        highlight_count: 2,
        thread_unread_count: 0,
        thread_highlight_count: 0,
        marked_unread: false,
        recency_stamp: None,
        conversation_activity: None,
        latest_event: None,
        parent_space_ids: vec![],
        dm_space_ids: vec![],
        is_encrypted: false,
        joined_members: 0,
    });
    state.room_notification_settings.insert(
        "!muted:matrix.org".to_owned(),
        koushi_state::RoomNotificationSettings {
            mode: koushi_state::RoomNotificationMode::Mute,
            ..koushi_state::RoomNotificationSettings::default()
        },
    );

    let value = serde_json::to_value(FrontendDesktopSnapshot::from(state))
        .expect("snapshot should serialize");

    assert_eq!(
        value["sidebar"]["account_home"]["unread_count"],
        json!(0),
        "a muted room must not raise the Home unread count"
    );
    assert_eq!(
        value["sidebar"]["account_home"]["highlight_count"],
        json!(0),
        "a muted room must not raise the Home highlight count"
    );
}

#[test]
fn frontend_snapshot_locale_profile_follows_rust_owned_locale_settings() {
    let mut state = booted_app_state();
    state.settings.values.locale = LocaleSettings {
        language_tag: Some("ar-XB".to_owned()),
        text_direction: TextDirectionPreference::Auto,
    };

    let value = serde_json::to_value(FrontendDesktopSnapshot::from(state))
        .expect("snapshot should serialize");

    assert_eq!(
        value["state"]["domain"]["locale_profile"]["lang"],
        json!("ar-XB")
    );
    assert_eq!(
        value["state"]["domain"]["locale_profile"]["dir"],
        json!("rtl")
    );
    assert_eq!(
        value["state"]["domain"]["locale_profile"]["catalog_locale"],
        json!("pseudo")
    );
    assert_eq!(
        value["state"]["domain"]["locale_profile"]["pseudo_locale"],
        json!("bidi")
    );
    assert_ne!(
        value["state"]["domain"]["locale_profile"]["modifier_labels"]["primary"],
        json!(null)
    );
}

#[test]
fn frontend_snapshot_typography_profile_follows_rust_owned_typography_settings() {
    let mut state = booted_app_state();
    state.settings.values.typography = TypographySettings {
        font: FontPreference::Inter,
        emoji: EmojiPreference::TwemojiColr,
    };

    let value = serde_json::to_value(FrontendDesktopSnapshot::from(state))
        .expect("snapshot should serialize");

    assert_eq!(
        value["state"]["domain"]["typography_profile"]["font"],
        json!("inter")
    );
    assert_eq!(
        value["state"]["domain"]["typography_profile"]["emoji"],
        json!("twemojiColr")
    );
    assert_eq!(
        value["state"]["domain"]["typography_profile"]["font_asset"],
        json!("bundledPreferred")
    );
    assert_eq!(
        value["state"]["domain"]["typography_profile"]["emoji_asset"],
        json!("bundledPreferred")
    );
    assert_ne!(
        value["state"]["domain"]["typography_profile"]["platform"],
        json!(null)
    );
}

#[test]
fn frontend_snapshot_quick_reactions_profile_follows_rust_owned_settings() {
    let mut state = booted_app_state();
    state.settings.values.composer.recent_emojis =
        vec!["\u{1f680}".to_owned(), "\u{1f525}".to_owned()];

    let default_value = serde_json::to_value(FrontendDesktopSnapshot::from(state.clone()))
        .expect("default snapshot should serialize");
    assert_eq!(
        default_value["state"]["domain"]["quick_reactions_profile"]["is_customized"],
        json!(false)
    );
    assert_eq!(
        default_value["state"]["domain"]["quick_reactions_profile"]["reactions"][0],
        json!("\u{1f680}")
    );
    assert_eq!(
        default_value["state"]["domain"]["quick_reactions_profile"]["reactions"][1],
        json!("\u{1f525}")
    );

    state.settings.values.quick_reactions.reactions =
        Some(vec!["LGTM".to_owned(), "+1".to_owned()]);
    let custom_value = serde_json::to_value(FrontendDesktopSnapshot::from(state))
        .expect("custom snapshot should serialize");
    assert_eq!(
        custom_value["state"]["domain"]["quick_reactions_profile"],
        json!({ "reactions": ["LGTM", "+1"], "is_customized": true })
    );
}

#[test]
fn frontend_snapshot_serializes_verification_gate() {
    let state = AppState {
        session: SessionState::AwaitingVerification {
            info: SessionInfo {
                homeserver: "https://matrix.org".to_owned(),
                user_id: "@user:matrix.org".to_owned(),
                device_id: "DEVICE".to_owned(),
                authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
            },
            gate: koushi_state::VerificationGateState {
                methods: vec![
                    koushi_state::VerificationMethodCapability::RecoveryKey,
                    koushi_state::VerificationMethodCapability::SecurityPhrase,
                ],
                account_kind: koushi_state::VerificationAccountKind::ExistingIdentity,
                failure: None,
                backed_up_keys: None,
            },
        },
        sync: SyncState::Running,
        ..AppState::default()
    };

    let value = serde_json::to_value(FrontendDesktopSnapshot::from(state))
        .expect("snapshot should serialize");

    assert_eq!(
        value["state"]["domain"]["session"]["kind"],
        json!("awaitingVerification")
    );
    assert_eq!(
        value["state"]["domain"]["session"]["gate"]["methods"],
        json!(["recoveryKey", "securityPhrase"])
    );
    assert_eq!(value["state"]["domain"]["sync"], json!("running"));
}

/// #1049: the identity bootstrap's recovery key reaches the WebView only
/// through the #927 reveal slot; the session DTO stays coarse.
#[test]
fn frontend_snapshot_reveals_the_bootstrap_key_only_in_the_reveal_slot() {
    const SYNTHETIC_KEY: &str = "synthetic-bootstrap-dto-key-1049";
    let mut state = AppState {
        session: SessionState::AwaitingBootstrapConfirmation {
            info: SessionInfo {
                homeserver: "https://matrix.example.invalid".to_owned(),
                user_id: "@user:example.invalid".to_owned(),
                device_id: "DEVICE".to_owned(),
                authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
            },
            gate: koushi_state::VerificationGateState {
                methods: vec![koushi_state::VerificationMethodCapability::Bootstrap],
                account_kind: koushi_state::VerificationAccountKind::NewIdentity,
                failure: None,
                backed_up_keys: None,
            },
            flow_id: 41,
        },
        ..AppState::default()
    };
    state.e2ee_trust.key_management.secure_backup_setup =
        koushi_state::SecureBackupSetupState::RecoveryKeyReady {
            request_id: 41,
            recovery_key: koushi_state::RecoveryKeyMaterial::new(SYNTHETIC_KEY),
            delivery: koushi_state::RecoveryKeyDeliveryState::NotWritten,
            confirmation_failed: false,
        };

    let revealed = state.clone();
    let value = serde_json::to_value(FrontendDesktopSnapshot::from(state))
        .expect("snapshot should serialize");

    let session = &value["state"]["domain"]["session"];
    assert_eq!(
        session,
        &json!({
            "kind": "awaitingBootstrapConfirmation",
            "homeserver": "https://matrix.example.invalid",
            "user_id": "@user:example.invalid",
            "device_id": "DEVICE",
            "gate": { "methods": ["bootstrap"], "account_kind": "newIdentity", "failureKind": null },
            "flow_id": 41
        })
    );
    assert_eq!(
        value["state"]["domain"]["e2ee_trust"]["key_management"]["secure_backup_setup"],
        json!({
            "kind": "recoveryKeyReady",
            "request_id": 41,
            "recovery_key": SYNTHETIC_KEY,
            "delivery": { "kind": "notWritten" },
            "confirmation_failed": false
        })
    );

    // The QA window title observes the gate but never the revealed key.
    let title = crate::commands::qa_window_title_string(&revealed, 0);
    assert!(
        title.contains("session=awaitingBootstrapConfirmation"),
        "{title}"
    );
    assert!(!title.contains(SYNTHETIC_KEY), "{title}");
}

#[test]
fn frontend_session_gate_variants_are_private_safe_json() {
    let info = SessionInfo {
        homeserver: "https://example.invalid".into(),
        user_id: "@private:example.invalid".into(),
        device_id: "PRIVATEDEVICE".into(),
        authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
    };
    let gate = koushi_state::VerificationGateState {
        methods: vec![
            koushi_state::VerificationMethodCapability::ExistingDeviceSas,
            koushi_state::VerificationMethodCapability::Bootstrap,
        ],
        account_kind: koushi_state::VerificationAccountKind::ExistingIdentity,
        failure: Some(koushi_state::VerificationGateFailureKind::Network),
        backed_up_keys: None,
    };
    let sessions = [
        SessionState::Provisional {
            info: info.clone(),
            phase: koushi_state::ProvisionalPhase::RecheckingTrust {
                failure: Some(koushi_state::VerificationGateFailureKind::Timeout),
            },
        },
        SessionState::AwaitingVerification {
            info: info.clone(),
            gate: gate.clone(),
        },
        SessionState::Verifying {
            info: info.clone(),
            gate: gate.clone(),
            method: koushi_state::VerificationMethod::ExistingDeviceSas,
            flow_id: 7,
            sas_emojis: vec![
                koushi_state::SasEmoji {
                    symbol: "🐶".into(),
                    description: "dog".into()
                };
                7
            ],
        },
        SessionState::AwaitingBootstrapConfirmation {
            info: info.clone(),
            gate: gate.clone(),
            flow_id: 8,
        },
        SessionState::Rejecting {
            info,
            reason: koushi_state::VerificationGateRejectReason::UserRejected,
        },
    ];
    let expected = [
        "provisional",
        "awaitingVerification",
        "verifying",
        "awaitingBootstrapConfirmation",
        "rejecting",
    ];
    for (session, kind) in sessions.into_iter().zip(expected) {
        let value =
            serde_json::to_value(super::FrontendSessionState::from(session)).expect("gate DTO");
        assert_eq!(value["kind"], kind);
        let wire = value.to_string();
        assert!(!wire.contains("secret"));
        assert!(!wire.contains("destination_path"));
        assert!(!wire.contains("target_user"));
    }
}

#[test]
fn frontend_capability_blocked_session_serializes_typed_failures() {
    let info = SessionInfo {
        homeserver: "https://example.invalid".into(),
        user_id: "@blocked:example.invalid".into(),
        device_id: "BLOCKEDDEVICE".into(),
        authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
    };

    for (failure, expected) in [
        (
            koushi_state::SlidingSyncCapabilityFailureKind::Unsupported,
            "unsupported",
        ),
        (
            koushi_state::SlidingSyncCapabilityFailureKind::Unreachable,
            "unreachable",
        ),
        (
            koushi_state::SlidingSyncCapabilityFailureKind::InvalidResponse,
            "invalidResponse",
        ),
    ] {
        let value = serde_json::to_value(super::FrontendSessionState::from(
            SessionState::CapabilityBlocked {
                info: info.clone(),
                failure,
            },
        ))
        .expect("capability-blocked session should serialize");
        assert_eq!(value["kind"], "capabilityBlocked");
        assert_eq!(value["failure"], expected);
    }
}

#[test]
fn frontend_sync_state_serializes_failed_and_reconnecting() {
    assert_eq!(
        serde_json::to_value(FrontendSyncState::from(SyncState::Failed {
            reason: "limited network".to_owned(),
        }))
        .expect("failed sync should serialize"),
        json!({ "failed": "limited network" })
    );
    assert_eq!(
        serde_json::to_value(FrontendSyncState::from(SyncState::Reconnecting {
            reason: "limited network".to_owned(),
        }))
        .expect("reconnecting sync should serialize"),
        json!({ "reconnecting": "limited network" })
    );
}

#[test]
fn composer_revision_tauri_wire_round_trips_max_and_rejects_numeric() {
    use koushi_state::{ComposerDraftRevision, ComposerState, ThreadPaneState, TimelinePaneState};

    let mut state = booted_app_state();
    state.timeline = TimelinePaneState {
        composer: ComposerState {
            draft_revision: ComposerDraftRevision::MAX,
            last_accepted_clear_revision: ComposerDraftRevision::MAX,
            ..ComposerState::default()
        },
        ..TimelinePaneState::default()
    };
    state.thread = ThreadPaneState::Open {
        room_id: "!room:example.invalid".to_owned(),
        root_event_id: "$root:example.invalid".to_owned(),
        intent: koushi_state::ThreadOpenIntent::ExistingThread,
        is_subscribed: true,
        composer: ComposerState {
            draft_revision: ComposerDraftRevision::MAX,
            last_accepted_clear_revision: ComposerDraftRevision::MAX,
            ..ComposerState::default()
        },
        staged_uploads: Vec::new(),
    };

    let value = serde_json::to_value(FrontendDesktopSnapshot::from(state))
        .expect("max composer revisions should serialize");
    let max = json!("340282366920938463463374607431768211455");
    assert_eq!(
        value["state"]["ui"]["timeline"]["composer"]["draft_revision"],
        max
    );
    assert_eq!(
        value["state"]["ui"]["timeline"]["composer"]["last_accepted_clear_revision"],
        max
    );
    assert_eq!(
        value["state"]["ui"]["thread"]["composer"]["draft_revision"],
        max
    );
    assert_eq!(
        value["state"]["ui"]["thread"]["composer"]["last_accepted_clear_revision"],
        max
    );

    assert!(
        serde_json::from_value::<ComposerDraftRevision>(json!(
            "340282366920938463463374607431768211455"
        ))
        .is_ok()
    );
    assert!(serde_json::from_value::<ComposerDraftRevision>(json!(1)).is_err());
}

/// #1363/#1366: the bound React slices with crosses the IPC boundary under the
/// exact snake_case field names `apps/desktop/src/domain/types.ts` declares.
///
/// The DTO golden carries `section_bounds` for its maximally-populated state,
/// but every section there is at or below the bound, so this also pins the
/// values a long section produces (`hidden_count`, `shows_expand_control`).
#[test]
fn the_sidebar_section_bound_serializes_a_hidden_count() {
    let bound = koushi_state::SidebarSectionBound::project(9, false, None);
    assert_eq!(
        serde_json::to_value(bound).expect("the bound should serialize"),
        json!({
            "visible_limit": 5,
            "total_count": 9,
            "visible_count": 5,
            "hidden_count": 4,
            "expanded": false,
            "pinned_row_index": null,
            "shows_expand_control": true,
        })
    );
}

/// #1939: the pin the renderer draws as one extra row below the bounded rows
/// crosses the IPC boundary as a real index, not a boolean.
#[test]
fn the_sidebar_section_bound_serializes_the_pinned_row() {
    let bound = koushi_state::SidebarSectionBound::project(9, false, Some(8));
    assert_eq!(
        serde_json::to_value(bound).expect("the bound should serialize"),
        json!({
            "visible_limit": 5,
            "total_count": 9,
            "visible_count": 5,
            "hidden_count": 3,
            "expanded": false,
            "pinned_row_index": 8,
            "shows_expand_control": true,
        })
    );
}

/// Characterization / golden test for the complete `FrontendAppState` DTO wire shape.
///
/// Purpose: lock in the exact JSON serialization of `FrontendDesktopSnapshot` so any
/// later Phase 2 (file splits) or Phase 4 (domain/ui DTO reorg) that silently drops,
/// renames, or reorders a field is caught immediately.
///
/// The golden artifact lives at `tests/golden/frontend_app_state.json`.
///
/// To regenerate: `UPDATE_GOLDEN=1 cargo test -p koushi-desktop frontend_app_state_golden_matches_maximally_populated_state`
///
/// When to regenerate: ONLY after an intentional, reviewed DTO change (Phase 4 etc.).
/// A failing golden test with no intentional change signals an accidental field loss —
/// investigate before regenerating.
#[test]
fn frontend_app_state_golden_matches_maximally_populated_state() {
    use koushi_state::{
        ActivityMarkReadState, ActivityRow, ActivityState, ActivityStream, ActivityTab,
        AttachmentFilter, AttachmentKind, AttachmentResult, AttachmentScope, AttachmentSort,
        AvatarImage, AvatarThumbnailState, BasicOperationState, CrossSigningStatus,
        DeviceCleanupFailureKind, DeviceCleanupLocalMode, DeviceCleanupRemoteOutcome,
        DeviceCleanupState, DirectoryJoinState, DirectoryPreviewJoinability,
        DirectoryPreviewMembership, DirectoryPreviewState, DirectoryQuery, DirectoryQueryState,
        DirectoryRoomPreview, DirectoryRoomSummary, DirectoryState, E2eeKeyManagementState,
        E2eeTrustState, FilesViewState, FocusedContextState, IdentityResetState, InvitePreview,
        KeyBackupStatus, LiveSignalsState, LocalEncryptionState, MediaTransferProgress,
        NativeAttentionCandidate, NativeAttentionCapabilities, NativeAttentionCapability,
        NativeAttentionDispatchState, NativeAttentionState, NativeAttentionSummary,
        NavigationState, OwnProfile, PinOp, PinOperationState, PinnedEvent, RoomAttentionKind,
        RoomHistoryVisibility, RoomInteractionState, RoomJoinRule, RoomLatestEventSummary,
        RoomLiveSignals, RoomManagementOperationState, RoomManagementState, RoomMemberRole,
        RoomMemberSummary, RoomNotificationSettings, RoomPermissionFacts, RoomSettingsSnapshot,
        RoomSummary, RoomTags, SearchMatchField, SearchMatchKind, SearchResult, SearchScope,
        SearchState, SessionInfo, SessionState, SpaceSummary, SyncState, TextRange,
        ThreadAttentionState, ThreadsListItem, ThreadsListState, TimelineMediaDownloadState,
        TimelinePaneState, UserProfile, VerificationFlowState,
    };
    use std::collections::BTreeMap;

    // Construct a maximally-populated AppState. Every section gets at least one
    // non-default field so that Phase 2/4 refactors cannot silently drop it.
    // All identifiers are synthetic (example.invalid / fixture pattern).
    let session_info = SessionInfo {
        homeserver: "https://matrix.example.invalid".to_owned(),
        user_id: "@fixture:example.invalid".to_owned(),
        device_id: "FIXTURE_DEVICE".to_owned(),
        authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
    };
    let avatar = AvatarImage {
        mxc_uri: "mxc://example.invalid/fixture-avatar".to_owned(),
        thumbnail: AvatarThumbnailState::Ready {
            source_ref: "avatar/2222222222222222".to_owned(),
            width: Some(64),
            height: Some(64),
            mime_type: Some("image/png".to_owned()),
        },
    };

    let mut state = AppState {
        session_disclosure_epoch: 42,
        session: SessionState::Ready(session_info.clone()),
        account_management_url: Some(koushi_state::AccountManagementUrl::from_validated(
            "https://account.example.invalid/devices".to_owned(),
        )),
        device_cleanup: DeviceCleanupState::LocalResetFailed {
            request_id: 370,
            mode: DeviceCleanupLocalMode::RemoteRemoved {
                outcome: DeviceCleanupRemoteOutcome::AlreadyAbsent,
            },
            failure: DeviceCleanupFailureKind::LocalData,
        },
        sync: SyncState::Running,
        ..AppState::default()
    };
    state
        .account_management_capabilities
        .sign_out_other_sessions = koushi_state::OtherSessionsSignOutCapability::Enabled {
        auth: koushi_state::OtherSessionsSignOutAuth::NoPassword,
    };
    state.settings.values.quick_reactions.reactions =
        Some(vec!["\u{1f44d}\u{fe0f}".to_owned(), "LGTM".to_owned()]);
    state.settings.values.gif_picker = koushi_state::GifPickerSettings {
        enabled: true,
        provider: koushi_state::GifProviderKind::Giphy,
        rating: koushi_state::GifContentRating::Pg,
    };
    state.current_session_status = koushi_state::CurrentSessionStatusState::Ready {
        request_id: 369,
        details: koushi_state::CurrentSessionStatusDetails::new(
            Some("Fixture Device".to_owned()),
            session_info.device_id.clone(),
            koushi_state::SessionAuthenticationMethod::OAuth,
            koushi_state::CurrentSessionSyncState::Running,
            koushi_state::CurrentDeviceTrustState::Verified,
            true,
            koushi_state::OwnIdentityVerification::Verified,
            koushi_state::CurrentSessionBackupState::Ready,
            1_722_000_000_000,
        ),
    };

    // profile — own + one cached user
    state.profile.own = OwnProfile {
        display_name: Some("Fixture User".to_owned()),
        avatar: Some(avatar.clone()),
    };
    state.profile.users.insert(
        "@other:example.invalid".to_owned(),
        UserProfile {
            user_id: "@other:example.invalid".to_owned(),
            display_name: Some("Other Fixture".to_owned()),
            display_label: "Other Fixture".to_owned(),
            original_display_label: "Other Fixture".to_owned(),
            mention_search_terms: vec!["other".to_owned()],
            avatar: Some(avatar.clone()),
        },
    );

    // spaces + rooms
    state.spaces.push(SpaceSummary {
        space_id: "!space:example.invalid".to_owned(),
        order: Some("m".to_owned()),
        raw_name: Some("Fixture Space Canonical Name".to_owned()),
        display_name: "Fixture Space".to_owned(),
        avatar: None,
        join_rule: Some(RoomJoinRule::KnockRestricted),
        topic: Some("Fixture Space description\nSecond line".to_owned()),
        child_room_ids: vec![
            "!room:example.invalid".to_owned(),
            "!low-priority-room:example.invalid".to_owned(),
            "!not-joined-room:example.invalid".to_owned(),
        ],
        parent_side_child_room_ids: vec![
            "!room:example.invalid".to_owned(),
            "!low-priority-room:example.invalid".to_owned(),
            "!not-joined-room:example.invalid".to_owned(),
        ],
    });
    // #961: the Space's advertised children, populated so the golden proves the
    // shape of a real entry rather than an empty list.
    state.space_children = koushi_state::SpaceChildrenState {
        selected_space_id: Some("!space:example.invalid".to_owned()),
        generation: 3,
        children: vec![koushi_state::SpaceChildSummary {
            room_id: "!not-joined-room:example.invalid".to_owned(),
            display_name: "Fixture Not Joined Room".to_owned(),
            // #1070: populated so the golden proves the placeholder shape.
            display_name_placeholder: Some(koushi_state::RoomNamePlaceholder::EmptyWas {
                previous_names: "Fixture Former Member".to_owned(),
            }),
            avatar: Some(AvatarImage {
                mxc_uri: "mxc://example.invalid/not-joined".to_owned(),
                thumbnail: AvatarThumbnailState::NotRequested,
            }),
            topic: Some("Fixture child description".to_owned()),
            membership: koushi_state::SpaceChildMembership::NotJoined,
            can_join: true,
            // #1410: populated so the golden proves the suggested shapes.
            suggested: true,
            is_space: false,
            joined_members: 12,
        }],
        load: koushi_state::SpaceChildrenLoadState::Idle,
        can_edit_suggested: true,
        suggested_edit: koushi_state::SpaceChildSuggestedEditState::Failed {
            child_room_id: "!not-joined-room:example.invalid".to_owned(),
            suggested: false,
            failure: koushi_state::OperationFailureKind::Forbidden,
        },
        suggested_offer: koushi_state::SuggestedRoomsOffer::Completed {
            space_id: "!space:example.invalid".to_owned(),
            results: vec![koushi_state::SuggestedRoomJoinResult {
                room_id: "!not-joined-room:example.invalid".to_owned(),
                display_name: "Fixture Not Joined Room".to_owned(),
                display_name_placeholder: None,
                failure: Some(koushi_state::OperationFailureKind::Forbidden),
            }],
        },
        ..Default::default()
    };
    state.rooms.push(RoomSummary {
        display_name_placeholder: None,
        display_label_placeholder: None,
        room_id: "!room:example.invalid".to_owned(),
        display_name: "Fixture Room".to_owned(),
        display_label: "Fixture Room".to_owned(),
        original_display_label: "Fixture Room".to_owned(),
        avatar: Some(avatar.clone()),
        is_dm: false,
        dm_user_ids: Vec::new(),
        tags: RoomTags::default(),
        unread_count: 3,
        notification_count: 2,
        highlight_count: 1,
        thread_unread_count: 0,
        thread_highlight_count: 0,
        marked_unread: false,
        recency_stamp: Some(1_000_000),
        conversation_activity: None,
        latest_event: Some(RoomLatestEventSummary {
            preview_formulas: Vec::new(),
            event_id: "$fixture-latest:example.invalid".to_owned(),
            relation_type: None,
            relation_event_id: None,
            thread_root_event_id: None,
            sender_id: Some("@other:example.invalid".to_owned()),
            sender_label: Some("Other Fixture".to_owned()),
            sender_avatar: None,
            preview: Some("Fixture latest message".to_owned()),
            message_text: None,
            timestamp_ms: 1_000_000,
            is_redacted: false,
        }),
        parent_space_ids: vec!["!space:example.invalid".to_owned()],
        dm_space_ids: vec![],
        is_encrypted: true,
        joined_members: 4,
    });
    // A low-priority conversation populates `sections.low_priority` so the
    // golden proves the #955 section split, not just the field's presence.
    state.rooms.push(RoomSummary {
        display_name_placeholder: None,
        display_label_placeholder: None,
        room_id: "!low-priority-room:example.invalid".to_owned(),
        display_name: "Fixture Low Priority Room".to_owned(),
        display_label: "Fixture Low Priority Room".to_owned(),
        original_display_label: "Fixture Low Priority Room".to_owned(),
        avatar: None,
        is_dm: false,
        dm_user_ids: Vec::new(),
        tags: RoomTags {
            favourite: None,
            low_priority: Some(koushi_state::RoomTagInfo {
                order: Some("0.25".to_owned()),
            }),
        },
        unread_count: 7,
        notification_count: 7,
        highlight_count: 2,
        thread_unread_count: 0,
        thread_highlight_count: 0,
        marked_unread: false,
        recency_stamp: Some(950_000),
        conversation_activity: None,
        latest_event: None,
        parent_space_ids: vec!["!space:example.invalid".to_owned()],
        dm_space_ids: vec![],
        is_encrypted: false,
        joined_members: 3,
    });
    // #1050: an unnamed room whose members left carries the SDK's structured
    // empty-room placeholder beside its English caller-data labels.
    let former_members = koushi_state::RoomNamePlaceholder::EmptyWas {
        previous_names: "Former Fixture".to_owned(),
    };
    state.rooms.push(RoomSummary {
        display_name_placeholder: Some(former_members.clone()),
        display_label_placeholder: Some(former_members),
        room_id: "!redacted-room:example.invalid".to_owned(),
        display_name: "Empty Room (was Former Fixture)".to_owned(),
        display_label: "Empty Room (was Former Fixture)".to_owned(),
        original_display_label: "Empty Room (was Former Fixture)".to_owned(),
        avatar: None,
        is_dm: false,
        dm_user_ids: Vec::new(),
        tags: RoomTags::default(),
        unread_count: 0,
        notification_count: 0,
        highlight_count: 0,
        thread_unread_count: 0,
        thread_highlight_count: 0,
        marked_unread: false,
        recency_stamp: Some(900_000),
        conversation_activity: None,
        latest_event: Some(RoomLatestEventSummary {
            preview_formulas: Vec::new(),
            event_id: "$fixture-redacted:example.invalid".to_owned(),
            relation_type: None,
            relation_event_id: None,
            thread_root_event_id: None,
            sender_id: Some("@other:example.invalid".to_owned()),
            sender_label: Some("Other Fixture".to_owned()),
            sender_avatar: None,
            preview: None,
            message_text: None,
            timestamp_ms: 900_000,
            is_redacted: true,
        }),
        parent_space_ids: vec![],
        dm_space_ids: vec![],
        is_encrypted: false,
        joined_members: 2,
    });
    // A scoped Low priority preference exercises the optional
    // `SidebarScopeSettings.low_priority` entry and `low_priority_collapsed`.
    state.settings.values.sidebar.collapsed.low_priority = true;
    // A non-default MCP switch proves the field crosses the wire (#1536).
    state.settings.values.mcp.enabled = false;
    // A non-empty allow-list edit proves the mention feed's lists cross the wire
    // too, in both directions (#2110).
    state.settings.values.mcp.allowed_senders = koushi_state::MentionAllowedSenders {
        added: vec!["@added:example.invalid".to_owned()],
        removed: vec!["@removed:example.invalid".to_owned()],
    };
    state.settings.values.sidebar.apply_section_patch(
        koushi_state::SidebarSectionPatch {
            scope: "!space:example.invalid".to_owned(),
            section: koushi_state::SidebarSectionKind::LowPriority,
            collapsed: Some(true),
            sort: None,
            // #1366: exercise the persisted bound preference next to the
            // independent collapse choice.
            expanded: Some(true),
        },
        state.settings.values.room_list_sort,
    );
    state.room_list.readiness = koushi_state::RoomListReadiness::Ready {
        source: koushi_state::RoomListSource::Live,
        generation: 9,
    };

    // invites
    state.invites.push(InvitePreview {
        room_id: "!invite:example.invalid".to_owned(),
        display_name: "Fixture Invite".to_owned(),
        display_name_placeholder: None,
        avatar: None,
        topic: Some("Fixture invite topic".to_owned()),
        inviter_display_name: Some("Inviter".to_owned()),
        inviter_user_id: Some("@inviter:example.invalid".to_owned()),
        is_dm: false,
        is_space: false,
    });

    // navigation — active room + space
    state.navigation = NavigationState {
        active_room_id: Some("!room:example.invalid".to_owned()),
        active_space_id: Some("!space:example.invalid".to_owned()),
        home_selection: koushi_state::HomeSelection::DirectMessage {
            room_id: "!dm:example.invalid".to_owned(),
        },
        space_local_presentations: koushi_state::SpaceLocalPresentations(BTreeMap::from([(
            "!space:example.invalid".to_owned(),
            koushi_state::SpaceLocalPresentation {
                name: Some("Local Space".to_owned()),
                icon: Some("L".to_owned()),
            },
        )])),
        legacy_frontend_preferences_imported: true,
        legacy_space_order: vec!["!space:example.invalid".to_owned()],
        last_room_by_space_id: BTreeMap::from([(
            "!space:example.invalid".to_owned(),
            "!room:example.invalid".to_owned(),
        )]),
        // #445: exercise the real shape — a DMs-surface selection, which an
        // empty map or a `None` room id would not prove.
        last_selection_by_space_id: BTreeMap::from([(
            "!space:example.invalid".to_owned(),
            koushi_state::SpaceNavigationSelection {
                surface: koushi_state::SpaceConversationSurface::Dms,
                room_id: Some("!dm:example.invalid".to_owned()),
            },
        )]),
        room_scroll_anchors: BTreeMap::new(),
        main_timeline_anchor: None,
        event_navigation: koushi_state::EventNavigationState::Idle,
        // #1366: session-only, so it never reaches this DTO.
        revealed_sidebar_section: None,
    };

    // room_interactions
    state.room_interactions.insert(
        "!room:example.invalid".to_owned(),
        RoomInteractionState {
            pinned_events: vec![PinnedEvent {
                preview_formulas: Vec::new(),
                event_id: "$pinned:example.invalid".to_owned(),
                sender: Some("@fixture:example.invalid".to_owned()),
                sender_label: Some("Fixture User".to_owned()),
                body_preview: Some("Pinned fixture message".to_owned()),
                redacted: false,
                timestamp_ms: Some(1_800_000_000_000),
                state: koushi_state::PinnedEventState::Ready,
                thread_root_event_id: None,
            }],
            pin_operation: PinOperationState::Pending {
                request_id: 42,
                room_id: "!room:example.invalid".to_owned(),
                event_id: "$pinned:example.invalid".to_owned(),
                op: PinOp::Pin,
            },
        },
    );

    // room_notification_settings
    state.room_notification_settings.insert(
        "!room:example.invalid".to_owned(),
        RoomNotificationSettings::default(),
    );

    // Local notification delivery (#1427, #1460): one destination per sink kind, so the golden
    // pins every config, content mode, target kind, consent and outcome shape the frontend
    // mirrors. No value here is a credential: the store owns those, and the binding is an
    // identity plus an opaque revision.
    {
        use koushi_state::{
            NotificationDeliveryContent, NotificationDeliveryOutcomeState,
            NotificationDeliveryPresetState, NotificationDeliverySinkState,
            NotificationDeliveryTarget, NotificationSinkConfig, NotificationSinkSettings, SmtpTls,
        };
        let mut resend = NotificationSinkSettings {
            id: "resend".to_owned(),
            destination: "fixture@example.invalid".to_owned(),
            from_address: "koushi@example.invalid".to_owned(),
            sender_name: "Koushi".to_owned(),
            config: NotificationSinkConfig::Resend {
                endpoint: "https://api.resend.com/emails".to_owned(),
            },
            content: NotificationDeliveryContent::Prefix { graphemes: 80 },
            ..NotificationSinkSettings::default()
        };
        resend.secret_binding = Some(resend.credential_binding("0123abcd"));
        resend.content_consent = Some(resend.consent_for_current(1_700_000_000_000));
        resend.targets.watched = vec![
            NotificationDeliveryTarget::Room {
                room_id: "!room:example.invalid".to_owned(),
            },
            NotificationDeliveryTarget::Space {
                space_id: "!space:example.invalid".to_owned(),
            },
        ];
        let smtp = NotificationSinkSettings {
            id: "smtp".to_owned(),
            destination: "fixture@example.invalid".to_owned(),
            from_address: "fixture@qq.example.invalid".to_owned(),
            config: NotificationSinkConfig::Smtp {
                preset: Some("qq-mail".to_owned()),
                host: "smtp.qq.com".to_owned(),
                port: 465,
                tls: SmtpTls::Implicit,
                username: "fixture@qq.example.invalid".to_owned(),
            },
            direct_partner_label: koushi_state::NotificationDeliveryPartnerLabel::MatrixId,
            ..NotificationSinkSettings::default()
        };
        let mut wechat = NotificationSinkSettings {
            id: "wechat".to_owned(),
            config: NotificationSinkConfig::ServerChan {
                endpoint: "https://sctapi.ftqq.com".to_owned(),
            },
            content: NotificationDeliveryContent::Full,
            ..NotificationSinkSettings::default()
        };
        wechat.timing.dwell_secs = 120;
        wechat.timing.min_interval_secs = 1800;
        wechat.timing.only_when_unfocused = false;
        state.settings.values.delivery.sinks = vec![resend, smtp, wechat];
        state.notification_delivery.sinks = vec![
            NotificationDeliverySinkState {
                sink_id: "resend".to_owned(),
                secret_configured: true,
                last_outcome: Some(NotificationDeliveryOutcomeState::Accepted {
                    at_ms: 1_700_000_000_000,
                }),
                secret_retired: false,
            },
            NotificationDeliverySinkState {
                sink_id: "smtp".to_owned(),
                secret_configured: false,
                last_outcome: None,
                secret_retired: true,
            },
            NotificationDeliverySinkState {
                sink_id: "wechat".to_owned(),
                secret_configured: true,
                last_outcome: Some(NotificationDeliveryOutcomeState::RateLimited {
                    at_ms: 1_700_000_000_000,
                    retry_after_secs: Some(60),
                }),
                secret_retired: false,
            },
        ];
        state.notification_delivery.presets = vec![NotificationDeliveryPresetState {
            id: "qq-mail".to_owned(),
            label: "QQ Mail".to_owned(),
            host: "smtp.qq.com".to_owned(),
            port: 465,
            tls: SmtpTls::Implicit,
            username_is_full_address: true,
            secret_hint: "settings.notificationDeliverySecretHint.qqMail".to_owned(),
        }];
    }

    // account_notifications (#981) — loaded snapshot with a mixed category,
    // a pending email, and a UIA continuation.
    state.account_notifications = koushi_state::AccountNotificationsState {
        load: koushi_state::AccountNotificationsLoadState::Loaded,
        snapshot: Some(koushi_state::AccountNotificationsSnapshot {
            account_push_enabled: true,
            encrypted_event_push: false,
            categories: koushi_state::NotificationCategoryStates {
                direct_messages: koushi_state::NotificationCategoryState::On,
                group_messages: koushi_state::NotificationCategoryState::Mixed,
                mentions_and_replies: koushi_state::NotificationCategoryState::On,
                invites: koushi_state::NotificationCategoryState::Off,
            },
            email_management: koushi_state::NotificationEmailManagement::Available,
            emails: vec![koushi_state::NotificationEmailAddress {
                address: "fixture@example.invalid".to_owned(),
                notifications_active: true,
            }],
            unverified_email_pusher_count: 0,
            // #1427: one enabled rule and one another client turned off, so the
            // golden pins `enabled` as a server fact rather than a local flag.
            keywords: vec![
                koushi_state::NotificationKeywordRuleState {
                    rule_id: "org.matrix.desktop.notify.keyword.0123456789abcdef".to_owned(),
                    pattern: "fixture-keyword".to_owned(),
                    enabled: true,
                },
                koushi_state::NotificationKeywordRuleState {
                    rule_id: "org.matrix.desktop.notify.keyword.fedcba9876543210".to_owned(),
                    pattern: "fixture-disabled".to_owned(),
                    enabled: false,
                },
            ],
            server_email_delivery: koushi_state::ServerEmailDelivery::KnownUnavailable,
        }),
        pending_email: Some(koushi_state::PendingNotificationEmail {
            address: "pending@example.invalid".to_owned(),
            resend_count: 1,
        }),
        operation: koushi_state::AccountNotificationsOperationState::AwaitingUia {
            request_id: 81,
            flow_id: 81,
            operation: koushi_state::AccountNotificationsOperation::ConfirmEmail,
        },
    };

    // saved_messages (#60) — populated canonical newest-first bookmarks,
    // settled load, active mutation, and pending queue.
    state.saved_messages = koushi_state::SavedMessagesState {
        load: koushi_state::SavedMessagesLoadState::Loaded,
        items: vec![
            koushi_state::SavedMessageItem {
                room_id: "!room-a:example.invalid".to_owned(),
                event_id: "$saved-newer:example.invalid".to_owned(),
                ts: 1_760_000_120_000,
            },
            koushi_state::SavedMessageItem {
                room_id: "!room-b:example.invalid".to_owned(),
                event_id: "$saved-older:example.invalid".to_owned(),
                ts: 1_760_000_000_000,
            },
        ],
        operation: koushi_state::SavedMessagesOperationState::Working {
            request_id: 92,
            operation: koushi_state::SavedMessagesOperation::Save,
        },
        pending_mutations: vec![koushi_state::SavedMessagesPendingMutation {
            request_id: 92,
            operation: koushi_state::SavedMessagesOperation::Save,
        }],
    };

    // image_packs (#52) — populated account pack, per-room pack, cached thumbnail,
    // active operation, and pending queue.
    state.image_packs = koushi_state::ImagePacksState {
        load: koushi_state::ImagePacksLoadState::Loaded,
        account_pack: Some(koushi_state::ImagePack {
            scope: koushi_state::ImagePackScope::Account,
            pack: koushi_state::ImagePackInfo {
                display_name: Some("Fixture Personal Pack".to_owned()),
                avatar_url: Some("mxc://example.invalid/pack-avatar".to_owned()),
                attribution: Some("Fixture Attribution".to_owned()),
                usage: vec![
                    koushi_state::ImagePackUsage::Emoticon,
                    koushi_state::ImagePackUsage::Sticker,
                ],
            },
            images: BTreeMap::from([(
                "wave".to_owned(),
                koushi_state::ImagePackImage {
                    url: "mxc://example.invalid/wave".to_owned(),
                    body: Some("Friendly wave".to_owned()),
                    info: Some(koushi_state::ImagePackImageInfo {
                        mimetype: Some("image/png".to_owned()),
                        w: Some(128),
                        h: Some(128),
                        size: Some(2048),
                    }),
                    usage: vec![
                        koushi_state::ImagePackUsage::Emoticon,
                        koushi_state::ImagePackUsage::Sticker,
                    ],
                },
            )]),
        }),
        room_packs: BTreeMap::from([(
            "!room:example.invalid".to_owned(),
            vec![koushi_state::ImagePack {
                scope: koushi_state::ImagePackScope::Room {
                    room_id: "!room:example.invalid".to_owned(),
                    state_key: "fixture-pack".to_owned(),
                },
                pack: koushi_state::ImagePackInfo {
                    display_name: Some("Fixture Room Pack".to_owned()),
                    avatar_url: None,
                    attribution: None,
                    usage: vec![koushi_state::ImagePackUsage::Emoticon],
                },
                images: BTreeMap::from([(
                    "party".to_owned(),
                    koushi_state::ImagePackImage {
                        url: "mxc://example.invalid/party".to_owned(),
                        body: Some("Party icon".to_owned()),
                        info: None,
                        usage: Vec::new(),
                    },
                )]),
            }],
        )]),
        thumbnails: BTreeMap::from([(
            "mxc://example.invalid/wave".to_owned(),
            AvatarThumbnailState::Ready {
                source_ref: "image-pack/0123456789abcdef".to_owned(),
                width: Some(128),
                height: Some(128),
                mime_type: Some("image/png".to_owned()),
            },
        )]),
        operation: koushi_state::ImagePacksOperationState::Working {
            request_id: 95,
            operation: koushi_state::ImagePacksOperation::AddImage,
        },
        pending_mutations: vec![koushi_state::ImagePacksPendingMutation {
            request_id: 95,
            operation: koushi_state::ImagePacksOperation::AddImage,
        }],

        thumbnail_recency: Default::default(),
    };

    // gif_picker (#2202) — opt-in GIF picker state with configured key flag
    // (never the key value), one synthetic search result, and one cached
    // remote GIF ref.
    state.gif_picker = koushi_state::GifPickerState {
        api_key_configured: true,
        key_mutation: koushi_state::GifPickerKeyMutation::Idle,
        search: koushi_state::GifPickerSearchState::Ready {
            request_id: 96,
            query_kind: koushi_state::GifQueryKind::Search,
            results: vec![koushi_state::GifSearchResult {
                id: "fixture-gif-1".to_owned(),
                title: "Fixture Celebration".to_owned(),
                preview_url: "https://media.giphy.com/media/fixture123/200w.gif".to_owned(),
                media_url: "https://media.giphy.com/media/fixture123/giphy.gif".to_owned(),
                width: 320,
                height: 240,
                preview_width: 200,
                preview_height: 150,
            }],
            has_more: false,
            next_offset: 1,
        },
        media_cache: BTreeMap::from([(
            "https://media.giphy.com/media/fixture123/giphy.gif".to_owned(),
            koushi_state::GifRemoteMediaState::Ready {
                source_ref: "gif-remote/0123456789abcdef".to_owned(),
                width: Some(320),
                height: Some(240),
                byte_count: 4096,
            },
        )]),
        media_cache_recency: Default::default(),
    };

    // contact_security (#1024) — a verified contact who added an unconfirmed
    // device and has one device signature that does not validate.
    state.contact_security = koushi_state::ContactSecurityState {
        user_id: Some("@contact:example.invalid".to_owned()),
        load: koushi_state::ContactSecurityLoadState::Loaded { request_id: 91 },
        summary: Some(koushi_state::ContactSecuritySummary {
            devices: koushi_state::ContactDevicesStatus::SomeNotOwnerSigned,
            device_counts: koushi_state::ContactDeviceCounts {
                total: 3,
                owner_signed: 1,
                not_owner_signed: 2,
                owner_signature_invalid: 1,
                excluded_dehydrated: 1,
            },
            device_signatures: vec![
                koushi_state::ContactDeviceSignature::OwnerSigned,
                koushi_state::ContactDeviceSignature::NotOwnerSigned,
                koushi_state::ContactDeviceSignature::OwnerSignatureInvalid,
            ],
            identity: koushi_state::ContactIdentityVerification::ChangedAfterVerification,
            verification: koushi_state::ContactVerificationOffer::Offered {
                direct_chat: koushi_state::ContactVerificationDirectChat::New,
            },
        }),
        verification_busy: true,
    };

    // room_management — with settings snapshot
    state.room_management = RoomManagementState {
        history_keys: BTreeMap::from([(
            "!history:example.invalid".to_owned(),
            koushi_state::HistoryKeyRecoveryState {
                generation: 2,
                status: koushi_state::HistoryKeyRecoveryStatus::Requested {
                    recipients: 2,
                    responses: 1,
                    received_keys: 3,
                },
            },
        )]),
        selected_room_id: Some("!room:example.invalid".to_owned()),
        settings: Some(RoomSettingsSnapshot {
            room_id: "!room:example.invalid".to_owned(),
            name: Some("Fixture Room".to_owned()),
            topic: Some("Fixture room topic".to_owned()),
            avatar_url: Some("mxc://example.invalid/room-avatar".to_owned()),
            canonical_alias: None,
            alternate_aliases: Vec::new(),
            share_link: None,
            join_rule: RoomJoinRule::Invite,
            history_visibility: RoomHistoryVisibility::Shared,
            access: koushi_state::RoomAccessCondition::default(),
            permissions: RoomPermissionFacts {
                can_edit_settings: true,
                can_change_join_rule: true,
                can_change_topic: true,
                can_edit_roles: true,
                can_invite: true,
                can_kick: true,
                can_ban: true,
                can_unban: true,
            },
            members: vec![RoomMemberSummary {
                membership: koushi_state::RoomMemberMembership::Joined,
                user_id: "@fixture:example.invalid".to_owned(),
                display_name: Some("Fixture User".to_owned()),
                display_label: "Fixture User".to_owned(),
                original_display_label: "Fixture User".to_owned(),
                avatar_url: None,
                power_level: Some(100),
                role: RoomMemberRole::Administrator,
                role_options: Vec::new(),
                user_trust: None,
            }],
        }),
        draft: None,
        directory: koushi_state::RoomDirectoryVisibility::Loading,
        active_room_editor: None,
        active_create_session: None,
        operation: RoomManagementOperationState::Idle,
    };

    // mention_candidates — partial main and complete thread targets
    state.mention_candidates = koushi_state::MentionCandidatesState {
        targets: vec![
            koushi_state::MentionCandidatesTarget {
                room_id: "!room:example.invalid".to_owned(),
                generation: 7,
                request_id: 70,
                query: "fi".to_owned(),
                surface: koushi_state::MentionSurface::Main,
                completeness: koushi_state::MentionCandidatesCompleteness::Partial,
                candidates: vec![koushi_state::MentionCandidate {
                    user_id: "@fixture:example.invalid".to_owned(),
                    display_label: Some("Fixture User".to_owned()),
                    original_display_label: Some("Fixture User".to_owned()),
                    avatar: Some(koushi_state::AvatarImage {
                        mxc_uri: "mxc://example.invalid/mention-avatar".to_owned(),
                        thumbnail: koushi_state::AvatarThumbnailState::NotRequested,
                    }),
                    membership: koushi_state::MentionCandidateMembership::Invited,
                }],
                room_mention_allowed: koushi_state::RoomMentionPermission::Allowed,
                failure_kind: None,
            },
            koushi_state::MentionCandidatesTarget {
                room_id: "!room:example.invalid".to_owned(),
                generation: 8,
                request_id: 71,
                query: String::new(),
                surface: koushi_state::MentionSurface::Thread,
                completeness: koushi_state::MentionCandidatesCompleteness::Complete,
                candidates: vec![koushi_state::MentionCandidate {
                    user_id: "@unlabelled:example.invalid".to_owned(),
                    display_label: None,
                    original_display_label: None,
                    avatar: None,
                    membership: koushi_state::MentionCandidateMembership::Joined,
                }],
                room_mention_allowed: koushi_state::RoomMentionPermission::Denied,
                failure_kind: None,
            },
        ],
    };

    // activity — open with populated streams
    state.activity = ActivityState::Open {
        active_tab: ActivityTab::Recent,
        recent: ActivityStream {
            rows: vec![ActivityRow {
                kind: koushi_state::ActivityRowKind::Event,
                room_id: "!room:example.invalid".to_owned(),
                event_id: Some("$act:example.invalid".to_owned()),
                room_label: "Fixture Room".to_owned(),
                sender_label: Some("Fixture User".to_owned()),
                preview: Some("Activity preview".to_owned()),
                timestamp_ms: 500_000,
                unread: false,
                highlight: false,
                ..Default::default()
            }],
            next_batch: None,
            resolution: Default::default(),
        },
        unread: ActivityStream {
            rows: vec![ActivityRow::room_unread_placeholder(
                "!placeholder:example.invalid".to_owned(),
                "Placeholder Room".to_owned(),
                499_000,
                true,
            )],
            next_batch: None,
            resolution: Default::default(),
        },
        mark_read: ActivityMarkReadState::Idle,
    };

    // timeline — composer + media_downloads populated
    let mut composer = koushi_state::ComposerState::default();
    composer
        .accepted_submission_ids
        .push_back(koushi_state::SubmissionId::new("accepted-contract"));
    composer.document = koushi_state::ComposerDocument::new(vec![
        koushi_state::ComposerInline::Text {
            text: "Hello ".to_owned(),
        },
        koushi_state::ComposerInline::Mention {
            target: koushi_state::MentionTarget::User {
                user_id: "@fixture:example.invalid".to_owned(),
                display_label: "Fixture User".to_owned(),
            },
            display_label: "Fixture User".to_owned(),
        },
    ]);
    composer.draft = composer.document.plain_body();
    composer.draft_revision = koushi_state::ComposerDraftRevision::MAX;
    composer.last_accepted_clear_revision = koushi_state::ComposerDraftRevision::MAX;
    state.timeline = TimelinePaneState {
        room_id: Some("!room:example.invalid".to_owned()),
        is_subscribed: true,
        is_paginating_backwards: false,
        composer,
        submission_registry: koushi_state::ComposerSubmissionRegistry {
            accepted_submission_ids: [koushi_state::SubmissionId::new("global-accepted")]
                .into_iter()
                .collect(),
            queued_submission_ids: Default::default(),
            settled_submission_ids: [koushi_state::SubmissionId::new("global-settled")]
                .into_iter()
                .collect(),
            active_submissions: Default::default(),
        },
        scheduled_send_capability: Default::default(),
        scheduled_sends: Vec::new(),
        staged_uploads: Vec::new(),
        media_gallery: Vec::new(),
        media_gallery_pagination: koushi_state::MediaGalleryPagination::ReachedStart,
        display_media: BTreeMap::from([(
            "$image:example.invalid:7".to_owned(),
            TimelineMediaDownloadState::Ready {
                source_ref: "download/1234567890123456/6543210987654321/800x600".to_owned(),
                width: Some(800),
                height: Some(600),
                mime_type: Some("image/jpeg".to_owned()),
            },
        )]),
        media_downloads: {
            let mut m = BTreeMap::new();
            m.insert(
                "$media:example.invalid".to_owned(),
                TimelineMediaDownloadState::Pending {
                    progress: Some(MediaTransferProgress {
                        current: 10,
                        total: 100,
                    }),
                },
            );
            m
        },
        reply_quote_thumbnails: {
            let mut m = BTreeMap::new();
            m.insert(
                "$quoted-picture:example.invalid".to_owned(),
                TimelineMediaDownloadState::Ready {
                    source_ref: "download/1234567890123456/6543210987654321/480x360".to_owned(),
                    width: Some(480),
                    height: Some(360),
                    mime_type: Some("image/jpeg".to_owned()),
                },
            );
            m
        },
        continuity: koushi_state::TimelineContinuityState::FailedIncomplete {
            generation: 7,
            gap_count: 2,
            batches_processed: 3,
            failure_kind: koushi_state::TimelineGapRepairFailureKind::Sdk,
        },
    };
    // #1160: a populated, explicitly opened Space-scoped scheduled-sends list
    // with one thread reply and one plain room reservation.
    state.scheduled_sends = koushi_state::ScheduledSendStore {
        capability: koushi_state::ScheduledSendCapability::ServerDelayedEvents,
        items: [
            (
                "sched-contract-room".to_owned(),
                koushi_state::ScheduledSendItem {
                    scheduled_id: "sched-contract-room".to_owned(),
                    room_id: "!low-priority-room:example.invalid".to_owned(),
                    thread_root_event_id: None,
                    body: "Scheduled room body".to_owned(),
                    document: None,
                    send_at_ms: 1_800_000_000_000,
                    handle: koushi_state::ScheduledSendHandle::Local,
                    is_dispatching: false,
                },
            ),
            (
                "sched-contract-thread".to_owned(),
                koushi_state::ScheduledSendItem {
                    scheduled_id: "sched-contract-thread".to_owned(),
                    room_id: "!room:example.invalid".to_owned(),
                    thread_root_event_id: Some("$scheduled-thread-root:example.invalid".to_owned()),
                    body: "Scheduled thread reply body".to_owned(),
                    document: None,
                    send_at_ms: 1_900_000_000_000,
                    handle: koushi_state::ScheduledSendHandle::Server {
                        delay_id: "delay-contract".to_owned(),
                    },
                    is_dispatching: false,
                },
            ),
        ]
        .into_iter()
        .collect(),
    };
    state.scheduled_sends_list = koushi_state::ScheduledSendsListState::Open {
        scope: koushi_state::ScheduledSendsScope::Space {
            space_id: "!space:example.invalid".to_owned(),
        },
        capability: koushi_state::ScheduledSendCapability::ServerDelayedEvents,
        items: state.scheduled_sends.items.values().cloned().collect(),
    };
    state.thread = koushi_state::ThreadPaneState::Open {
        room_id: "!room:example.invalid".to_owned(),
        root_event_id: "$thread-root:example.invalid".to_owned(),
        intent: koushi_state::ThreadOpenIntent::NewThreadDraft,
        is_subscribed: true,
        composer: koushi_state::ComposerState {
            draft: "Thread @room".to_owned(),
            document: koushi_state::ComposerDocument::new(vec![
                koushi_state::ComposerInline::Text {
                    text: "Thread ".to_owned(),
                },
                koushi_state::ComposerInline::Mention {
                    target: koushi_state::MentionTarget::RoomMention {
                        display_label: "room".to_owned(),
                    },
                    display_label: "room".to_owned(),
                },
            ]),
            draft_revision: koushi_state::ComposerDraftRevision::MAX,
            last_accepted_clear_revision: koushi_state::ComposerDraftRevision::MAX,
            ..koushi_state::ComposerState::default()
        },
        staged_uploads: Vec::new(),
    };

    // live_signals — one room entry
    state.live_signals = LiveSignalsState {
        rooms: {
            let mut m = BTreeMap::new();
            m.insert(
                "!room:example.invalid".to_owned(),
                RoomLiveSignals {
                    receipts_by_event: BTreeMap::new(),
                    focused_receipts_by_event: BTreeMap::from([(
                        "$target:example.invalid".to_owned(),
                        BTreeMap::from([(
                            "$focused-reply:example.invalid".to_owned(),
                            koushi_state::LiveEventReceiptSummary {
                                readers: vec![koushi_state::LiveReadReceipt {
                                    user_id: "@focused-reader:example.invalid".to_owned(),
                                    display_name: Some("Focused Reader".to_owned()),
                                    original_display_label: "Focused Reader".to_owned(),
                                    avatar: None,
                                    timestamp_ms: Some(7),
                                }],
                                total_count: 1,
                                overflow_count: 0,
                            },
                        )]),
                    )]),
                    thread_receipts_by_event: BTreeMap::from([(
                        "$root:example.invalid".to_owned(),
                        BTreeMap::from([(
                            "$thread-reply:example.invalid".to_owned(),
                            koushi_state::LiveEventReceiptSummary {
                                readers: vec![koushi_state::LiveReadReceipt {
                                    user_id: "@thread-reader:example.invalid".to_owned(),
                                    display_name: Some("Thread Reader".to_owned()),
                                    original_display_label: "Thread Reader".to_owned(),
                                    avatar: None,
                                    timestamp_ms: Some(9),
                                }],
                                total_count: 1,
                                overflow_count: 0,
                            },
                        )]),
                    )]),
                    fully_read_event_id: Some("$read:example.invalid".to_owned()),
                    typing_user_ids: vec!["@other:example.invalid".to_owned()],
                    typing_users: vec![koushi_state::LiveTypingUser {
                        user_id: "@other:example.invalid".to_owned(),
                        display_label: Some("Other Person".to_owned()),
                    }],
                },
            );
            m.into()
        },
        presence: {
            let mut m = BTreeMap::new();
            m.insert(
                "@fixture:example.invalid".to_owned(),
                koushi_state::PresenceKind::Online,
            );
            m.into()
        },
    };

    // e2ee_trust — non-default fields
    state.e2ee_trust = E2eeTrustState {
        verification: VerificationFlowState::Idle,
        cross_signing: CrossSigningStatus::Trusted,
        key_backup: KeyBackupStatus::Enabled {
            version: "v1".to_owned(),
        },
        identity_reset: IdentityResetState::Idle,
        key_management: E2eeKeyManagementState::default(),
        devices: vec![koushi_state::DeviceTrustSummary {
            user_id: "@fixture:example.invalid".to_owned(),
            device_id: "FIXTUREOTHER".to_owned(),
            trust_level: koushi_state::DeviceTrustLevel::Unverified,
            display_name: Some("Fixture laptop".to_owned()),
            last_seen_ts: Some(1_700_000_000_000),
            is_current: false,
        }],
        unverified_own_sessions_alert: Some(koushi_state::UnverifiedOwnSessionsAlert {
            total_sessions: 2,
            unverified_sessions: 1,
        }),
        key_upload: koushi_state::KeyUploadHealth::DuplicateOneTimeKey,
    };

    // local_encryption
    state.local_encryption = LocalEncryptionState::Healthy;

    // native_attention — non-default capabilities
    state.native_attention = NativeAttentionState {
        summary: NativeAttentionSummary {
            unread_count: 5,
            highlight_count: 2,
            badge_count: 5,
            alert_id: Some(1),
            alert_room: Some(7),
            candidate: Some(NativeAttentionCandidate {
                room_display_name: "Fixture Room".to_owned(),
                kind: RoomAttentionKind::Message,
                unread_count: 1,
                highlight_count: 1,
            }),
            capabilities: NativeAttentionCapabilities {
                notifications: NativeAttentionCapability::Available,
                badge: NativeAttentionCapability::Available,
                overlay_icon: NativeAttentionCapability::Unavailable,
                sound: NativeAttentionCapability::Available,
                tray: NativeAttentionCapability::Unknown,
                activation: NativeAttentionCapability::Available,
            },
        },
        dispatch: NativeAttentionDispatchState::Idle,
        // The dedicated desktop notification payload never crosses the webview
        // DTO; see the assertions in the golden test below.
        notification: Some(koushi_state::NativeNotificationPayload {
            title: "Mention in Fixture Room".to_owned(),
            body: "Alice: private fixture body".to_owned(),
            sender_avatar: Some("avatar/0123456789abcdef".to_owned()),
            target: koushi_state::NativeNotificationTarget {
                room_id: "!room:example.invalid".to_owned(),
                event_id: Some("$fixture:example.invalid".to_owned()),
                thread_root_event_id: None,
            },
        }),
    };

    // directory — Results with one entry + Joining join state
    state.directory = DirectoryState {
        query: DirectoryQueryState::Results {
            request_id: 7,
            query: DirectoryQuery {
                term: Some("fixture".to_owned()),
                server_name: None,
                limit: Some(20),
                since: None,
            },
            rooms: vec![DirectoryRoomSummary {
                room_id: "!dir:example.invalid".to_owned(),
                canonical_alias: Some("#fixture:example.invalid".to_owned()),
                room_type: Some("m.space".to_owned()),
                name: "Fixture Public Room".to_owned(),
                topic: Some("Fixture topic".to_owned()),
                avatar_url: None,
                joined_members: 42,
                world_readable: true,
                guest_can_join: false,
            }],
            next_batch: None,
        },
        // Ready, so the golden pins the whole preview payload rather than
        // a variant that carries none of its fields.
        preview: DirectoryPreviewState::Ready {
            request_id: 9,
            room_id_or_alias: "!fixture-preview:example.invalid".to_owned(),
            via_servers: vec!["preview.example.invalid".to_owned()],
            room: DirectoryRoomPreview {
                room_id: "!fixture-preview:example.invalid".to_owned(),
                canonical_alias: Some("#fixture-preview:example.invalid".to_owned()),
                room_type: Some("m.space".to_owned()),
                name: "Fixture Previewed Space".to_owned(),
                topic: Some("Fixture preview topic".to_owned()),
                joined_members: 12,
                joinability: DirectoryPreviewJoinability::Restricted,
                membership: DirectoryPreviewMembership::Invited,
            },
        },
        join: DirectoryJoinState::Joining {
            request_id: 8,
            room_id_or_alias: "#fixture:example.invalid".to_owned(),
            // Two servers so the golden covers the list shape, not just
            // an empty array that any scalar field would also satisfy.
            via_servers: vec![
                "first.example.invalid".to_owned(),
                "second.example.invalid".to_owned(),
            ],
        },
    };

    // focused_context — Open referencing a synthetic event
    state.focused_context = FocusedContextState::Open {
        room_id: "!room:example.invalid".to_owned(),
        event_id: "$focused:example.invalid".to_owned(),
        is_subscribed: true,
    };

    // search — Results with one entry
    state.search = SearchState::Results {
        request_id: 9,
        query: "fixture query".to_owned(),
        scope: SearchScope::AllRooms,
        results: vec![SearchResult {
            room_id: "!room:example.invalid".to_owned(),
            event_id: "$search:example.invalid".to_owned(),
            context_label: Some("Fixture Space · Fixture Room".to_owned()),
            sender: "@fixture:example.invalid".to_owned(),
            timestamp_ms: 600_000,
            score_millis: 950,
            snippet: "Fixture search snippet".to_owned(),
            snippet_formulas: Vec::new(),
            match_field: SearchMatchField::MessageBody,
            highlights: vec![TextRange {
                start_utf16: 8,
                end_utf16: 14,
            }],
            match_kind: SearchMatchKind::Exact,
        }],
    };

    // history_export — a Space export in flight with one room per phase kind
    state.history_export = koushi_state::HistoryExportState::Running {
        request_id: 12,
        scope: koushi_state::HistoryExportScope::Space {
            space_id: "!space:example.invalid".to_owned(),
        },
        range: koushi_state::HistoryExportRange::Period {
            start_ms: 1_700_000_000_000,
            end_exclusive_ms: 1_700_086_400_000,
            time_zone: "Asia/Tokyo".to_owned(),
        },
        rooms: vec![
            koushi_state::HistoryExportRoom {
                room_id: "!room:example.invalid".to_owned(),
                display_name: "Room".to_owned(),
                phase: koushi_state::HistoryExportRoomPhase::Attachments,
                counts: koushi_state::HistoryExportRoomCounts {
                    fetched_events: 250,
                    exported_events: 180,
                    undecryptable_events: 2,
                    attachments_total: 12,
                    attachments_done: 5,
                    attachments_failed: 1,
                },
                skip_reason: None,
                failure_kind: None,
            },
            koushi_state::HistoryExportRoom {
                room_id: "!unjoined:example.invalid".to_owned(),
                display_name: "Unjoined".to_owned(),
                phase: koushi_state::HistoryExportRoomPhase::Skipped,
                counts: koushi_state::HistoryExportRoomCounts::default(),
                skip_reason: Some(koushi_state::HistoryExportRoomSkipReason::NotJoined),
                failure_kind: None,
            },
            koushi_state::HistoryExportRoom {
                room_id: "!failed:example.invalid".to_owned(),
                display_name: "Failed".to_owned(),
                phase: koushi_state::HistoryExportRoomPhase::Failed,
                counts: koushi_state::HistoryExportRoomCounts::default(),
                skip_reason: None,
                failure_kind: Some(koushi_state::HistoryExportRoomFailureKind::Network),
            },
        ],
        stop_requested: false,
    };

    // files_view — Open with one attachment entry
    state.files_view = FilesViewState::Open {
        request_id: 10,
        scope: AttachmentScope::Room {
            room_id: "!room:example.invalid".to_owned(),
        },
        filter: AttachmentFilter {
            kinds: vec![AttachmentKind::Image],
            filename_query: None,
        },
        sort: AttachmentSort::NewestFirst,
        items: vec![AttachmentResult {
            event_id: "$attach:example.invalid".to_owned(),
            filename: "fixture.png".to_owned(),
            kind: AttachmentKind::Image,
            mimetype: Some("image/png".to_owned()),
            room_id: "!room:example.invalid".to_owned(),
            sender: "@fixture:example.invalid".to_owned(),
            sender_label: Some("Fixture User".to_owned()),
            size: Some(1024),
            source_mxc: "mxc://example.invalid/attach".to_owned(),
            thumbnail_mxc: None,
            timestamp_ms: 700_000,
            thread_root: None,
            encrypted: false,
            encryption_version: None,
            width: Some(128),
            height: Some(128),
            is_edited: false,
        }],
        selected_event_id: Some("$attach:example.invalid".to_owned()),
    };

    // threads_list — Open with one thread row
    state.threads_list = ThreadsListState::Open {
        room_id: "!room:example.invalid".to_owned(),
        request_id: 11,
        items: vec![ThreadsListItem {
            root_preview_formulas: Vec::new(),
            latest_preview_formulas: Vec::new(),
            room_id: "!room:example.invalid".to_owned(),
            root_event_id: "$thread-root:example.invalid".to_owned(),
            root_sender: "@fixture:example.invalid".to_owned(),
            root_sender_label: Some("Fixture User".to_owned()),
            root_body_preview: Some("Thread root preview".to_owned()),
            root_timestamp_ms: Some(800_000),
            latest_event_id: Some("$thread-reply:example.invalid".to_owned()),
            latest_sender: Some("@other:example.invalid".to_owned()),
            latest_sender_label: Some("Other Fixture".to_owned()),
            latest_body_preview: Some("Latest reply preview".to_owned()),
            latest_timestamp_ms: Some(810_000),
            reply_count: 3,
            unread_count: 0,
        }],
        is_paginating: false,
        end_reached: false,
    };

    // thread_attention — Tracking with non-zero counts
    state.thread_attention = ThreadAttentionState::Tracking {
        room_id: "!room:example.invalid".to_owned(),
        root_event_id: "$thread-root:example.invalid".to_owned(),
        notification_count: 4,
        highlight_count: 1,
        live_event_marker_count: 2,
    };

    // basic_operation — non-default (creating room)
    state.basic_operation = BasicOperationState::CreatingRoom {
        request_id: 1,
        name: "Fixture New Room".to_owned(),
    };
    // #1006: an advisory address check that found the address in use and
    // offers an unchecked alternative.
    state.room_address_availability = koushi_state::RoomAddressAvailabilityState::Checked {
        request_id: 3,
        full_alias: "#fixture-room:example.invalid".to_owned(),
        availability: koushi_state::RoomAddressAvailability::InUse,
        suggestion: Some(koushi_state::RoomAddressSuggestion {
            localpart: "fixture-room-2".to_owned(),
            full_alias: "#fixture-room-2:example.invalid".to_owned(),
        }),
    };
    // #1007: a failed Space link makes the sidebar's add-rooms projection
    // carry a `failed` row beside the `available`/`added` ones.
    state.space_child_links.entries = vec![koushi_state::SpaceChildLinkResult {
        request_id: 2,
        space_id: "!space:example.invalid".to_owned(),
        // Joined, not a DM, and not a parent-side child of the Space.
        child_room_id: "!redacted-room:example.invalid".to_owned(),
        outcome: koushi_state::SpaceChildLinkOutcome::Failed {
            reason: koushi_state::OperationFailureKind::Network,
        },
    }];

    // Serialize
    let sidebar = koushi_state::compose_sidebar_for_state(&state);
    assert!(
        sidebar
            .space_add_rooms
            .as_ref()
            .is_some_and(|model| model.candidates.iter().any(|candidate| matches!(
                candidate.status,
                koushi_state::SpaceAddRoomStatus::Failed { .. }
            ))),
        "the golden must exercise a populated Space add-rooms projection"
    );
    let value = serde_json::to_value(FrontendDesktopSnapshot {
        account_tab_id: None,
        state_generation: None,
        state: super::frontend_app_state_for_platform(state, koushi_state::DisplayPlatform::Linux),
        sidebar,
        timeline: Vec::new(),
        thread: None,
    })
    .expect("maximally-populated state should serialize to JSON");
    assert_eq!(
        value["state"]["domain"]["e2ee_trust"]["key_upload"], "duplicateOneTimeKey",
        "the device key-upload health must cross the Tauri DTO"
    );
    assert_eq!(
        value["state"]["domain"]["current_session_status"]["status"], "ready",
        "the complete Rust-owned current-session status must cross the Tauri DTO"
    );

    // Run-time path: `env!` would bake the absolute checkout path into dep-info (#1937).
    let manifest_dir =
        std::env::var_os("CARGO_MANIFEST_DIR").expect("cargo test sets CARGO_MANIFEST_DIR");
    let golden_path =
        std::path::Path::new(&manifest_dir).join("tests/golden/frontend_app_state.json");

    if std::env::var("UPDATE_GOLDEN").as_deref() == Ok("1") {
        let pretty = serde_json::to_string_pretty(&value).expect("should format golden JSON");
        std::fs::create_dir_all(golden_path.parent().unwrap())
            .expect("golden directory should be creatable");
        std::fs::write(&golden_path, pretty).expect("golden artifact should be writable");
        return;
    }

    let golden_bytes = std::fs::read(&golden_path).unwrap_or_else(|_| {
        panic!(
            "golden artifact not found at {}. \
                Run with UPDATE_GOLDEN=1 to generate it.",
            golden_path.display()
        )
    });
    let golden: serde_json::Value =
        serde_json::from_slice(&golden_bytes).expect("golden artifact must be valid JSON");

    assert_eq!(
        value, golden,
        "FrontendAppState wire shape changed — if intentional, regenerate with UPDATE_GOLDEN=1"
    );
    // The desktop notification payload (message preview + navigation target)
    // is Rust-adapter-only and must never cross the webview DTO.
    assert!(
        !golden.to_string().contains("private fixture body"),
        "notification preview text must not reach the webview"
    );
    assert!(
        value["state"]["domain"]["native_attention"]
            .get("notification")
            .is_none(),
        "the webview attention surface must not carry a notification payload"
    );
}

#[test]
fn state_update_envelope_serializes_the_v1_delta_and_snapshot_shapes() {
    use super::{FrontendStateUpdateEnvelope, StateUpdateSnapshotReason};
    use koushi_protocol::state_update::VersionedAppStateSnapshot;

    let delta = FrontendStateUpdateEnvelope::delta(FrontendDesktopSnapshotDelta {
        generation: 7,
        changed: Default::default(),
    });
    assert_eq!(
        serde_json::to_value(delta).expect("delta envelope should serialize"),
        json!({
            "protocol_version": 1,
            "kind": "delta",
            "generation": 7,
            "changed": {}
        })
    );

    let snapshot = FrontendStateUpdateEnvelope::snapshot(
        VersionedAppStateSnapshot {
            generation: 11,
            state: AppState::default(),
        },
        StateUpdateSnapshotReason::Gap,
    );
    let value = serde_json::to_value(snapshot).expect("snapshot envelope should serialize");
    assert_eq!(value["protocol_version"], json!(1));
    assert_eq!(value["kind"], json!("snapshot"));
    assert_eq!(value["generation"], json!(11));
    assert_eq!(value["reason"], json!("gap"));
    assert_eq!(value["snapshot"]["state_generation"], json!(11));
}

#[test]
fn command_admission_serializes_as_v1_camel_case_dto() {
    let value = serde_json::to_value(FrontendCommandAdmission {
        protocol_version: 1,
        admitted_generation: 42,
        request_id: None,
    })
    .expect("command admission should serialize");

    assert_eq!(
        value,
        json!({
            "protocolVersion": 1,
            "admittedGeneration": 42,
        })
    );
}

#[test]
fn scheduled_send_admission_carries_its_request_id() {
    let request_id = koushi_protocol::RequestId {
        connection_id: koushi_protocol::RuntimeConnectionId(7),
        sequence: 11,
    };
    let admission = FrontendCommandAdmission {
        protocol_version: 1,
        admitted_generation: 42,
        request_id: None,
    }
    .with_request_id(request_id);
    let value = serde_json::to_value(admission).expect("admission should serialize");
    assert_eq!(
        value,
        json!({
            "protocolVersion": 1,
            "admittedGeneration": 42,
            "requestId": {"connection_id": 7, "sequence": 11},
        })
    );
}

#[test]
fn create_room_settlement_carries_the_space_link_failure_in_camel_case() {
    let value = serde_json::to_value(FrontendCreateRoomSettlement {
        settlement: FrontendCommandSettlement {
            protocol_version: 1,
            published_generation: 44,
        },
        space_link_failure: Some(koushi_state::OperationFailureKind::Forbidden),
    })
    .expect("create-room settlement should serialize");
    assert_eq!(
        value,
        serde_json::json!({
            "protocolVersion": 1,
            "publishedGeneration": 44,
            "spaceLinkFailure": "forbidden"
        })
    );
}

#[test]
fn command_settlement_serializes_as_v1_camel_case_dto() {
    let value = serde_json::to_value(FrontendCommandSettlement {
        protocol_version: 1,
        published_generation: 43,
    })
    .expect("command settlement should serialize");

    assert_eq!(
        value,
        json!({
            "protocolVersion": 1,
            "publishedGeneration": 43,
        })
    );
}

/// #1160: a full snapshot always carries the scheduled-sends panel slice; the
/// closed projection is explicit rather than an absent field, so the renderer
/// can tell "panel closed" from "this build is older than the slice".
#[test]
fn scheduled_sends_list_full_snapshot_is_explicitly_closed() {
    let value = serde_json::to_value(super::frontend_app_state_for_platform(
        AppState::default(),
        koushi_state::DisplayPlatform::Linux,
    ))
    .expect("default app state should serialize");

    assert_eq!(
        value["ui"]["scheduled_sends_list"],
        json!({ "kind": "closed" })
    );
}

#[test]
fn unrelated_delta_omits_image_packs_slice_and_changed_delta_includes_it() {
    let previous = booted_app_state();
    let mut unrelated = previous.clone();
    unrelated.navigation.active_room_id = Some("!room:example.invalid".to_owned());
    let unrelated_delta = koushi_core::build_state_delta(1, &previous, &unrelated)
        .expect("navigation change produces a delta");
    let unrelated_json = serde_json::to_value(FrontendDesktopSnapshotDelta::from(unrelated_delta))
        .expect("delta serializes");
    assert!(
        unrelated_json["changed"]["state"]["domain"]
            .get("image_packs")
            .is_none(),
        "unrelated delta must omit image_packs"
    );

    let mut changed = previous.clone();
    changed.image_packs.load = koushi_state::ImagePacksLoadState::Loaded;
    let changed_delta = koushi_core::build_state_delta(2, &previous, &changed)
        .expect("image_packs change produces a delta");
    let changed_json = serde_json::to_value(FrontendDesktopSnapshotDelta::from(changed_delta))
        .expect("delta serializes");
    assert_eq!(
        changed_json["changed"]["state"]["domain"]["image_packs"]["load"]["kind"],
        json!("loaded")
    );
}

#[test]
fn image_packs_failure_kinds_and_resolved_custom_emoji_match_wire_contract() {
    for (kind, expected) in [
        (
            koushi_state::ImagePacksFailureKind::SessionRequired,
            "sessionRequired",
        ),
        (
            koushi_state::ImagePacksFailureKind::InvalidRoomId,
            "invalidRoomId",
        ),
        (
            koushi_state::ImagePacksFailureKind::InvalidShortcode,
            "invalidShortcode",
        ),
        (
            koushi_state::ImagePacksFailureKind::InvalidMxcUri,
            "invalidMxcUri",
        ),
        (
            koushi_state::ImagePacksFailureKind::InvalidImportJson,
            "invalidImportJson",
        ),
        (
            koushi_state::ImagePacksFailureKind::PackNotFound,
            "packNotFound",
        ),
        (
            koushi_state::ImagePacksFailureKind::PackAlreadyExists,
            "packAlreadyExists",
        ),
        (
            koushi_state::ImagePacksFailureKind::ImageNotFound,
            "imageNotFound",
        ),
        (
            koushi_state::ImagePacksFailureKind::ShortcodeAlreadyExists,
            "shortcodeAlreadyExists",
        ),
        (
            koushi_state::ImagePacksFailureKind::InvalidImage,
            "invalidImage",
        ),
        (koushi_state::ImagePacksFailureKind::Forbidden, "forbidden"),
        (koushi_state::ImagePacksFailureKind::Network, "network"),
        (koushi_state::ImagePacksFailureKind::Server, "server"),
        (koushi_state::ImagePacksFailureKind::Sdk, "sdk"),
    ] {
        let mut state = booted_app_state();
        state.image_packs.operation = koushi_state::ImagePacksOperationState::Failed {
            request_id: 7,
            operation: koushi_state::ImagePacksOperation::ImportPack,
            failure_kind: kind,
        };
        let dto = FrontendImagePacksState::from(state.image_packs);
        let value = serde_json::to_value(dto).expect("dto serializes");
        assert_eq!(value["operation"]["failure_kind"], json!(expected));
    }

    let resolved = koushi_state::ResolvedCustomEmoji {
        shortcode: "wave".to_owned(),
        url: "mxc://example.invalid/wave".to_owned(),
        body: "Wave".to_owned(),
        info: None,
        pack_scope: koushi_state::ImagePackScope::Account,
    };
    let resolved_json = serde_json::to_value(&resolved).expect("resolved custom emoji serializes");
    assert_eq!(
        resolved_json,
        json!({
            "shortcode": "wave",
            "url": "mxc://example.invalid/wave",
            "body": "Wave",
            "pack_scope": { "kind": "account" }
        })
    );
}

#[test]
fn unrelated_delta_omits_gif_picker_slice_and_changed_delta_includes_it() {
    let previous = booted_app_state();
    let mut unrelated = previous.clone();
    unrelated.navigation.active_room_id = Some("!room:example.invalid".to_owned());
    let unrelated_delta = koushi_core::build_state_delta(1, &previous, &unrelated)
        .expect("navigation change produces a delta");
    let unrelated_json = serde_json::to_value(FrontendDesktopSnapshotDelta::from(unrelated_delta))
        .expect("delta serializes");
    assert!(
        unrelated_json["changed"]["state"]["domain"]
            .get("gif_picker")
            .is_none(),
        "unrelated delta must omit gif_picker"
    );

    let mut changed = previous.clone();
    changed.gif_picker.api_key_configured = true;
    let changed_delta = koushi_core::build_state_delta(2, &previous, &changed)
        .expect("gif_picker change produces a delta");
    let changed_json = serde_json::to_value(FrontendDesktopSnapshotDelta::from(changed_delta))
        .expect("delta serializes");
    assert_eq!(
        changed_json["changed"]["state"]["domain"]["gif_picker"]["api_key_configured"],
        json!(true)
    );
}
