//! Headless tests guarding Area 8 of the GPUI message-catalogue audit (#2664):
//! tombstone replacement-room link, thread-root-not-visible error, sender
//! presence dots, read-up-to-here divider, pinned-count banner, media-viewer
//! action menu (`Remove`), key-request toast, locked-send "Waiting to send"
//! state, default `Koushi_Image` save filename, timeline media-details popover,
//! encrypted badge on room files, `directory.failureTooLarge`, attachment
//! filename search match label, and scheduled-send persistence failure warning.

extern crate gpui_kit as gpui;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{
    AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, Role, SharedString,
    Styled as _, TestAppContext, VisualTestContext, Window, base::test_support::texts,
    component::Root, div, point, px, size,
};
use koushi_gpui_bridge::{
    Bridge, BridgeMsg,
    protocol::{
        AccountKey, CoreFailure, RequestId, RuntimeConnectionId, TimelineEvent, TimelineGeneration,
        TimelineItem, TimelineItemId, TimelineKey, TimelineKind, TimelineNavigationSnapshot,
        TimelineReadStateSync, TimelineSendFailureReason, TimelineSendState,
        TimelineUnreadPosition,
    },
    state::{
        AppError, AppState, AttachmentFilter, AttachmentKind, AttachmentResult, AttachmentScope,
        AttachmentSort, DirectoryQuery, DirectoryQueryState, FilesViewState, LocaleSettings,
        OperationFailureKind, PresenceKind, RoomSummary, SearchMatchField, SearchMatchKind,
        SearchResult, SearchScope, SearchState, SecureBackupGateState, SessionInfo, SessionState,
        ThreadOpenIntent, ThreadPaneState, TimelineMediaGalleryItem,
    },
};
use koushi_gpui_client::{
    app::{KoushiApp, thread_failure_text},
    composer::{Composer, SCHEDULED_SEND_PERSISTENCE_FAILED_CODE},
    explore::{Explore, failure_text as directory_failure_text},
    i18n::{self, t, tf, tf_in},
    image_viewer::{Picture, Viewer},
    media::{MediaCache, default_save_filename},
    panels::files::FilesPanel,
    search::{SearchDialog, match_field_label},
    store::Store,
    timeline_view::{TimelineView, effective_read_marker_index},
};

static LOCALE_LOCK: Mutex<()> = Mutex::new(());

const LOCALES: &[&str] = &["en", "ja", "ko", "zh-Hans", "zh-Hant"];
const ROOM_ID: &str = "!room:example.invalid";
const ME: &str = "@me:example.invalid";

struct Frame<V: Render + 'static>(Entity<V>, f32, f32);

impl<V: Render + 'static> Render for Frame<V> {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .w(px(self.1))
            .h(px(self.2))
            .flex()
            .child(self.0.clone())
    }
}

fn room_summary(room_id: &str, name: &str) -> RoomSummary {
    serde_json::from_value(serde_json::json!({
        "room_id": room_id,
        "display_name": name,
        "display_label": name,
        "is_dm": false,
        "unread_count": 0,
        "notification_count": 0,
        "highlight_count": 0,
        "parent_space_ids": [],
        "recency_stamp": 1_700_000_000_000u64,
    }))
    .unwrap()
}

fn set_lang(lang: &str) {
    let settings = LocaleSettings {
        language_tag: Some(lang.to_owned()),
        ..Default::default()
    };
    let _ = i18n::set_locale(&settings);
}

fn settle(cx: &mut VisualTestContext) {
    for _ in 0..4 {
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.refresh();
            window.draw(cx).clear(cx);
        });
    }
}

fn painted(cx: &mut VisualTestContext) -> Vec<String> {
    cx.update(|window, _| {
        texts(window)
            .iter()
            .map(|line| line.text().to_string())
            .collect()
    })
}

fn contains_text(shown: &[String], expected: &str) -> bool {
    shown.iter().any(|line| line.contains(expected))
}

fn start_bridge(tag: &str) -> (Bridge, futures::channel::mpsc::UnboundedReceiver<BridgeMsg>) {
    let dir = std::env::temp_dir().join(format!("koushi-gpui-area8-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    Bridge::start(dir).unwrap()
}

fn ready_session_state(locked: bool) -> AppState {
    let info = SessionInfo {
        homeserver: "https://example.invalid".into(),
        user_id: ME.into(),
        device_id: "DEV1".into(),
        authentication_method: Default::default(),
    };
    let mut state = AppState::default();
    state.session = if locked {
        SessionState::Locked(info)
    } else {
        SessionState::Ready(info)
    };
    if !locked {
        state.secure_backup_gate = SecureBackupGateState::Ready;
    }
    state
}

fn room_key() -> TimelineKey {
    TimelineKey::room(AccountKey(ME.into()), ROOM_ID)
}

fn initial_items_event(key: &TimelineKey, items: Vec<TimelineItem>) -> BridgeMsg {
    BridgeMsg::Timeline(TimelineEvent::InitialItems {
        request_id: None,
        cause_request_id: None,
        key: key.clone(),
        actor_generation: 1,
        generation: TimelineGeneration(1),
        items,
    })
}

fn nav_event(
    key: &TimelineKey,
    read_marker_display_event_id: Option<&str>,
    first_unread_display_event_id: Option<&str>,
) -> BridgeMsg {
    BridgeMsg::Timeline(TimelineEvent::NavigationUpdated {
        key: key.clone(),
        snapshot: Box::new(TimelineNavigationSnapshot {
            display_window: None,
            pending_send_transactions: Vec::new(),
            read_marker_event_id: read_marker_display_event_id.map(str::to_owned),
            read_marker_display_event_id: read_marker_display_event_id.map(str::to_owned),
            first_unread_event_id: first_unread_display_event_id.map(str::to_owned),
            first_unread_display_event_id: first_unread_display_event_id.map(str::to_owned),
            unread_event_count: 0,
            unread_position: TimelineUnreadPosition::None,
            newer_event_count: 0,
            can_jump_to_bottom: true,
            local_viewed_event_id: None,
            server_confirmed_read_event_id: None,
            read_state_sync: TimelineReadStateSync::NotRequested,
        }),
    })
}

fn sample_message(id: &str, sender: &str, body: &str, extra: serde_json::Value) -> TimelineItem {
    let mut value = serde_json::json!({
        "id": TimelineItemId::Event { event_id: id.into() },
        "sender": sender,
        "sender_label": sender,
        "body": body,
        "timestamp_ms": 1_700_000_000_000u64,
        "in_reply_to_event_id": null,
        "can_react": true,
    });
    if let Some(obj) = extra.as_object() {
        value.as_object_mut().unwrap().extend(obj.clone());
    }
    serde_json::from_value(value).unwrap()
}

#[test]
fn area8_catalogue_entries_and_default_save_filename_in_all_languages() {
    let _guard = LOCALE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let ids: &[(&str, &[(&str, &str)], bool)] = &[
        ("directory.failureTooLarge", &[], true),
        ("mediaGallery.encrypted", &[], true),
        ("scheduled.persistenceFailed", &[], true),
        ("search.matchAttachmentFileName", &[], true),
        ("timeline.closeMediaDetails", &[], true),
        // Product filename prefix stays "Koushi_Image" in all five languages.
        ("timeline.downloadDefaultImageName", &[], false),
        ("timeline.keyRequestToast", &[], true),
        ("timeline.mediaDetails", &[("filename", "photo.png")], true),
        ("timeline.mediaDetailsTitle", &[], true),
        ("timeline.openReplacementRoom", &[], true),
        ("timeline.pinnedMessagesCount", &[("count", "3")], true),
        ("timeline.presenceAway", &[], true),
        ("timeline.presenceOffline", &[], true),
        ("timeline.presenceOnline", &[], true),
        ("timeline.readMarker", &[], true),
        ("timeline.removeMessage", &[], true),
        ("timeline.sendWaiting", &[], true),
        ("timeline.threadRootNotVisible", &[], true),
    ];
    assert_eq!(ids.len(), 18);
    for (id, args, expect_localized) in ids {
        let en = tf_in("en", id, args);
        assert!(
            !en.trim().is_empty() && en.as_ref() != *id,
            "en missing {id}"
        );
        for locale in ["ja", "ko", "zh-Hans", "zh-Hant"] {
            let localized = tf_in(locale, id, args);
            assert!(
                !localized.trim().is_empty() && localized.as_ref() != *id,
                "{locale} missing {id}"
            );
            if *expect_localized {
                assert_ne!(
                    localized.as_ref(),
                    en.as_ref(),
                    "{locale} fell back to English for {id}"
                );
            }
            assert!(
                !localized.contains('{') && !localized.contains('}'),
                "{locale} uninterpolated placeholder in {id}: {localized}"
            );
        }
    }

    // 2026-01-02 03:04:05 UTC = 1_767_323_045_000 ms
    const TS_MS: u64 = 1_767_323_045_000;
    for lang in LOCALES {
        set_lang(lang);
        let prefix = t("timeline.downloadDefaultImageName");
        // Generic image names receive the prefix + timestamp.
        assert_eq!(
            default_save_filename("image.png", true, Some(TS_MS), 0),
            format!("{prefix}_20260102_030405.png")
        );
        assert_eq!(
            default_save_filename("Pasted image 1.jpg", true, Some(TS_MS), 540),
            format!("{prefix}_20260102_120405.jpg")
        );
        assert_eq!(
            default_save_filename("screenshot.webp", true, Some(TS_MS), 0),
            format!("{prefix}_20260102_030405.webp")
        );
        // Meaningful names, non-images, and timeless images keep their own name.
        assert_eq!(
            default_save_filename("vacation.png", true, Some(TS_MS), 0),
            "vacation.png"
        );
        assert_eq!(
            default_save_filename("image.pdf", false, Some(TS_MS), 0),
            "image.pdf"
        );
        assert_eq!(
            default_save_filename("image.png", true, None, 0),
            "image.png"
        );

        assert_eq!(
            directory_failure_text(OperationFailureKind::TooLarge),
            t("directory.failureTooLarge")
        );
        assert_eq!(
            match_field_label(&SearchMatchField::AttachmentFileName),
            t("search.matchAttachmentFileName")
        );
        assert_eq!(
            match_field_label(&SearchMatchField::MessageBody),
            t("search.matchMessage")
        );
        assert_eq!(
            thread_failure_text(OperationFailureKind::Forbidden),
            t("timeline.threadRootNotVisible")
        );
        assert_eq!(
            thread_failure_text(OperationFailureKind::NotFound),
            t("timeline.threadRootNotVisible")
        );
        assert_eq!(
            thread_failure_text(OperationFailureKind::Network),
            t("timeline.threadLoadFailed")
        );
    }
    set_lang("en");
}

#[test]
fn effective_read_marker_advances_over_date_dividers_and_own_sending_rows() {
    let e1 = sample_message(
        "$e1:example.invalid",
        "@bob:example.invalid",
        "Hello",
        serde_json::json!({}),
    );
    let date_divider: TimelineItem = serde_json::from_value(serde_json::json!({
        "id": TimelineItemId::Synthetic { synthetic_id: "date-divider-1".into() },
        "timestamp_ms": 1_700_000_060_000u64,
    }))
    .unwrap();
    let own_sending: TimelineItem = serde_json::from_value(serde_json::json!({
        "id": TimelineItemId::Transaction { transaction_id: "txn-1".into() },
        "sender": ME,
        "sender_label": "Me",
        "body": "Sending reply",
        "timestamp_ms": 1_700_000_120_000u64,
        "send_state": TimelineSendState::Sending,
    }))
    .unwrap();
    let other = sample_message(
        "$e2:example.invalid",
        "@bob:example.invalid",
        "After",
        serde_json::json!({}),
    );

    let items = vec![e1, date_divider, own_sending, other];
    assert_eq!(
        effective_read_marker_index(&items, Some("$e1:example.invalid"), Some(ME)),
        Some(2)
    );
    assert_eq!(effective_read_marker_index(&items, None, Some(ME)), None);
    assert_eq!(
        effective_read_marker_index(&items, Some("$missing:example.invalid"), Some(ME)),
        None
    );
}

#[gpui::test]
fn timeline_replacement_room_presence_read_marker_locked_send_and_key_toast(
    cx: &mut TestAppContext,
) {
    let _guard = LOCALE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    set_lang("en");
    cx.update(gpui_kit::init);
    cx.executor().allow_parking();

    let (bridge, rx) = start_bridge("timeline-items");
    drop(rx);
    let (tx, msgs) = futures::channel::mpsc::unbounded();

    let mut locked_state = ready_session_state(true);
    locked_state
        .live_signals
        .presence
        .insert("@online:example.invalid".into(), PresenceKind::Online);
    locked_state
        .live_signals
        .presence
        .insert("@away:example.invalid".into(), PresenceKind::Away);
    locked_state
        .live_signals
        .presence
        .insert("@offline:example.invalid".into(), PresenceKind::Offline);

    let key = room_key();
    let tombstone_with_link: TimelineItem = serde_json::from_value(serde_json::json!({
        "id": TimelineItemId::Event { event_id: "$tomb1:example.invalid".into() },
        "sender": "@admin:example.invalid",
        "sender_label": "Admin",
        "message_kind": "notice",
        "body": "This room was upgraded.",
        "timestamp_ms": 1_700_000_000_000u64,
        "notice_i18n": {
            "key": "timeline.notice.roomUpgraded",
            "replacement_room_id": "!new:example.invalid"
        }
    }))
    .unwrap();
    let online_msg = sample_message(
        "$e-online:example.invalid",
        "@online:example.invalid",
        "Hi online",
        serde_json::json!({}),
    );
    let away_msg = sample_message(
        "$e-away:example.invalid",
        "@away:example.invalid",
        "Hi away",
        serde_json::json!({}),
    );
    let offline_msg = sample_message(
        "$e-offline:example.invalid",
        "@offline:example.invalid",
        "Hi offline",
        serde_json::json!({}),
    );
    let no_presence_msg = sample_message(
        "$e-none:example.invalid",
        "@unknown:example.invalid",
        "Hi unknown",
        serde_json::json!({}),
    );
    let utd_msg = sample_message(
        "$e-utd:example.invalid",
        "@online:example.invalid",
        "",
        serde_json::json!({
            "unable_to_decrypt": {
                "reason": "missingRoomKey",
                "can_request_keys": true,
            }
        }),
    );
    let waiting_msg: TimelineItem = serde_json::from_value(serde_json::json!({
        "id": TimelineItemId::Transaction { transaction_id: "txn-wait".into() },
        "sender": ME,
        "sender_label": "Me",
        "body": "Queued while locked",
        "timestamp_ms": 1_700_000_600_000u64,
        "send_state": TimelineSendState::Sending,
    }))
    .unwrap();
    let failed_msg: TimelineItem = serde_json::from_value(serde_json::json!({
        "id": TimelineItemId::Transaction { transaction_id: "txn-fail".into() },
        "sender": ME,
        "sender_label": "Me",
        "body": "Failed while locked",
        "timestamp_ms": 1_700_000_660_000u64,
        "send_state": TimelineSendState::NotSent {
            reason: TimelineSendFailureReason::Recoverable,
        },
    }))
    .unwrap();

    tx.unbounded_send(BridgeMsg::State(Arc::new(locked_state.clone())))
        .unwrap();
    tx.unbounded_send(initial_items_event(
        &key,
        vec![
            tombstone_with_link,
            online_msg,
            away_msg,
            offline_msg,
            no_presence_msg,
            utd_msg,
            waiting_msg,
            failed_msg.clone(),
        ],
    ))
    .unwrap();
    tx.unbounded_send(nav_event(&key, Some("$e-away:example.invalid"), None))
        .unwrap();

    let store = cx.new(|cx| Store::new(bridge, msgs, cx));
    let media = cx.new(|_| MediaCache::new(store.clone()));
    let mut timeline_entity = None;
    let (_root, vcx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| TimelineView::new(store.clone(), media.clone(), key.clone(), cx));
        timeline_entity = Some(view.clone());
        let frame = cx.new(|_| Frame(view, 800., 900.));
        Root::new(frame, window, cx)
    });
    let timeline = timeline_entity.unwrap();
    settle(vcx);

    // Trigger key-request toast via the undecryptable row's request button.
    let toast_before = painted(vcx);
    assert!(
        !contains_text(&toast_before, &t("timeline.keyRequestToast")),
        "key request toast must stay hidden before clicking Request keys"
    );
    let req_bounds =
        vcx.update(|window, _| window.find("$e-utd:example.invalid:request-keys").bounds());
    vcx.simulate_click(req_bounds.center(), Default::default());
    settle(vcx);

    for lang in LOCALES {
        set_lang(lang);
        settle(vcx);

        let shown = painted(vcx);
        assert!(
            contains_text(&shown, &t("timeline.openReplacementRoom")),
            "{lang}: missing timeline.openReplacementRoom in {shown:?}"
        );
        assert!(
            contains_text(&shown, &t("timeline.readMarker")),
            "{lang}: missing timeline.readMarker in {shown:?}"
        );
        assert!(
            contains_text(&shown, &t("timeline.sendWaiting")),
            "{lang}: missing timeline.sendWaiting in {shown:?}"
        );
        assert!(
            !contains_text(&shown, &t("timeline.sending")),
            "{lang}: timeline.sending must not appear while locked"
        );
        assert!(
            vcx.update(|window, _| window.try_find("txn-fail:retry").is_none()),
            "{lang}: Resend button must stay hidden while sending is locked"
        );
        assert!(
            contains_text(&shown, &t("timeline.keyRequestToast")),
            "{lang}: missing timeline.keyRequestToast in {shown:?}"
        );

        let (online_lbl, away_lbl, offline_lbl, has_unknown) = vcx.update(|window, _| {
            (
                window
                    .find("$e-online:example.invalid:presence")
                    .label()
                    .map(str::to_owned),
                window
                    .find("$e-away:example.invalid:presence")
                    .label()
                    .map(str::to_owned),
                window
                    .find("$e-offline:example.invalid:presence")
                    .label()
                    .map(str::to_owned),
                window
                    .try_find("$e-none:example.invalid:presence")
                    .is_some(),
            )
        });
        assert_eq!(
            online_lbl.as_deref(),
            Some(t("timeline.presenceOnline").as_ref())
        );
        assert_eq!(
            away_lbl.as_deref(),
            Some(t("timeline.presenceAway").as_ref())
        );
        assert_eq!(
            offline_lbl.as_deref(),
            Some(t("timeline.presenceOffline").as_ref())
        );
        assert!(
            !has_unknown,
            "{lang}: sender without presence must not render a presence dot"
        );
    }
    set_lang("en");
    settle(vcx);
    assert!(
        vcx.debug_bounds("send-retry").is_none(),
        "Resend button must be hidden while sending is locked"
    );
    assert!(
        vcx.debug_bounds("send-remove").is_some(),
        "Delete action stays available for failed sends while locked"
    );

    // Key-request toast expires automatically after 4 seconds.
    assert!(contains_text(&painted(vcx), &t("timeline.keyRequestToast")));
    vcx.executor().advance_clock(Duration::from_secs(4));
    settle(vcx);
    assert!(
        !contains_text(&painted(vcx), &t("timeline.keyRequestToast")),
        "keyRequestToast must expire after 4 seconds"
    );

    // Failed RequestRoomKey clears the key-request toast immediately.
    let failed_req = RequestId {
        connection_id: RuntimeConnectionId(1),
        sequence: 99,
    };
    timeline.update(vcx, |view, cx| view.show_key_request_toast(failed_req, cx));
    settle(vcx);
    assert!(contains_text(&painted(vcx), &t("timeline.keyRequestToast")));
    tx.unbounded_send(BridgeMsg::Failed {
        request_id: failed_req,
        failure: CoreFailure::StoreUnavailable,
    })
    .unwrap();
    settle(vcx);
    assert!(
        !contains_text(&painted(vcx), &t("timeline.keyRequestToast")),
        "failed key request must clear keyRequestToast"
    );

    // When an unread marker is present, readMarker is suppressed (matches Tauri).
    tx.unbounded_send(nav_event(
        &key,
        Some("$e-away:example.invalid"),
        Some("$e-offline:example.invalid"),
    ))
    .unwrap();
    settle(vcx);
    assert!(
        !contains_text(&painted(vcx), &t("timeline.readMarker")),
        "readMarker must be hidden while unreadMarker is shown"
    );
    assert!(vcx.debug_bounds("read-marker").is_none());

    // Unlocking switches Waiting to send -> Sending; clearing read marker & replacement room hides them.
    let unlocked = ready_session_state(false);
    tx.unbounded_send(BridgeMsg::State(Arc::new(unlocked)))
        .unwrap();
    let plain_notice: TimelineItem = serde_json::from_value(serde_json::json!({
        "id": TimelineItemId::Event { event_id: "$notice-plain:example.invalid".into() },
        "sender": "@admin:example.invalid",
        "sender_label": "Admin",
        "message_kind": "notice",
        "body": "Topic changed.",
        "timestamp_ms": 1_700_000_000_000u64,
        "notice_i18n": { "key": "timeline.notice.roomTopicChanged", "value": "News" }
    }))
    .unwrap();
    let sending_again: TimelineItem = serde_json::from_value(serde_json::json!({
        "id": TimelineItemId::Transaction { transaction_id: "txn-wait".into() },
        "sender": ME,
        "sender_label": "Me",
        "body": "Now sending",
        "timestamp_ms": 1_700_000_600_000u64,
        "send_state": TimelineSendState::Sending,
    }))
    .unwrap();
    tx.unbounded_send(initial_items_event(
        &key,
        vec![plain_notice, sending_again, failed_msg],
    ))
    .unwrap();
    tx.unbounded_send(nav_event(&key, None, None)).unwrap();
    settle(vcx);

    let after = painted(vcx);
    assert!(!contains_text(&after, &t("timeline.openReplacementRoom")));
    assert!(!contains_text(&after, &t("timeline.readMarker")));
    assert!(!contains_text(&after, &t("timeline.sendWaiting")));
    assert!(contains_text(&after, &t("timeline.sending")));
    assert!(vcx.debug_bounds("send-retry").is_some());
    assert_eq!(
        vcx.update(|window, _| window.find("txn-fail:retry").label().map(str::to_owned))
            .as_deref(),
        Some(t("timeline.resendSend").as_ref())
    );
    assert!(vcx.debug_bounds("open-replacement-room").is_none());
    assert!(vcx.debug_bounds("read-marker").is_none());
}

#[gpui::test]
fn read_marker_fully_read_fallback_thread_exclusion_and_compact_grouping_break(
    cx: &mut TestAppContext,
) {
    let _guard = LOCALE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    set_lang("en");
    cx.update(gpui_kit::init);
    cx.executor().allow_parking();

    let (bridge, rx) = start_bridge("read-marker-fallback-grouping");
    drop(rx);
    let (tx, msgs) = futures::channel::mpsc::unbounded();
    let key = room_key();

    let compact_state = |fully_read: Option<&str>| {
        let mut state = ready_session_state(false);
        state.settings.values.appearance.density =
            serde_json::from_value(serde_json::json!("compact")).unwrap();
        if let Some(id) = fully_read {
            state
                .live_signals
                .rooms
                .entry(ROOM_ID.into())
                .or_default()
                .fully_read_event_id = Some(id.to_owned());
        }
        state
    };

    let m1 = sample_message(
        "$g1:example.invalid",
        "@alice:example.invalid",
        "First message",
        serde_json::json!({
            "sender_label": "Alice",
            "timestamp_ms": 1_700_000_000_000u64,
        }),
    );
    let m2 = sample_message(
        "$g2:example.invalid",
        "@alice:example.invalid",
        "Second message",
        serde_json::json!({
            "sender_label": "Alice",
            "timestamp_ms": 1_700_000_010_000u64,
        }),
    );

    tx.unbounded_send(BridgeMsg::State(Arc::new(compact_state(None))))
        .unwrap();
    tx.unbounded_send(initial_items_event(&key, vec![m1.clone(), m2.clone()]))
        .unwrap();
    tx.unbounded_send(nav_event(&key, None, None)).unwrap();

    let store = cx.new(|cx| Store::new(bridge, msgs, cx));
    let media = cx.new(|_| MediaCache::new(store.clone()));
    let (_root, vcx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| TimelineView::new(store.clone(), media.clone(), key.clone(), cx));
        let frame = cx.new(|_| Frame(view, 800., 600.));
        Root::new(frame, window, cx)
    });
    settle(vcx);

    // Without a read marker, consecutive same-sender compact messages are grouped.
    let has_sender_header = |vcx: &mut VisualTestContext, event_id: &str| {
        let id = SharedString::from(format!("{event_id}:name"));
        vcx.update(|window, _| window.try_find(id).is_some())
    };
    assert!(vcx.debug_bounds("read-marker").is_none());
    assert!(has_sender_header(vcx, "$g1:example.invalid"));
    assert!(
        !has_sender_header(vcx, "$g2:example.invalid"),
        "second consecutive message should be grouped when no read marker sits between them"
    );

    // Placing the read marker via room fully_read_event_id fallback shows the divider
    // and breaks sender grouping so the following message renders its sender header again.
    tx.unbounded_send(BridgeMsg::State(Arc::new(compact_state(Some(
        "$g1:example.invalid",
    )))))
    .unwrap();
    settle(vcx);
    assert!(contains_text(&painted(vcx), &t("timeline.readMarker")));
    assert!(vcx.debug_bounds("read-marker").is_some());
    assert!(has_sender_header(vcx, "$g1:example.invalid"));
    assert!(
        has_sender_header(vcx, "$g2:example.invalid"),
        "read marker must break compact sender grouping for the row immediately after it"
    );

    // A thread timeline must NOT fall back to the room's fully_read_event_id.
    let thread_key = TimelineKey {
        account_key: AccountKey(ME.into()),
        kind: TimelineKind::Thread {
            room_id: ROOM_ID.into(),
            root_event_id: "$root:example.invalid".into(),
        },
    };
    tx.unbounded_send(initial_items_event(&thread_key, vec![m1, m2]))
        .unwrap();
    tx.unbounded_send(nav_event(&thread_key, None, None))
        .unwrap();
    let (_thread_root, thread_vcx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| TimelineView::new(store.clone(), media.clone(), thread_key, cx));
        let frame = cx.new(|_| Frame(view, 800., 600.));
        Root::new(frame, window, cx)
    });
    settle(thread_vcx);
    assert!(
        thread_vcx.debug_bounds("read-marker").is_none(),
        "thread timelines must not fall back to the room's fully_read_event_id"
    );
    assert!(!contains_text(
        &painted(thread_vcx),
        &t("timeline.readMarker")
    ));
}

#[gpui::test]
fn timeline_media_details_popover_opens_closes_and_is_hidden_on_stickers(cx: &mut TestAppContext) {
    let _guard = LOCALE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    set_lang("en");
    cx.update(gpui_kit::init);
    cx.executor().allow_parking();

    let (bridge, rx) = start_bridge("media-details");
    drop(rx);
    let (tx, msgs) = futures::channel::mpsc::unbounded();
    let key = room_key();

    let image_msg = sample_message(
        "$img1:example.invalid",
        "@alice:example.invalid",
        "photo.png",
        serde_json::json!({
            "media": {
                "kind": "Image",
                "filename": "photo.png",
                "mimetype": "image/png",
                "size": 2048,
                "width": 320,
                "height": 200,
                "source": { "mxc_uri": "mxc://example.invalid/abc", "encrypted": true }
            }
        }),
    );
    tx.unbounded_send(BridgeMsg::State(Arc::new(ready_session_state(false))))
        .unwrap();
    tx.unbounded_send(initial_items_event(&key, vec![image_msg]))
        .unwrap();

    let store = cx.new(|cx| Store::new(bridge, msgs, cx));
    let media = cx.new(|_| MediaCache::new(store.clone()));
    let (_root, vcx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| TimelineView::new(store.clone(), media.clone(), key.clone(), cx));
        let frame = cx.new(|_| Frame(view, 800., 600.));
        Root::new(frame, window, cx)
    });
    settle(vcx);

    // Hidden until hovered or focused; popover is closed by default.
    assert!(
        vcx.debug_bounds("media-details-trigger").is_none(),
        "media-details trigger must stay hidden before hover or focus"
    );
    assert!(vcx.debug_bounds("media-details-popover").is_none());
    assert!(!contains_text(
        &painted(vcx),
        &t("timeline.mediaDetailsTitle")
    ));

    // Hovering the picture reveals the trigger.
    let picture_bounds = vcx
        .debug_bounds("picture-frame")
        .expect("image should render picture frame");
    vcx.simulate_mouse_move(picture_bounds.center(), None, Default::default());
    settle(vcx);
    let trigger_bounds = vcx
        .debug_bounds("media-details-trigger")
        .expect("hovered image should render media-details trigger");

    // Open popover by clicking trigger; moving the pointer away keeps it visible while open.
    vcx.simulate_click(trigger_bounds.center(), Default::default());
    settle(vcx);
    vcx.simulate_mouse_move(point(px(2.), px(2.)), None, Default::default());
    settle(vcx);
    assert!(vcx.debug_bounds("media-details-popover").is_some());

    for lang in LOCALES {
        set_lang(lang);
        settle(vcx);
        let shown = painted(vcx);
        assert!(
            contains_text(&shown, &t("timeline.mediaDetailsTitle")),
            "{lang}: missing timeline.mediaDetailsTitle in {shown:?}"
        );
        let (trigger_label, close_label) = vcx.update(|window, _| {
            (
                window
                    .find("$img1:example.invalid:media-details-trigger")
                    .label()
                    .map(str::to_owned),
                window
                    .find("$img1:example.invalid:media-details-close")
                    .label()
                    .map(str::to_owned),
            )
        });
        assert_eq!(
            trigger_label.as_deref(),
            Some(tf("timeline.mediaDetails", &[("filename", "photo.png")]).as_ref())
        );
        assert_eq!(
            close_label.as_deref(),
            Some(t("timeline.closeMediaDetails").as_ref())
        );
    }
    set_lang("en");

    // Clicking Close hides the popover, and moving away hides the trigger again.
    let close_bounds = vcx
        .debug_bounds("media-details-close")
        .expect("close button should be visible when popover is open");
    vcx.simulate_click(close_bounds.center(), Default::default());
    settle(vcx);
    vcx.simulate_mouse_move(point(px(2.), px(2.)), None, Default::default());
    settle(vcx);
    assert!(vcx.debug_bounds("media-details-popover").is_none());
    assert!(
        vcx.debug_bounds("media-details-trigger").is_none(),
        "media-details trigger should hide again after closing and unhovering"
    );

    // Keyboard focus on the picture frame also reveals the trigger (Tauri :focus-within parity).
    vcx.simulate_keystrokes("tab");
    settle(vcx);
    assert!(
        vcx.debug_bounds("media-details-trigger").is_some(),
        "focusing the picture frame via keyboard should reveal media-details trigger"
    );

    // Replacing with a sticker hides the trigger even when hovered.
    let sticker_msg = sample_message(
        "$stk1:example.invalid",
        "@alice:example.invalid",
        "wave.webp",
        serde_json::json!({
            "media": {
                "kind": "Sticker",
                "filename": "wave.webp",
                "mimetype": "image/webp",
                "size": 1024,
                "width": 128,
                "height": 128,
                "source": { "mxc_uri": "mxc://example.invalid/stk", "encrypted": false }
            }
        }),
    );
    tx.unbounded_send(initial_items_event(&key, vec![sticker_msg]))
        .unwrap();
    settle(vcx);
    if let Some(sticker_bounds) = vcx.debug_bounds("picture-frame") {
        vcx.simulate_mouse_move(sticker_bounds.center(), None, Default::default());
        settle(vcx);
    }
    assert!(vcx.debug_bounds("media-details-trigger").is_none());
}

#[gpui::test]
fn files_panel_encrypted_badge_search_attachment_label_composer_persistence_and_directory_too_large(
    cx: &mut TestAppContext,
) {
    let _guard = LOCALE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    set_lang("en");
    cx.update(gpui_kit::init);
    cx.executor().allow_parking();

    // 1. FilesPanel: encrypted badge shown only when item.encrypted == true.
    {
        let (bridge, rx) = start_bridge("files-encrypted");
        drop(rx);
        let (tx, msgs) = futures::channel::mpsc::unbounded();
        let make_state = |encrypted: bool| {
            let mut state = ready_session_state(false);
            state.files_view = FilesViewState::Open {
                request_id: 1,
                scope: AttachmentScope::Room {
                    room_id: ROOM_ID.into(),
                },
                filter: AttachmentFilter::default(),
                sort: AttachmentSort::NewestFirst,
                items: vec![AttachmentResult {
                    room_id: ROOM_ID.into(),
                    event_id: "$f1:example.invalid".into(),
                    sender: "@alice:example.invalid".into(),
                    sender_label: Some("Alice".into()),
                    timestamp_ms: 1_700_000_000_000,
                    kind: AttachmentKind::File,
                    filename: "report.pdf".into(),
                    mimetype: Some("application/pdf".into()),
                    size: Some(4096),
                    source_mxc: "mxc://example.invalid/report".into(),
                    width: None,
                    height: None,
                    thumbnail_mxc: None,
                    thread_root: None,
                    encrypted,
                    encryption_version: encrypted.then(|| "v2".into()),
                    is_edited: false,
                }],
                selected_event_id: None,
            };
            state
        };
        tx.unbounded_send(BridgeMsg::State(Arc::new(make_state(true))))
            .unwrap();
        let store = cx.new(|cx| Store::new(bridge, msgs, cx));
        let (_root, vcx) = cx.add_window_view(|window, cx| {
            let panel = cx.new(|cx| FilesPanel::new(store.clone(), ROOM_ID.into(), window, cx));
            let frame = cx.new(|_| Frame(panel, 480., 600.));
            Root::new(frame, window, cx)
        });
        settle(vcx);

        for lang in LOCALES {
            set_lang(lang);
            settle(vcx);
            let shown = painted(vcx);
            assert!(
                contains_text(&shown, &t("mediaGallery.encrypted")),
                "{lang}: missing mediaGallery.encrypted in {shown:?}"
            );
        }
        set_lang("en");

        tx.unbounded_send(BridgeMsg::State(Arc::new(make_state(false))))
            .unwrap();
        settle(vcx);
        assert!(!contains_text(&painted(vcx), &t("mediaGallery.encrypted")));
    }

    // 2. Composer: scheduled.persistenceFailed shown only when error code is present.
    {
        let (bridge, rx) = start_bridge("composer-scheduled-persist");
        drop(rx);
        let (tx, msgs) = futures::channel::mpsc::unbounded();
        let mut failed_state = ready_session_state(false);
        failed_state.errors.push(AppError::new(
            SCHEDULED_SEND_PERSISTENCE_FAILED_CODE,
            "disk full",
            true,
        ));
        tx.unbounded_send(BridgeMsg::State(Arc::new(failed_state)))
            .unwrap();
        let store = cx.new(|cx| Store::new(bridge, msgs, cx));
        let key = room_key();
        let (_root, vcx) = cx.add_window_view(|window, cx| {
            let composer =
                cx.new(|cx| Composer::new(store.clone(), key, "Message".into(), window, cx));
            let frame = cx.new(|_| Frame(composer, 640., 240.));
            Root::new(frame, window, cx)
        });
        settle(vcx);

        for lang in LOCALES {
            set_lang(lang);
            settle(vcx);
            let shown = painted(vcx);
            assert!(
                contains_text(&shown, &t("scheduled.persistenceFailed")),
                "{lang}: missing scheduled.persistenceFailed in {shown:?}"
            );
        }
        set_lang("en");

        tx.unbounded_send(BridgeMsg::State(Arc::new(ready_session_state(false))))
            .unwrap();
        settle(vcx);
        assert!(!contains_text(
            &painted(vcx),
            &t("scheduled.persistenceFailed")
        ));
    }

    // 3. SearchDialog: search.matchAttachmentFileName shown only for AttachmentFileName hits.
    {
        let (bridge, rx) = start_bridge("search-attachment");
        drop(rx);
        let (tx, msgs) = futures::channel::mpsc::unbounded();
        let make_search_state = |match_field: SearchMatchField| {
            let mut state = ready_session_state(false);
            state.search = SearchState::Results {
                request_id: 1,
                query: "budget".into(),
                scope: SearchScope::AllRooms,
                results: vec![SearchResult {
                    room_id: ROOM_ID.into(),
                    event_id: "$s1:example.invalid".into(),
                    sender: "@alice:example.invalid".into(),
                    timestamp_ms: 1_700_000_000_000,
                    score_millis: 1000,
                    snippet: "budget.xlsx".into(),
                    snippet_formulas: Vec::new(),
                    highlights: Vec::new(),
                    match_field,
                    match_kind: SearchMatchKind::Exact,
                    context_label: Some("General".into()),
                }],
            };
            state
        };
        tx.unbounded_send(BridgeMsg::State(Arc::new(make_search_state(
            SearchMatchField::AttachmentFileName,
        ))))
        .unwrap();
        let store = cx.new(|cx| Store::new(bridge, msgs, cx));
        let (_root, vcx) = cx.add_window_view(|window, cx| {
            let dialog = cx.new(|cx| SearchDialog::new(store.clone(), None, window, cx));
            dialog.update(cx, |dialog, cx| dialog.set_query("budget", window, cx));
            let frame = cx.new(|_| Frame(dialog, 560., 480.));
            Root::new(frame, window, cx)
        });
        settle(vcx);

        for lang in LOCALES {
            set_lang(lang);
            settle(vcx);
            let shown = painted(vcx);
            assert!(
                contains_text(&shown, &t("search.matchAttachmentFileName")),
                "{lang}: missing search.matchAttachmentFileName in {shown:?}"
            );
        }
        set_lang("en");

        tx.unbounded_send(BridgeMsg::State(Arc::new(make_search_state(
            SearchMatchField::MessageBody,
        ))))
        .unwrap();
        settle(vcx);
        assert!(!contains_text(
            &painted(vcx),
            &t("search.matchAttachmentFileName")
        ));
    }

    // 4. Explore: directory.failureTooLarge rendered on directory search failure.
    {
        let (bridge, rx) = start_bridge("explore-too-large");
        drop(rx);
        let (tx, msgs) = futures::channel::mpsc::unbounded();
        let mut failed_state = ready_session_state(false);
        failed_state.directory.query = DirectoryQueryState::Failed {
            request_id: 7,
            query: DirectoryQuery {
                server_name: Some("example.invalid".into()),
                term: Some("test".into()),
                limit: Some(20),
                since: None,
            },
            kind: OperationFailureKind::TooLarge,
        };
        tx.unbounded_send(BridgeMsg::State(Arc::new(failed_state)))
            .unwrap();
        let store = cx.new(|cx| Store::new(bridge, msgs, cx));
        let (_root, vcx) = cx.add_window_view(|window, cx| {
            let view = cx.new(|cx| Explore::new(store.clone(), false, window, cx));
            let frame = cx.new(|_| Frame(view, 760., 600.));
            Root::new(frame, window, cx)
        });
        settle(vcx);

        for lang in LOCALES {
            set_lang(lang);
            settle(vcx);
            let shown = painted(vcx);
            assert!(
                contains_text(&shown, &t("directory.failureTooLarge")),
                "{lang}: missing directory.failureTooLarge in {shown:?}"
            );
        }
        set_lang("en");

        tx.unbounded_send(BridgeMsg::State(Arc::new(ready_session_state(false))))
            .unwrap();
        settle(vcx);
        assert!(!contains_text(
            &painted(vcx),
            &t("directory.failureTooLarge")
        ));
    }
}

#[gpui::test]
fn pinned_banner_thread_root_not_visible_and_viewer_remove_action(cx: &mut TestAppContext) {
    let _guard = LOCALE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    set_lang("en");
    cx.update(gpui_kit::init);
    cx.executor().allow_parking();

    // 1. Pinned messages banner inside KoushiApp: shown when count > 0, clicking opens
    // Panel::Pinned, hidden when count == 0.
    {
        let (bridge, rx) = start_bridge("pinned-banner-app");
        drop(rx);
        let (tx, msgs) = futures::channel::mpsc::unbounded();
        let make_room_state = |pinned: &[&str]| {
            let mut state = ready_session_state(false);
            state.rooms = vec![room_summary(ROOM_ID, "General")].into();
            state.navigation.active_room_id = Some(ROOM_ID.into());
            if !pinned.is_empty() {
                let entry = state.room_interactions.entry(ROOM_ID.into()).or_default();
                for &id in pinned {
                    entry.pinned_events.push(
                        serde_json::from_value(serde_json::json!({
                            "event_id": id,
                            "sender": "@alice:example.invalid",
                            "sender_label": "Alice",
                            "body_preview": "Pinned note",
                            "redacted": false,
                            "timestamp_ms": 1_700_000_000_000u64,
                        }))
                        .unwrap(),
                    );
                }
            }
            state
        };

        tx.unbounded_send(BridgeMsg::State(Arc::new(make_room_state(&[
            "$p1:example.invalid",
            "$p2:example.invalid",
            "$p3:example.invalid",
        ]))))
        .unwrap();
        let store = cx.new(|cx| Store::new(bridge, msgs, cx));
        let mut app_entity = None;
        let (_root, vcx) = cx.add_window_view(|window, cx| {
            let app = cx.new(|cx| KoushiApp::new(store.clone(), Default::default(), window, cx));
            app_entity = Some(app.clone());
            Root::new(app, window, cx)
        });
        let app = app_entity.unwrap();
        vcx.simulate_resize(size(px(1200.), px(760.)));
        settle(vcx);

        for lang in LOCALES {
            set_lang(lang);
            settle(vcx);
            let expected = tf("timeline.pinnedMessagesCount", &[("count", "3")]);
            let shown = painted(vcx);
            assert!(
                contains_text(&shown, &expected),
                "{lang}: missing {expected:?} in KoushiApp {shown:?}"
            );
        }
        set_lang("en");
        settle(vcx);

        // Clicking the banner opens the Pinned messages panel.
        assert!(!app.read_with(vcx, |app, _| app.panel_open()));
        let banner_bounds = vcx
            .debug_bounds("pinned-messages-banner")
            .expect("KoushiApp should render pinned-messages-banner");
        vcx.simulate_click(banner_bounds.center(), Default::default());
        settle(vcx);
        assert!(
            app.read_with(vcx, |app, _| app.panel_open()),
            "clicking pinned-messages-banner should open a panel"
        );
        assert!(
            vcx.update(|window, _| window.try_find("unpin-$p1:example.invalid").is_some()),
            "clicking pinned-messages-banner should open Panel::Pinned showing pinned items"
        );

        // Clearing pinned_events hides the banner.
        tx.unbounded_send(BridgeMsg::State(Arc::new(make_room_state(&[]))))
            .unwrap();
        settle(vcx);
        assert!(vcx.debug_bounds("pinned-messages-banner").is_none());
    }

    // 2. ThreadPaneState::Failed: Forbidden/NotFound -> threadRootNotVisible, Network -> threadLoadFailed.
    {
        let (bridge, rx) = start_bridge("thread-root-not-visible");
        drop(rx);
        let (tx, msgs) = futures::channel::mpsc::unbounded();
        let make_thread_state = |failure_kind: OperationFailureKind| {
            let mut state = ready_session_state(false);
            state.thread = ThreadPaneState::Failed {
                room_id: ROOM_ID.into(),
                root_event_id: "$root:example.invalid".into(),
                intent: ThreadOpenIntent::ExistingThread,
                failure_kind,
            };
            state
        };
        tx.unbounded_send(BridgeMsg::State(Arc::new(make_thread_state(
            OperationFailureKind::Forbidden,
        ))))
        .unwrap();
        let store = cx.new(|cx| Store::new(bridge, msgs, cx));
        let (_root, vcx) = cx.add_window_view(|window, cx| {
            let app = cx.new(|cx| KoushiApp::new(store.clone(), Default::default(), window, cx));
            let frame = cx.new(|_| Frame(app, 1200., 760.));
            Root::new(frame, window, cx)
        });
        settle(vcx);

        for lang in LOCALES {
            set_lang(lang);
            settle(vcx);
            let shown = painted(vcx);
            assert!(
                contains_text(&shown, &t("timeline.threadRootNotVisible")),
                "{lang}: missing timeline.threadRootNotVisible in {shown:?}"
            );
        }
        set_lang("en");

        tx.unbounded_send(BridgeMsg::State(Arc::new(make_thread_state(
            OperationFailureKind::Network,
        ))))
        .unwrap();
        settle(vcx);
        let shown = painted(vcx);
        assert!(!contains_text(&shown, &t("timeline.threadRootNotVisible")));
        assert!(contains_text(&shown, &t("timeline.threadLoadFailed")));
    }

    // 3. Image viewer action menu: shows Remove when can_redact && send_admitted, hidden otherwise.
    {
        let (bridge, rx) = start_bridge("viewer-remove");
        drop(rx);
        let (tx, msgs) = futures::channel::mpsc::unbounded();
        let key = room_key();

        let make_state = |locked: bool| {
            let mut state = ready_session_state(locked);
            state.timeline.room_id = Some(ROOM_ID.into());
            let item: TimelineMediaGalleryItem = serde_json::from_value(serde_json::json!({
                "event_id": "$pic1:example.invalid",
                "room_id": ROOM_ID,
                "sender": ME,
                "timestamp_ms": 1_700_000_000_000u64,
                "media": {
                    "kind": "Image",
                    "filename": "image.png",
                    "source": { "mxc_uri": "mxc://example.invalid/pic1", "encrypted": false },
                    "mimetype": "image/png",
                    "size": 1024,
                    "width": 200,
                    "height": 200
                }
            }))
            .unwrap();
            state.timeline.media_gallery = vec![item];
            state
        };

        let redactable_item = sample_message(
            "$pic1:example.invalid",
            ME,
            "image.png",
            serde_json::json!({
                "can_redact": true,
                "actions": {
                    "can_copy": false,
                    "can_forward": false,
                    "can_permalink": false,
                    "can_view_source": false
                }
            }),
        );
        tx.unbounded_send(BridgeMsg::State(Arc::new(make_state(false))))
            .unwrap();
        tx.unbounded_send(initial_items_event(&key, vec![redactable_item]))
            .unwrap();

        let store = cx.new(|cx| Store::new(bridge, msgs, cx));
        let media = cx.new(|_| MediaCache::new(store.clone()));
        let timeline =
            cx.new(|cx| TimelineView::new(store.clone(), media.clone(), key.clone(), cx));
        let (_root, vcx) = cx.add_window_view(|window, cx| {
            let viewer = cx.new(|cx| {
                Viewer::new(
                    store.clone(),
                    media.clone(),
                    ROOM_ID.into(),
                    Some(AccountKey(ME.into())),
                    Picture {
                        event_id: "$pic1:example.invalid".into(),
                        filename: "image.png".into(),
                        size: Some(1024),
                        dimensions: Some((200, 200)),
                        encrypted: false,
                    },
                    cx,
                )
                .with_timeline(timeline.clone())
            });
            let frame = cx.new(|_| Frame(viewer, 900., 700.));
            Root::new(frame, window, cx)
        });
        settle(vcx);

        let menu_btn = vcx
            .debug_bounds("viewer-actions")
            .expect("viewer actions menu should render when can_redact");
        vcx.simulate_click(menu_btn.center(), Default::default());
        settle(vcx);

        for lang in LOCALES {
            set_lang(lang);
            settle(vcx);
            let shown = painted(vcx);
            assert!(
                contains_text(&shown, &t("timeline.removeMessage")),
                "{lang}: missing timeline.removeMessage in viewer menu {shown:?}"
            );
        }
        set_lang("en");
        // Clicking the trigger again closes the menu.
        vcx.simulate_click(menu_btn.center(), Default::default());
        settle(vcx);
        assert!(vcx.debug_bounds("viewer-actions-popover").is_none());

        // When locked (send_admitted == false) and can_view_source == false, menu is hidden.
        tx.unbounded_send(BridgeMsg::State(Arc::new(make_state(true))))
            .unwrap();
        settle(vcx);
        assert!(vcx.debug_bounds("viewer-actions").is_none());

        // Unlocking restores the menu; clicking Remove opens the delete confirmation dialog.
        tx.unbounded_send(BridgeMsg::State(Arc::new(make_state(false))))
            .unwrap();
        settle(vcx);
        let menu_btn = vcx
            .debug_bounds("viewer-actions")
            .expect("viewer actions menu should reappear after unlock");
        vcx.simulate_click(menu_btn.center(), Default::default());
        settle(vcx);
        let remove_btn = vcx
            .debug_bounds("viewer-action-remove")
            .expect("Remove action should be visible in open viewer menu");
        vcx.simulate_click(remove_btn.center(), Default::default());
        settle(vcx);
        assert!(
            vcx.debug_bounds("dialog-0").is_some(),
            "clicking Remove in viewer should open the delete confirmation dialog"
        );
        let alerts: Vec<_> = vcx.update(|window, _| {
            window
                .elements()
                .into_iter()
                .filter(|node| node.role() == Some(Role::AlertDialog))
                .collect()
        });
        assert_eq!(
            alerts.len(),
            1,
            "expected one delete confirmation AlertDialog: {alerts:?}"
        );
        assert_eq!(
            alerts[0].label(),
            Some(t("timeline.redactMessage").as_ref())
        );
        assert_eq!(
            alerts[0].description(),
            Some(t("timeline.redactMessageConfirm").as_ref())
        );
    }
}
