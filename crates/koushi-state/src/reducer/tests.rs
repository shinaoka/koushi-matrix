use super::*;
use crate::state::{
    AvatarImage, AvatarThumbnailState, LiveEventReceiptSummary, LiveEventReceiptSummaryUpdate,
    LiveEventReceipts, LiveReadReceipt, MediaTransferProgress, OperationFailureKind, PresenceKind,
    RoomLatestEventSummary, RoomLiveSignals, TimelineMediaDownloadState, UserProfile,
};

fn ready_state() -> AppState {
    let mut state = AppState::default();
    state.session = SessionState::Ready(crate::state::SessionInfo {
        homeserver: "https://example.invalid".to_owned(),
        user_id: "@alice:example.invalid".to_owned(),
        device_id: "DEVICE".to_owned(),
        authentication_method: crate::state::SessionAuthenticationMethod::Unknown,
    });
    state
}

fn verification_gate(
    methods: Vec<crate::state::VerificationMethodCapability>,
) -> crate::state::VerificationGateState {
    crate::state::VerificationGateState {
        methods,
        account_kind: crate::state::VerificationAccountKind::ExistingIdentity,
        failure: None,
        backed_up_keys: None,
    }
}

fn awaiting_verification_state(
    methods: Vec<crate::state::VerificationMethodCapability>,
) -> AppState {
    let mut state = ready_state();
    let info = match state.session.clone() {
        SessionState::Ready(info) => info,
        other => panic!("ready_state must be Ready, got {other:?}"),
    };
    state.session = SessionState::AwaitingVerification {
        info,
        gate: verification_gate(methods),
    };
    state
}

fn stale_cancelled_verification() -> crate::state::VerificationFlowState {
    crate::state::VerificationFlowState::Failed {
        request_id: 9,
        target: crate::state::VerificationTarget {
            user_id: "@alice:example.invalid".to_owned(),
            device_id: "OLD".to_owned(),
        },
        kind: crate::state::TrustOperationFailureKind::Cancelled,
    }
}

#[test]
fn verification_method_submission_clears_stale_device_verification_failure() {
    let mut state = awaiting_verification_state(vec![
        crate::state::VerificationMethodCapability::ExistingDeviceSas,
    ]);
    state.e2ee_trust.verification = stale_cancelled_verification();

    let effects = reduce(
        &mut state,
        AppAction::VerificationMethodSubmitted {
            method: crate::state::VerificationMethod::ExistingDeviceSas,
            flow_id: 10,
        },
    );

    assert!(effects.contains(&AppEffect::EmitUiEvent(UiEvent::SessionChanged)));
    assert!(effects.contains(&AppEffect::EmitUiEvent(UiEvent::E2eeTrustChanged)));
    assert_eq!(
        state.e2ee_trust.verification,
        crate::state::VerificationFlowState::Idle
    );
}

#[test]
fn recovery_submission_clears_stale_device_verification_failure() {
    let mut state = awaiting_verification_state(vec![
        crate::state::VerificationMethodCapability::RecoveryKey,
    ]);
    state.e2ee_trust.verification = stale_cancelled_verification();

    let effects = reduce(
        &mut state,
        AppAction::E2eeRecoverySubmitted {
            flow_id: 11,
            request: crate::action::RecoveryRequest {
                secret: crate::action::AuthSecret::new("secret"),
            },
        },
    );

    assert!(effects.contains(&AppEffect::EmitUiEvent(UiEvent::SessionChanged)));
    assert!(effects.contains(&AppEffect::EmitUiEvent(UiEvent::E2eeTrustChanged)));
    assert_eq!(
        state.e2ee_trust.verification,
        crate::state::VerificationFlowState::Idle
    );
}

/// #1780: a duplicate one-time-key upload is a device-level fact: it is
/// recorded once, survives later reports, and raises the trust-change event the
/// renderer redraws from.
#[test]
fn duplicate_one_time_key_upload_is_recorded_once() {
    let mut state = awaiting_verification_state(vec![
        crate::state::VerificationMethodCapability::ExistingDeviceSas,
    ]);
    assert_eq!(
        state.e2ee_trust.key_upload,
        crate::state::KeyUploadHealth::Idle
    );

    let effects = reduce(&mut state, AppAction::DuplicateOneTimeKeyUpload);

    assert_eq!(
        effects,
        vec![AppEffect::EmitUiEvent(UiEvent::E2eeTrustChanged)]
    );
    assert_eq!(
        state.e2ee_trust.key_upload,
        crate::state::KeyUploadHealth::DuplicateOneTimeKey
    );

    // The signal is a statement about this device's crypto store, not about an
    // attempt, so a repeat report neither clears nor re-announces it.
    assert!(reduce(&mut state, AppAction::DuplicateOneTimeKeyUpload).is_empty());
    assert_eq!(
        state.e2ee_trust.key_upload,
        crate::state::KeyUploadHealth::DuplicateOneTimeKey
    );
}

fn test_space(space_id: &str) -> crate::state::SpaceSummary {
    crate::state::SpaceSummary {
        space_id: space_id.to_owned(),
        raw_name: None,
        display_name: space_id.to_owned(),
        avatar: None,
        join_rule: None,
        topic: None,
        child_room_ids: Vec::new(),
        parent_side_child_room_ids: Vec::new(),
        order: None,
    }
}

fn test_avatar(mxc_uri: &str) -> AvatarImage {
    AvatarImage {
        mxc_uri: mxc_uri.to_owned(),
        thumbnail: AvatarThumbnailState::NotRequested,
    }
}

fn ready_avatar_thumbnail(label: &str) -> AvatarThumbnailState {
    AvatarThumbnailState::Ready {
        source_ref: format!("fixture-avatar-{label}"),
        width: Some(64),
        height: Some(64),
        mime_type: Some("image/png".to_owned()),
    }
}

fn test_room(room_id: &str, avatar: Option<AvatarImage>) -> crate::state::RoomSummary {
    crate::state::RoomSummary {
        display_name_placeholder: None,
        display_label_placeholder: None,
        room_id: room_id.to_owned(),
        display_name: room_id.to_owned(),
        display_label: room_id.to_owned(),
        original_display_label: room_id.to_owned(),
        avatar,
        is_dm: false,
        dm_user_ids: Vec::new(),
        tags: crate::state::RoomTags::default(),
        unread_count: 0,
        notification_count: 0,
        highlight_count: 0,
        thread_unread_count: 0,
        thread_highlight_count: 0,
        marked_unread: false,
        recency_stamp: None,
        conversation_activity: None,
        latest_event: None,
        parent_space_ids: Vec::new(),
        dm_space_ids: Vec::new(),
        is_encrypted: false,
        joined_members: 0,
    }
}

#[test]
fn room_list_bootstrap_does_not_publish_unproven_empty_snapshot() {
    let mut state = ready_state();
    state.rooms = (vec![test_room("!cached:example.invalid", None)]).into();
    let cached_rooms = state.rooms.to_vec();
    reduce(
        &mut state,
        AppAction::RoomListUpdated {
            spaces: Vec::new(),
            rooms: (cached_rooms),
        },
    );
    let cached_projection = state.room_list.clone();

    reduce(
        &mut state,
        AppAction::RoomListBootstrapStarted {
            generation: 7,
            source: crate::state::RoomListSource::Live,
        },
    );
    let effects = reduce(
        &mut state,
        AppAction::RoomListSnapshotProvisional {
            generation: 7,
            source: crate::state::RoomListSource::Live,
            spaces: Vec::new(),
            rooms: (Vec::new()),
            invites: Vec::new(),
        },
    );

    assert!(effects.is_empty());
    assert_eq!(
        state.rooms,
        vec![test_room("!cached:example.invalid", None)]
    );
    assert_eq!(state.room_list.items, cached_projection.items);
    assert!(matches!(
        state.room_list.readiness,
        crate::state::RoomListReadiness::Loading { generation: 7, .. }
    ));
}

#[test]
fn room_list_bootstrap_does_not_clear_cached_rooms_for_invite_only_provisional_snapshot() {
    let mut state = ready_state();
    state.rooms = (vec![test_room("!cached:example.invalid", None)]).into();
    let cached_rooms = state.rooms.to_vec();
    reduce(
        &mut state,
        AppAction::RoomListUpdated {
            spaces: Vec::new(),
            rooms: (cached_rooms),
        },
    );
    reduce(
        &mut state,
        AppAction::RoomListBootstrapStarted {
            generation: 8,
            source: crate::state::RoomListSource::Live,
        },
    );

    reduce(
        &mut state,
        AppAction::RoomListSnapshotProvisional {
            generation: 8,
            source: crate::state::RoomListSource::Live,
            spaces: Vec::new(),
            rooms: (Vec::new()),
            invites: vec![crate::state::InvitePreview {
                room_id: "!invite:example.invalid".to_owned(),
                display_name: "Invite".to_owned(),
                display_name_placeholder: None,
                avatar: None,
                topic: None,
                inviter_display_name: None,
                inviter_user_id: None,
                is_dm: false,
                is_space: false,
            }],
        },
    );

    assert_eq!(state.rooms[0].room_id, "!cached:example.invalid");
    assert_eq!(state.invites[0].room_id, "!invite:example.invalid");
}

#[test]
fn room_list_bootstrap_accepts_current_authoritative_zero_and_retains_failed_cache() {
    let mut state = ready_state();
    state.rooms = (vec![test_room("!cached:example.invalid", None)]).into();
    let cached_rooms = state.rooms.to_vec();
    reduce(
        &mut state,
        AppAction::RoomListUpdated {
            spaces: Vec::new(),
            rooms: (cached_rooms),
        },
    );
    reduce(
        &mut state,
        AppAction::RoomListBootstrapStarted {
            generation: 11,
            source: crate::state::RoomListSource::Live,
        },
    );
    reduce(
        &mut state,
        AppAction::RoomListSnapshotAuthoritative {
            generation: 11,
            source: crate::state::RoomListSource::Live,
            spaces: Vec::new(),
            rooms: (Vec::new()),
            invites: Vec::new(),
        },
    );
    assert!(state.rooms.is_empty());
    assert!(matches!(
        state.room_list.readiness,
        crate::state::RoomListReadiness::Ready { generation: 11, .. }
    ));

    state.rooms = (vec![test_room("!cached-again:example.invalid", None)]).into();
    let cached_rooms = state.rooms.to_vec();
    reduce(
        &mut state,
        AppAction::RoomListUpdated {
            spaces: Vec::new(),
            rooms: (cached_rooms),
        },
    );
    reduce(
        &mut state,
        AppAction::RoomListBootstrapStarted {
            generation: 12,
            source: crate::state::RoomListSource::Live,
        },
    );
    reduce(
        &mut state,
        AppAction::RoomListBootstrapFailed {
            generation: 12,
            source: crate::state::RoomListSource::Live,
            kind: crate::state::RoomListFailureKind::Connectivity,
        },
    );
    assert_eq!(
        state.rooms,
        vec![test_room("!cached-again:example.invalid", None)]
    );
    assert!(matches!(
        state.room_list.readiness,
        crate::state::RoomListReadiness::Failed { generation: 12, .. }
    ));
}

#[test]
fn room_list_bootstrap_ignores_retired_generation() {
    let mut state = ready_state();
    reduce(
        &mut state,
        AppAction::RoomListBootstrapStarted {
            generation: 3,
            source: crate::state::RoomListSource::Live,
        },
    );
    reduce(
        &mut state,
        AppAction::RoomListSnapshotAuthoritative {
            generation: 3,
            source: crate::state::RoomListSource::Live,
            spaces: Vec::new(),
            rooms: vec![test_room("!current:example.invalid", None)],
            invites: Vec::new(),
        },
    );
    let current_projection = state.room_list.clone();

    reduce(
        &mut state,
        AppAction::RoomListSnapshotAuthoritative {
            generation: 2,
            source: crate::state::RoomListSource::Live,
            spaces: Vec::new(),
            rooms: vec![test_room("!stale:example.invalid", None)],
            invites: Vec::new(),
        },
    );

    assert_eq!(state.rooms[0].room_id, "!current:example.invalid");
    assert_eq!(state.room_list, current_projection);
}

#[test]
fn search_crawler_is_admitted_only_after_authoritative_room_list_readiness() {
    let mut state = ready_state();
    reduce(
        &mut state,
        AppAction::RoomListBootstrapStarted {
            generation: 21,
            source: crate::state::RoomListSource::Live,
        },
    );
    let provisional_effects = reduce(
        &mut state,
        AppAction::RoomListSnapshotProvisional {
            generation: 21,
            source: crate::state::RoomListSource::Live,
            spaces: Vec::new(),
            rooms: vec![test_room("!provisional:example.invalid", None)],
            invites: Vec::new(),
        },
    );
    assert!(
        !provisional_effects
            .iter()
            .any(|effect| matches!(effect, AppEffect::NotifySearchCrawlerRoomsAvailable { .. }))
    );

    let authoritative_effects = reduce(
        &mut state,
        AppAction::RoomListSnapshotAuthoritative {
            generation: 21,
            source: crate::state::RoomListSource::Live,
            spaces: Vec::new(),
            rooms: vec![test_room("!authoritative:example.invalid", None)],
            invites: Vec::new(),
        },
    );
    assert!(
        authoritative_effects
            .iter()
            .any(|effect| matches!(effect, AppEffect::NotifySearchCrawlerRoomsAvailable { .. }))
    );
}

#[test]
fn an_authoritative_room_list_reaches_the_crawler_while_paused_and_when_empty() {
    use crate::state::SearchCrawlerSpeed;

    // Crawling paused at startup: the notification still carries the account's
    // content policy, which governs queries, and the room set to prune.
    let mut state = ready_state();
    state.settings.values.search_crawler.speed = SearchCrawlerSpeed::Paused;
    reduce(
        &mut state,
        AppAction::RoomListBootstrapStarted {
            generation: 22,
            source: crate::state::RoomListSource::Live,
        },
    );
    let effects = reduce(
        &mut state,
        AppAction::RoomListSnapshotAuthoritative {
            generation: 22,
            source: crate::state::RoomListSource::Live,
            spaces: Vec::new(),
            rooms: vec![test_room("!paused:example.invalid", None)],
            invites: Vec::new(),
        },
    );
    assert!(
        effects
            .iter()
            .any(|effect| matches!(effect, AppEffect::NotifySearchCrawlerRoomsAvailable { .. })),
        "a paused crawler still needs the account's content policy and room set"
    );

    // Leaving the last room must reach the crawler too, so its commitment is
    // pruned instead of surviving into the next session.
    reduce(
        &mut state,
        AppAction::RoomListBootstrapStarted {
            generation: 23,
            source: crate::state::RoomListSource::Live,
        },
    );
    let effects = reduce(
        &mut state,
        AppAction::RoomListSnapshotAuthoritative {
            generation: 23,
            source: crate::state::RoomListSource::Live,
            spaces: Vec::new(),
            rooms: (Vec::new()),
            invites: Vec::new(),
        },
    );
    assert!(
        effects
            .iter()
            .any(|effect| matches!(effect, AppEffect::NotifySearchCrawlerRoomsAvailable { .. })),
        "an empty authoritative room list must still reach the crawler"
    );
}

fn latest_event(event_id: &str, timestamp_ms: u64) -> RoomLatestEventSummary {
    RoomLatestEventSummary {
        preview_formulas: Vec::new(),
        event_id: event_id.to_owned(),
        relation_type: None,
        relation_event_id: None,
        thread_root_event_id: None,
        sender_id: Some("@bob:example.invalid".to_owned()),
        sender_label: Some("Bob".to_owned()),
        sender_avatar: None,
        preview: Some("body".to_owned()),
        message_text: None,
        timestamp_ms,
        is_redacted: false,
    }
}

#[test]
fn avatar_thumbnail_updates_rust_owned_snapshots() {
    let mut state = ready_state();
    let mxc_uri = "mxc://example.invalid/avatar";
    state.profile.own.avatar = Some(test_avatar(mxc_uri));
    state.profile.users.insert(
        "@bob:example.invalid".to_owned(),
        UserProfile {
            user_id: "@bob:example.invalid".to_owned(),
            display_name: Some("Bob".to_owned()),
            display_label: "Bob".to_owned(),
            original_display_label: "Bob".to_owned(),
            mention_search_terms: Vec::new(),
            avatar: Some(test_avatar(mxc_uri)),
        },
    );
    state.rooms = (vec![test_room(
        "!room:example.invalid",
        Some(test_avatar(mxc_uri)),
    )])
    .into();
    state.spaces = vec![crate::state::SpaceSummary {
        avatar: Some(test_avatar(mxc_uri)),
        ..test_space("!space:example.invalid")
    }];
    state.invites = vec![crate::state::InvitePreview {
        room_id: "!invite:example.invalid".to_owned(),
        display_name: "Invite".to_owned(),
        display_name_placeholder: None,
        avatar: Some(test_avatar(mxc_uri)),
        topic: None,
        inviter_display_name: None,
        inviter_user_id: None,
        is_dm: false,
        is_space: false,
    }];

    let thumbnail = ready_avatar_thumbnail("avatar");
    let effects = reduce(
        &mut state,
        AppAction::AvatarThumbnailUpdated {
            mxc_uri: mxc_uri.to_owned(),
            thumbnail: thumbnail.clone(),
        },
    );

    assert!(
        effects
            .iter()
            .any(|effect| matches!(effect, AppEffect::EmitUiEvent(UiEvent::ProfileChanged(_))))
    );
    assert!(effects.iter().any(|effect| matches!(
        effect,
        AppEffect::EmitUiEvent(UiEvent::ProfileChanged(change))
            if change.user_ids == vec![
                "@alice:example.invalid".to_owned(),
                "@bob:example.invalid".to_owned()
            ]
    )));
    assert!(effects.contains(&AppEffect::EmitUiEvent(UiEvent::RoomListChanged)));
    assert_eq!(
        state
            .profile
            .own
            .avatar
            .as_ref()
            .map(|avatar| &avatar.thumbnail),
        Some(&thumbnail)
    );
    assert_eq!(
        state
            .profile
            .users
            .get("@bob:example.invalid")
            .and_then(|profile| profile.avatar.as_ref())
            .map(|avatar| &avatar.thumbnail),
        Some(&thumbnail)
    );
    assert_eq!(
        state.rooms[0]
            .avatar
            .as_ref()
            .map(|avatar| &avatar.thumbnail),
        Some(&thumbnail)
    );
    assert_eq!(
        state.spaces[0]
            .avatar
            .as_ref()
            .map(|avatar| &avatar.thumbnail),
        Some(&thumbnail)
    );
    assert_eq!(
        state.invites[0]
            .avatar
            .as_ref()
            .map(|avatar| &avatar.thumbnail),
        Some(&thumbnail)
    );
}

#[test]
fn avatar_thumbnail_update_invalidates_live_receipt_reader_dependencies() {
    let mut state = ready_state();
    let mxc_uri = "mxc://example.invalid/live-reader";
    state.live_signals.rooms.insert(
        "!room:example.invalid".to_owned(),
        RoomLiveSignals {
            receipts_by_event: [(
                "$event:example.invalid".to_owned(),
                LiveEventReceiptSummary {
                    readers: vec![LiveReadReceipt {
                        user_id: "@bob:example.invalid".to_owned(),
                        display_name: Some("Bob".to_owned()),
                        original_display_label: "Bob".to_owned(),
                        avatar: Some(test_avatar(mxc_uri)),
                        timestamp_ms: Some(1),
                    }],
                    total_count: 1,
                    overflow_count: 0,
                },
            )]
            .into(),
            ..RoomLiveSignals::default()
        },
    );

    let effects = reduce(
        &mut state,
        AppAction::AvatarThumbnailUpdated {
            mxc_uri: mxc_uri.to_owned(),
            thumbnail: ready_avatar_thumbnail("live-reader"),
        },
    );

    assert!(effects.iter().any(|effect| matches!(
        effect,
        AppEffect::EmitUiEvent(UiEvent::ProfileChanged(change))
            if change.user_ids == vec!["@bob:example.invalid".to_owned()]
    )));
    assert!(effects.contains(&AppEffect::EmitUiEvent(UiEvent::LiveSignalsChanged)));
}

#[test]
fn room_list_updates_preserve_downloaded_avatar_thumbnails() {
    let mut state = ready_state();
    let mxc_uri = "mxc://example.invalid/avatar";
    let thumbnail = ready_avatar_thumbnail("preserved");
    state.rooms = (vec![test_room(
        "!room:example.invalid",
        Some(AvatarImage {
            mxc_uri: mxc_uri.to_owned(),
            thumbnail: thumbnail.clone(),
        }),
    )])
    .into();

    let effects = reduce(
        &mut state,
        AppAction::RoomListUpdated {
            spaces: Vec::new(),
            rooms: vec![test_room(
                "!room:example.invalid",
                Some(test_avatar(mxc_uri)),
            )],
        },
    );

    assert!(effects.contains(&AppEffect::EmitUiEvent(UiEvent::RoomListChanged)));
    assert_eq!(
        state.rooms[0]
            .avatar
            .as_ref()
            .map(|avatar| &avatar.thumbnail),
        Some(&thumbnail)
    );
}

#[test]
fn bounded_live_receipt_summary_preserves_exact_total() {
    let mut state = ready_state();
    let readers = (0..3)
        .map(|index| LiveReadReceipt {
            user_id: format!("@reader-{index}:example.invalid"),
            display_name: None,
            original_display_label: String::new(),
            avatar: None,
            timestamp_ms: Some(index),
        })
        .collect();

    reduce(
        &mut state,
        AppAction::LiveRoomReceiptSummariesUpdated {
            room_id: "!room:example.invalid".to_owned(),
            scope: crate::state::ReceiptScope::Main,
            scoped_event_ids: Vec::new(),
            receipts_by_event: vec![LiveEventReceiptSummaryUpdate {
                event_id: "$event:example.invalid".to_owned(),
                readers,
                total_count: 5,
            }],
        },
    );

    let summary = &state.live_signals.rooms["!room:example.invalid"].receipts_by_event["$event:example.invalid"];
    assert_eq!(summary.readers.len(), 3);
    assert_eq!(summary.total_count, 5);
    assert_eq!(summary.overflow_count, 2);
}

#[test]
fn live_signal_actions_update_rust_owned_state() {
    let mut state = ready_state();

    let effects = reduce(
        &mut state,
        AppAction::LiveRoomReceiptsWindowReconciled {
            room_id: "!room:example.invalid".to_owned(),
            scope: crate::state::ReceiptScope::Main,
            scoped_event_ids: Vec::new(),
            receipts_by_event: vec![LiveEventReceipts {
                event_id: "$event:example.invalid".to_owned(),
                receipts: vec![LiveReadReceipt {
                    user_id: "@bob:example.invalid".to_owned(),
                    display_name: None,
                    original_display_label: String::new(),
                    avatar: None,
                    timestamp_ms: Some(1_234),
                }],
            }],
        },
    );

    assert_eq!(
        effects,
        vec![AppEffect::EmitUiEvent(UiEvent::LiveSignalsChanged)]
    );
    assert_eq!(
        state.live_signals.rooms.get("!room:example.invalid"),
        Some(&RoomLiveSignals {
            receipts_by_event: [(
                "$event:example.invalid".to_owned(),
                LiveEventReceiptSummary {
                    readers: vec![LiveReadReceipt {
                        user_id: "@bob:example.invalid".to_owned(),
                        display_name: Some("bob".to_owned()),
                        original_display_label: "bob".to_owned(),
                        avatar: None,
                        timestamp_ms: Some(1_234),
                    }],
                    total_count: 1,
                    overflow_count: 0,
                },
            )]
            .into(),
            focused_receipts_by_event: Default::default(),
            thread_receipts_by_event: Default::default(),
            fully_read_event_id: None,
            typing_user_ids: Vec::new(),
            typing_users: Vec::new(),
        })
    );

    let effects = reduce(
        &mut state,
        AppAction::FullyReadMarkerUpdated {
            room_id: "!room:example.invalid".to_owned(),
            event_id: Some("$event:example.invalid".to_owned()),
        },
    );

    assert_eq!(
        effects,
        vec![AppEffect::EmitUiEvent(UiEvent::LiveSignalsChanged)]
    );
    assert_eq!(
        state
            .live_signals
            .rooms
            .get("!room:example.invalid")
            .and_then(|room| room.fully_read_event_id.as_deref()),
        Some("$event:example.invalid")
    );

    let mut unread_room = test_room("!room:example.invalid", None);
    unread_room.unread_count = 3;
    unread_room.notification_count = 2;
    unread_room.highlight_count = 1;
    unread_room.marked_unread = true;
    state.rooms = (vec![unread_room]).into();

    let effects = reduce(
        &mut state,
        AppAction::FullyReadMarkerUpdated {
            room_id: "!room:example.invalid".to_owned(),
            event_id: Some("$event-2:example.invalid".to_owned()),
        },
    );

    assert_eq!(
        effects,
        vec![AppEffect::EmitUiEvent(UiEvent::LiveSignalsChanged)]
    );
    let room = state
        .rooms
        .iter()
        .find(|room| room.room_id == "!room:example.invalid")
        .expect("room summary should exist");
    assert_eq!(room.unread_count, 3);
    assert_eq!(room.notification_count, 2);
    assert_eq!(room.highlight_count, 1);
    assert!(room.marked_unread);

    let effects = reduce(
        &mut state,
        AppAction::TypingUsersUpdated {
            room_id: "!room:example.invalid".to_owned(),
            user_ids: vec![
                "@carol:example.invalid".to_owned(),
                "@bob:example.invalid".to_owned(),
                "@bob:example.invalid".to_owned(),
            ],
        },
    );

    assert_eq!(
        effects,
        vec![AppEffect::EmitUiEvent(UiEvent::LiveSignalsChanged)]
    );
    assert_eq!(
        state
            .live_signals
            .rooms
            .get("!room:example.invalid")
            .map(|room| room.typing_user_ids.clone()),
        Some(vec![
            "@bob:example.invalid".to_owned(),
            "@carol:example.invalid".to_owned(),
        ])
    );

    let effects = reduce(
        &mut state,
        AppAction::PresenceUpdated {
            user_id: "@bob:example.invalid".to_owned(),
            presence: PresenceKind::Away,
        },
    );

    assert_eq!(
        effects,
        vec![AppEffect::EmitUiEvent(UiEvent::LiveSignalsChanged)]
    );
    assert_eq!(
        state.live_signals.presence.get("@bob:example.invalid"),
        Some(&PresenceKind::Away)
    );
}

#[test]
fn room_list_update_does_not_reintroduce_stale_unread_after_fully_read_marker() {
    let mut state = ready_state();
    let latest_event = latest_event("$latest:example.invalid", 42);
    let mut room = test_room("!room:example.invalid", None);
    room.latest_event = Some(latest_event.clone());
    room.recency_stamp = Some(42);
    state.rooms = (vec![room]).into();

    reduce(
        &mut state,
        AppAction::FullyReadMarkerUpdated {
            room_id: "!room:example.invalid".to_owned(),
            event_id: Some("$latest:example.invalid".to_owned()),
        },
    );
    reduce(
        &mut state,
        AppAction::RoomMarkedAsReadSucceeded {
            request_id: 7,
            room_id: "!room:example.invalid".to_owned(),
        },
    );

    let mut stale_room = test_room("!room:example.invalid", None);
    stale_room.unread_count = 2;
    stale_room.notification_count = 2;
    stale_room.highlight_count = 1;
    stale_room.marked_unread = true;
    stale_room.latest_event = Some(latest_event);
    stale_room.recency_stamp = Some(42);
    reduce(
        &mut state,
        AppAction::RoomListUpdated {
            spaces: Vec::new(),
            rooms: vec![stale_room],
        },
    );

    let room = state
        .rooms
        .iter()
        .find(|room| room.room_id == "!room:example.invalid")
        .expect("room summary should exist");
    assert_eq!(room.unread_count, 0);
    assert_eq!(room.notification_count, 0);
    assert_eq!(room.highlight_count, 0);
    assert!(!room.marked_unread);
}

#[test]
fn room_list_update_suppresses_stale_unread_when_read_marker_event_differs_from_latest_event() {
    let mut state = ready_state();
    let latest_event = latest_event("$room-summary-latest:example.invalid", 42);
    let mut room = test_room("!room:example.invalid", None);
    room.latest_event = Some(latest_event.clone());
    room.recency_stamp = Some(42);
    state.rooms = (vec![room]).into();

    reduce(
        &mut state,
        AppAction::FullyReadMarkerUpdated {
            room_id: "!room:example.invalid".to_owned(),
            event_id: Some("$visible-read-event:example.invalid".to_owned()),
        },
    );
    reduce(
        &mut state,
        AppAction::RoomMarkedAsReadSucceeded {
            request_id: 7,
            room_id: "!room:example.invalid".to_owned(),
        },
    );

    let mut stale_room = test_room("!room:example.invalid", None);
    stale_room.unread_count = 1;
    stale_room.notification_count = 1;
    stale_room.latest_event = Some(latest_event);
    stale_room.recency_stamp = Some(42);
    reduce(
        &mut state,
        AppAction::RoomListUpdated {
            spaces: Vec::new(),
            rooms: vec![stale_room],
        },
    );

    let room = state
        .rooms
        .iter()
        .find(|room| room.room_id == "!room:example.invalid")
        .expect("room summary should exist");
    assert_eq!(room.unread_count, 0);
    assert_eq!(room.notification_count, 0);
}

#[test]
fn room_list_update_preserves_unread_when_latest_event_changes_after_local_read() {
    let mut state = ready_state();
    let mut room = test_room("!room:example.invalid", None);
    room.latest_event = Some(latest_event("$old-latest:example.invalid", 42));
    room.recency_stamp = Some(42);
    state.rooms = (vec![room]).into();

    reduce(
        &mut state,
        AppAction::FullyReadMarkerUpdated {
            room_id: "!room:example.invalid".to_owned(),
            event_id: Some("$visible-read-event:example.invalid".to_owned()),
        },
    );
    reduce(
        &mut state,
        AppAction::RoomMarkedAsReadSucceeded {
            request_id: 7,
            room_id: "!room:example.invalid".to_owned(),
        },
    );

    let mut new_unread_room = test_room("!room:example.invalid", None);
    new_unread_room.unread_count = 1;
    new_unread_room.notification_count = 1;
    new_unread_room.latest_event = Some(latest_event("$new-latest:example.invalid", 43));
    new_unread_room.recency_stamp = Some(43);
    reduce(
        &mut state,
        AppAction::RoomListUpdated {
            spaces: Vec::new(),
            rooms: vec![new_unread_room],
        },
    );

    let room = state
        .rooms
        .iter()
        .find(|room| room.room_id == "!room:example.invalid")
        .expect("room summary should exist");
    assert_eq!(room.unread_count, 1);
    assert_eq!(room.notification_count, 1);
}

#[test]
fn room_list_update_keeps_a_new_message_unread_after_it_was_first_observed_without_counts() {
    // #1683: the room list can report a newer latest event before the SDK has
    // counted it. That zero is not a local read of the new event, so the count
    // that follows for the same event is new information, not a stale snapshot.
    let mut state = ready_state();
    let mut room = test_room("!room:example.invalid", None);
    room.latest_event = Some(latest_event("$read:example.invalid", 42));
    room.recency_stamp = Some(42);
    room.unread_count = 1;
    room.notification_count = 1;
    state.rooms = (vec![room]).into();
    reduce(
        &mut state,
        AppAction::FullyReadMarkerUpdated {
            room_id: "!room:example.invalid".to_owned(),
            event_id: Some("$read:example.invalid".to_owned()),
        },
    );
    reduce(
        &mut state,
        AppAction::RoomMarkedAsReadSucceeded {
            request_id: 7,
            room_id: "!room:example.invalid".to_owned(),
        },
    );

    for unread in [0, 1] {
        let mut new_message = test_room("!room:example.invalid", None);
        new_message.latest_event = Some(latest_event("$new:example.invalid", 43));
        new_message.recency_stamp = Some(43);
        new_message.unread_count = unread;
        new_message.notification_count = unread;
        reduce(
            &mut state,
            AppAction::RoomListUpdated {
                spaces: Vec::new(),
                rooms: vec![new_message],
            },
        );
    }

    let room = state
        .rooms
        .iter()
        .find(|room| room.room_id == "!room:example.invalid")
        .expect("room summary should exist");
    assert_eq!(room.unread_count, 1);
    assert_eq!(room.notification_count, 1);
}

#[test]
fn room_list_update_refreshes_native_attention_badge_without_initial_sync_sound_candidate() {
    let mut state = ready_state();
    let mut unread_room = test_room("!room:example.invalid", None);
    unread_room.unread_count = 3;
    unread_room.notification_count = 3;
    unread_room.highlight_count = 1;
    unread_room.latest_event = Some(latest_event("$observed:example.invalid", 42));

    let effects = reduce(
        &mut state,
        AppAction::RoomListUpdated {
            spaces: Vec::new(),
            rooms: vec![unread_room],
        },
    );

    assert!(effects.contains(&AppEffect::EmitUiEvent(UiEvent::NativeAttentionChanged)));
    assert_eq!(state.native_attention.summary.unread_count, 3);
    assert_eq!(state.native_attention.summary.badge_count, 3);
    assert_eq!(state.native_attention.summary.highlight_count, 1);
    assert_eq!(state.native_attention.summary.candidate, None);
    assert_eq!(
        state.native_attention.dispatch,
        crate::state::NativeAttentionDispatchState::Idle
    );
}

#[test]
fn room_list_update_creates_native_attention_candidate_for_live_unread_in_other_room() {
    let mut state = ready_state();
    state.navigation.active_room_id = Some("!active:example.invalid".to_owned());

    let active_room = test_room("!active:example.invalid", None);
    let quiet_room = test_room("!other:example.invalid", None);
    reduce(
        &mut state,
        AppAction::RoomListUpdated {
            spaces: Vec::new(),
            rooms: vec![active_room, quiet_room],
        },
    );

    let active_room = test_room("!active:example.invalid", None);
    let mut other_room = test_room("!other:example.invalid", None);
    other_room.unread_count = 1;
    other_room.notification_count = 1;
    other_room.latest_event = Some(latest_event("$new:example.invalid", 43));
    other_room.recency_stamp = Some(43);

    let effects = reduce(
        &mut state,
        AppAction::RoomListUpdated {
            spaces: Vec::new(),
            rooms: vec![active_room, other_room],
        },
    );

    assert!(effects.contains(&AppEffect::EmitUiEvent(UiEvent::NativeAttentionChanged)));
    assert_eq!(state.native_attention.summary.unread_count, 1);
    assert_eq!(state.native_attention.summary.badge_count, 1);
    assert_eq!(
        state.native_attention.summary.candidate,
        Some(crate::state::NativeAttentionCandidate {
            room_display_name: "!other:example.invalid".to_owned(),
            kind: crate::state::RoomAttentionKind::Message,
            unread_count: 1,
            highlight_count: 0,
        })
    );
    assert_eq!(
        state.native_attention.dispatch,
        crate::state::NativeAttentionDispatchState::Idle
    );
}

#[test]
fn room_list_update_suppresses_native_attention_candidate_for_live_unread_in_active_room() {
    let mut state = ready_state();
    state.navigation.active_room_id = Some("!active:example.invalid".to_owned());

    reduce(
        &mut state,
        AppAction::RoomListUpdated {
            spaces: Vec::new(),
            rooms: vec![test_room("!active:example.invalid", None)],
        },
    );

    let mut active_room = test_room("!active:example.invalid", None);
    active_room.unread_count = 2;
    active_room.notification_count = 2;
    active_room.latest_event = Some(latest_event("$active-new:example.invalid", 44));
    active_room.recency_stamp = Some(44);

    let effects = reduce(
        &mut state,
        AppAction::RoomListUpdated {
            spaces: Vec::new(),
            rooms: vec![active_room],
        },
    );

    assert!(effects.contains(&AppEffect::EmitUiEvent(UiEvent::NativeAttentionChanged)));
    assert_eq!(state.native_attention.summary.unread_count, 2);
    assert_eq!(state.native_attention.summary.badge_count, 2);
    assert_eq!(state.native_attention.summary.candidate, None);
    assert_eq!(
        state.native_attention.dispatch,
        crate::state::NativeAttentionDispatchState::Suppressed {
            reason: crate::state::NativeAttentionSuppressionReason::WindowFocused,
        }
    );
}

#[test]
fn unfocused_active_room_live_unread_creates_native_attention_candidate() {
    let mut state = ready_state();
    state.navigation.active_room_id = Some("!active:example.invalid".to_owned());

    reduce(
        &mut state,
        AppAction::RoomListUpdated {
            spaces: Vec::new(),
            rooms: vec![test_room("!active:example.invalid", None)],
        },
    );
    reduce(
        &mut state,
        AppAction::NativeWindowFocusChanged {
            focused: false,
            observation_generation: 1,
        },
    );

    let mut active_room = test_room("!active:example.invalid", None);
    active_room.unread_count = 2;
    active_room.notification_count = 2;
    active_room.latest_event = Some(latest_event("$active-new:example.invalid", 44));
    active_room.recency_stamp = Some(44);

    let effects = reduce(
        &mut state,
        AppAction::RoomListUpdated {
            spaces: Vec::new(),
            rooms: vec![active_room],
        },
    );

    assert!(effects.contains(&AppEffect::EmitUiEvent(UiEvent::NativeAttentionChanged)));
    assert_eq!(state.native_attention.summary.badge_count, 2);
    assert_eq!(
        state.native_attention.summary.candidate,
        Some(crate::state::NativeAttentionCandidate {
            room_display_name: "!active:example.invalid".to_owned(),
            kind: crate::state::RoomAttentionKind::Message,
            unread_count: 2,
            highlight_count: 0,
        })
    );
    assert_eq!(
        state.native_attention.dispatch,
        crate::state::NativeAttentionDispatchState::Idle
    );
}

#[test]
fn focus_change_does_not_replay_existing_native_attention_candidate() {
    let mut state = ready_state();
    state.navigation.active_room_id = Some("!active:example.invalid".to_owned());

    reduce(
        &mut state,
        AppAction::RoomListUpdated {
            spaces: Vec::new(),
            rooms: vec![
                test_room("!active:example.invalid", None),
                test_room("!other:example.invalid", None),
            ],
        },
    );

    let mut other_room = test_room("!other:example.invalid", None);
    other_room.unread_count = 1;
    other_room.notification_count = 1;
    other_room.latest_event = Some(latest_event("$other-new:example.invalid", 45));
    other_room.recency_stamp = Some(45);
    reduce(
        &mut state,
        AppAction::RoomListUpdated {
            spaces: Vec::new(),
            rooms: vec![test_room("!active:example.invalid", None), other_room],
        },
    );
    assert!(state.native_attention.summary.candidate.is_some());

    let unread_count = state.native_attention.summary.unread_count;
    let badge_count = state.native_attention.summary.badge_count;
    reduce(
        &mut state,
        AppAction::NativeWindowFocusChanged {
            focused: false,
            observation_generation: 1,
        },
    );
    reduce(
        &mut state,
        AppAction::NativeWindowFocusChanged {
            focused: true,
            observation_generation: 2,
        },
    );

    assert_eq!(
        state.native_attention.summary.unread_count, unread_count,
        "focus changes must preserve unread totals"
    );
    assert_eq!(
        state.native_attention.summary.badge_count, badge_count,
        "focus changes must preserve badge totals"
    );
    assert_eq!(state.native_attention.summary.candidate, None);
    assert_eq!(
        state.native_attention.dispatch,
        crate::state::NativeAttentionDispatchState::Idle
    );
}

#[test]
fn native_window_focus_generation_rejects_stale_async_delivery() {
    let mut state = ready_state();

    reduce(
        &mut state,
        AppAction::NativeWindowFocusChanged {
            focused: false,
            observation_generation: 1,
        },
    );
    reduce(
        &mut state,
        AppAction::NativeWindowFocusChanged {
            focused: true,
            observation_generation: 3,
        },
    );
    reduce(
        &mut state,
        AppAction::NativeWindowFocusChanged {
            focused: false,
            observation_generation: 2,
        },
    );

    assert!(state.native_attention_context.window_focused);
    assert_eq!(
        state
            .native_attention_context
            .window_focus_observation_generation,
        3
    );
}

#[test]
fn live_signals_clear_with_session_views() {
    let mut state = ready_state();
    state.live_signals.rooms.insert(
        "!room:example.invalid".to_owned(),
        RoomLiveSignals {
            fully_read_event_id: Some("$event:example.invalid".to_owned()),
            ..RoomLiveSignals::default()
        },
    );
    state
        .live_signals
        .presence
        .insert("@bob:example.invalid".to_owned(), PresenceKind::Online);

    let effects = reduce(&mut state, AppAction::LogoutRequested);

    assert!(state.live_signals.rooms.is_empty());
    assert!(state.live_signals.presence.is_empty());
    assert!(
        effects
            .iter()
            .any(|effect| matches!(effect, AppEffect::EmitUiEvent(UiEvent::LiveSignalsChanged)))
    );
}

#[test]
fn live_read_receipts_project_reader_profiles_order_and_overflow() {
    let mut state = ready_state();
    state.profile.users.insert(
        "@alice:example.invalid".to_owned(),
        UserProfile {
            user_id: "@alice:example.invalid".to_owned(),
            display_name: Some("Alice".to_owned()),
            display_label: String::new(),
            original_display_label: String::new(),
            mention_search_terms: Vec::new(),
            avatar: Some(AvatarImage {
                mxc_uri: "mxc://example.invalid/alice".to_owned(),
                thumbnail: AvatarThumbnailState::NotRequested,
            }),
        },
    );
    state.profile.users.insert(
        "@bob:example.invalid".to_owned(),
        UserProfile {
            user_id: "@bob:example.invalid".to_owned(),
            display_name: Some("Bob".to_owned()),
            display_label: String::new(),
            original_display_label: String::new(),
            mention_search_terms: Vec::new(),
            avatar: Some(AvatarImage {
                mxc_uri: "mxc://example.invalid/bob".to_owned(),
                thumbnail: AvatarThumbnailState::NotRequested,
            }),
        },
    );
    state.profile.users.insert(
        "@carol:example.invalid".to_owned(),
        UserProfile {
            user_id: "@carol:example.invalid".to_owned(),
            display_name: Some("Carol".to_owned()),
            display_label: String::new(),
            original_display_label: String::new(),
            mention_search_terms: Vec::new(),
            avatar: None,
        },
    );

    let effects = reduce(
        &mut state,
        AppAction::LiveRoomReceiptsWindowReconciled {
            room_id: "!room:example.invalid".to_owned(),
            scope: crate::state::ReceiptScope::Main,
            scoped_event_ids: Vec::new(),
            receipts_by_event: vec![LiveEventReceipts {
                event_id: "$event:example.invalid".to_owned(),
                receipts: vec![
                    LiveReadReceipt {
                        user_id: "@alice:example.invalid".to_owned(),
                        display_name: None,
                        original_display_label: String::new(),
                        avatar: None,
                        timestamp_ms: Some(1_000),
                    },
                    LiveReadReceipt {
                        user_id: "@bob:example.invalid".to_owned(),
                        display_name: None,
                        original_display_label: String::new(),
                        avatar: None,
                        timestamp_ms: Some(3_000),
                    },
                    LiveReadReceipt {
                        user_id: "@carol:example.invalid".to_owned(),
                        display_name: None,
                        original_display_label: String::new(),
                        avatar: None,
                        timestamp_ms: Some(2_000),
                    },
                    LiveReadReceipt {
                        user_id: "@dana:example.invalid".to_owned(),
                        display_name: Some("Dana".to_owned()),
                        original_display_label: String::new(),
                        avatar: None,
                        timestamp_ms: Some(4_000),
                    },
                    LiveReadReceipt {
                        user_id: "@alice:example.invalid".to_owned(),
                        display_name: None,
                        original_display_label: String::new(),
                        avatar: None,
                        timestamp_ms: Some(5_000),
                    },
                ],
            }],
        },
    );

    assert_eq!(
        effects,
        vec![AppEffect::EmitUiEvent(UiEvent::LiveSignalsChanged)]
    );
    let summary = state
        .live_signals
        .rooms
        .get("!room:example.invalid")
        .and_then(|room| room.receipts_by_event.get("$event:example.invalid"))
        .expect("receipt projection");
    // The session user (@alice) is excluded from the readers list — own
    // receipts must never appear in the displayed readers or affect counts.
    assert_eq!(summary.total_count, 3);
    assert_eq!(summary.overflow_count, 0);
    assert_eq!(
        summary
            .readers
            .iter()
            .map(|receipt| (
                receipt.user_id.as_str(),
                receipt.display_name.as_deref(),
                receipt.timestamp_ms,
                receipt
                    .avatar
                    .as_ref()
                    .map(|avatar| avatar.mxc_uri.as_str()),
            ))
            .collect::<Vec<_>>(),
        vec![
            ("@dana:example.invalid", Some("Dana"), Some(4_000), None),
            (
                "@bob:example.invalid",
                Some("Bob"),
                Some(3_000),
                Some("mxc://example.invalid/bob"),
            ),
            ("@carol:example.invalid", Some("Carol"), Some(2_000), None),
        ]
    );
}

#[test]
fn media_download_updated_stores_state_for_active_room() {
    let mut state = ready_state();
    state.timeline.room_id = Some("!r:example.invalid".to_owned());

    let effects = reduce(
        &mut state,
        AppAction::MediaDownloadUpdated {
            room_id: "!r:example.invalid".to_owned(),
            event_id: "$ev:example.invalid".to_owned(),
            state: TimelineMediaDownloadState::Pending {
                progress: Some(MediaTransferProgress {
                    current: 3,
                    total: 10,
                }),
            },
        },
    );

    assert_eq!(
        effects,
        vec![AppEffect::EmitUiEvent(UiEvent::TimelineChanged {
            room_id: "!r:example.invalid".to_owned(),
        })]
    );
    assert_eq!(state.timeline.media_downloads.len(), 1);
    let download = state
        .timeline
        .media_downloads
        .get("$ev:example.invalid")
        .expect("download entry");
    assert!(matches!(
        download,
        TimelineMediaDownloadState::Pending {
            progress: Some(MediaTransferProgress {
                current: 3,
                total: 10
            })
        }
    ));
}

#[test]
fn media_download_failed_does_not_replace_ready_media_for_active_room() {
    let mut state = ready_state();
    state.timeline.room_id = Some("!r:example.invalid".to_owned());
    state.timeline.media_downloads.insert(
        "$ev:example.invalid".to_owned(),
        TimelineMediaDownloadState::Ready {
            source_ref: "download/1234567890123456/6543210987654321".to_owned(),
            width: Some(100),
            height: Some(80),
            mime_type: Some("image/png".to_owned()),
        },
    );

    let effects = reduce(
        &mut state,
        AppAction::MediaDownloadUpdated {
            room_id: "!r:example.invalid".to_owned(),
            event_id: "$ev:example.invalid".to_owned(),
            state: TimelineMediaDownloadState::Failed {
                failure_kind: OperationFailureKind::Sdk,
            },
        },
    );

    assert_eq!(
        effects,
        vec![AppEffect::EmitUiEvent(UiEvent::TimelineChanged {
            room_id: "!r:example.invalid".to_owned(),
        })]
    );
    assert_eq!(
        state.timeline.media_downloads.get("$ev:example.invalid"),
        Some(&TimelineMediaDownloadState::Ready {
            source_ref: "download/1234567890123456/6543210987654321".to_owned(),
            width: Some(100),
            height: Some(80),
            mime_type: Some("image/png".to_owned()),
        })
    );
}

#[test]
fn reply_quote_thumbnail_updates_are_keyed_by_the_quoted_event() {
    let mut state = ready_state();
    state.timeline.room_id = Some("!r:example.invalid".to_owned());

    let effects = reduce(
        &mut state,
        AppAction::ReplyQuoteThumbnailUpdated {
            room_id: "!r:example.invalid".to_owned(),
            quoted_event_id: "$picture:example.invalid".to_owned(),
            state: TimelineMediaDownloadState::Ready {
                source_ref: "download/1234567890123456/6543210987654321/96x96".to_owned(),
                width: Some(96),
                height: Some(96),
                mime_type: Some("image/jpeg".to_owned()),
            },
        },
    );

    assert_eq!(
        effects,
        vec![AppEffect::EmitUiEvent(UiEvent::TimelineChanged {
            room_id: "!r:example.invalid".to_owned(),
        })]
    );
    assert!(state.timeline.media_downloads.is_empty());
    assert_eq!(
        state
            .timeline
            .reply_quote_thumbnails
            .get("$picture:example.invalid"),
        Some(&TimelineMediaDownloadState::Ready {
            source_ref: "download/1234567890123456/6543210987654321/96x96".to_owned(),
            width: Some(96),
            height: Some(96),
            mime_type: Some("image/jpeg".to_owned()),
        })
    );
}

#[test]
fn a_failed_reply_quote_thumbnail_never_replaces_a_ready_one() {
    let mut state = ready_state();
    state.timeline.room_id = Some("!r:example.invalid".to_owned());
    state.timeline.reply_quote_thumbnails.insert(
        "$picture:example.invalid".to_owned(),
        TimelineMediaDownloadState::Ready {
            source_ref: "download/1234567890123456/6543210987654321/96x96".to_owned(),
            width: Some(96),
            height: Some(96),
            mime_type: Some("image/jpeg".to_owned()),
        },
    );

    reduce(
        &mut state,
        AppAction::ReplyQuoteThumbnailUpdated {
            room_id: "!r:example.invalid".to_owned(),
            quoted_event_id: "$picture:example.invalid".to_owned(),
            state: TimelineMediaDownloadState::Failed {
                failure_kind: OperationFailureKind::Network,
            },
        },
    );

    assert!(matches!(
        state
            .timeline
            .reply_quote_thumbnails
            .get("$picture:example.invalid"),
        Some(TimelineMediaDownloadState::Ready { .. })
    ));
}

#[test]
fn a_cleared_reply_quote_thumbnail_removes_its_state() {
    let mut state = ready_state();
    state.timeline.room_id = Some("!r:example.invalid".to_owned());
    state.timeline.reply_quote_thumbnails.insert(
        "$picture:example.invalid".to_owned(),
        TimelineMediaDownloadState::Ready {
            source_ref: "download/1234567890123456/6543210987654321/96x96".to_owned(),
            width: Some(96),
            height: Some(96),
            mime_type: Some("image/jpeg".to_owned()),
        },
    );

    reduce(
        &mut state,
        AppAction::ReplyQuoteThumbnailUpdated {
            room_id: "!r:example.invalid".to_owned(),
            quoted_event_id: "$picture:example.invalid".to_owned(),
            state: TimelineMediaDownloadState::NotRequested,
        },
    );

    assert!(
        !state
            .timeline
            .reply_quote_thumbnails
            .contains_key("$picture:example.invalid")
    );
}

#[test]
fn media_download_updated_ignored_for_inactive_room() {
    let mut state = ready_state();
    state.timeline.room_id = Some("!r:example.invalid".to_owned());

    let effects = reduce(
        &mut state,
        AppAction::MediaDownloadUpdated {
            room_id: "!other:example.invalid".to_owned(),
            event_id: "$ev:example.invalid".to_owned(),
            state: TimelineMediaDownloadState::Ready {
                source_ref: "download/1234567890123456/6543210987654321".to_owned(),
                width: Some(100),
                height: Some(100),
                mime_type: Some("image/png".to_owned()),
            },
        },
    );

    assert!(effects.is_empty());
    assert!(state.timeline.media_downloads.is_empty());
}

#[test]
fn media_download_updated_ignored_without_ready_session() {
    let mut state = AppState::default();
    state.timeline.room_id = Some("!r:example.invalid".to_owned());

    let effects = reduce(
        &mut state,
        AppAction::MediaDownloadUpdated {
            room_id: "!r:example.invalid".to_owned(),
            event_id: "$ev:example.invalid".to_owned(),
            state: TimelineMediaDownloadState::Failed {
                failure_kind: OperationFailureKind::Network,
            },
        },
    );

    assert!(effects.is_empty());
    assert!(state.timeline.media_downloads.is_empty());
}

/// #1259: the SDK thread-cache unread value stamps the Threads-list row and clears.
#[test]
fn thread_unread_observation_stamps_the_threads_list_row() {
    fn row() -> crate::state::ThreadsListItem {
        crate::state::ThreadsListItem {
            root_preview_formulas: Vec::new(),
            latest_preview_formulas: Vec::new(),
            room_id: "!r:example.invalid".to_owned(),
            root_event_id: "$root:example.invalid".to_owned(),
            root_sender: "@alice:example.invalid".to_owned(),
            root_sender_label: Some("Alice".to_owned()),
            root_body_preview: Some("Root".to_owned()),
            root_timestamp_ms: Some(1_700_000_000_000),
            latest_event_id: Some("$reply:example.invalid".to_owned()),
            latest_sender: Some("@bob:example.invalid".to_owned()),
            latest_sender_label: Some("Bob".to_owned()),
            latest_body_preview: Some("Reply".to_owned()),
            latest_timestamp_ms: Some(1_700_000_100_000),
            reply_count: 1,
            unread_count: 0,
        }
    }

    let mut state = ready_state();
    state.rooms = (vec![test_room("!r:example.invalid", None)]).into();
    reduce(
        &mut state,
        AppAction::OpenThreadsList {
            request_id: 1,
            room_id: "home".to_owned(),
        },
    );
    reduce(
        &mut state,
        AppAction::ThreadsListOpened {
            request_id: 1,
            room_id: "home".to_owned(),
            items: vec![row()],
            end_reached: true,
        },
    );
    reduce(
        &mut state,
        AppAction::ThreadUnreadObserved {
            room_id: "!r:example.invalid".to_owned(),
            root_event_id: "$root:example.invalid".to_owned(),
            unread: 2,
            highlight: 0,
        },
    );
    let unread = |state: &AppState| match &state.threads_list {
        crate::state::ThreadsListState::Open { items, .. } => items[0].unread_count,
        _ => panic!("threads list should be open"),
    };
    assert_eq!(unread(&state), 2);

    reduce(
        &mut state,
        AppAction::ThreadUnreadObserved {
            room_id: "!r:example.invalid".to_owned(),
            root_event_id: "$root:example.invalid".to_owned(),
            unread: 0,
            highlight: 0,
        },
    );
    assert_eq!(unread(&state), 0);
}

#[path = "tests/native_attention_agent_role.rs"]
mod native_attention_agent_role;

#[path = "tests/native_attention_alert_identity.rs"]
mod native_attention_alert_identity;

#[path = "tests/native_attention_candidate_lifetime.rs"]
mod native_attention_candidate_lifetime;

#[path = "tests/native_attention_mark_read.rs"]
mod native_attention_mark_read;

#[path = "tests/room_read_boundary_settlement.rs"]
mod room_read_boundary_settlement;

/// Element (Web and X) orders Spaces without `m.space_order` by room ID; the
/// room-list arrival order (activity) must not decide the rail order.
#[test]
fn spaces_without_an_order_follow_room_id_not_arrival_order() {
    let mut state = ready_state();

    reduce(
        &mut state,
        AppAction::RoomListUpdated {
            spaces: vec![
                test_space("!space-b:example.invalid"),
                test_space("!space-a:example.invalid"),
            ],
            rooms: (Vec::new()),
        },
    );

    assert_eq!(
        state
            .spaces
            .iter()
            .map(|space| space.space_id.as_str())
            .collect::<Vec<_>>(),
        vec!["!space-a:example.invalid", "!space-b:example.invalid"]
    );
}

fn test_space_with_order(space_id: &str, order: Option<&str>) -> crate::state::SpaceSummary {
    crate::state::SpaceSummary {
        order: order.map(str::to_owned),
        ..test_space(space_id)
    }
}

fn space_ids(state: &AppState) -> Vec<&str> {
    state
        .spaces
        .iter()
        .map(|space| space.space_id.as_str())
        .collect()
}

#[test]
fn room_list_updates_sort_spaces_by_order_then_room_id() {
    let mut state = ready_state();

    reduce(
        &mut state,
        AppAction::RoomListUpdated {
            spaces: vec![
                test_space_with_order("!space-c:example.invalid", None),
                test_space_with_order("!space-a:example.invalid", None),
                test_space_with_order("!space-b:example.invalid", Some("m")),
            ],
            rooms: (Vec::new()),
        },
    );

    assert_eq!(
        space_ids(&state),
        [
            "!space-b:example.invalid",
            "!space-a:example.invalid",
            "!space-c:example.invalid",
        ]
    );
}

fn reorder(state: &mut AppState, space_ids: &[&str]) -> Vec<crate::SpaceOrderWrite> {
    let effects = reduce(
        state,
        AppAction::ReorderSpaces {
            space_ids: space_ids.iter().map(|id| (*id).to_owned()).collect(),
        },
    );
    effects
        .into_iter()
        .find_map(|effect| match effect {
            AppEffect::WriteSpaceOrders { writes } => Some(writes),
            _ => None,
        })
        .unwrap_or_default()
}

fn synced(spaces: &[(&str, Option<&str>)]) -> AppAction {
    AppAction::RoomListUpdated {
        spaces: spaces
            .iter()
            .map(|(id, order)| test_space_with_order(id, *order))
            .collect(),
        rooms: (Vec::new()),
    }
}

const SPACE_A: &str = "!space-a:example.invalid";
const SPACE_B: &str = "!space-b:example.invalid";
const SPACE_C: &str = "!space-c:example.invalid";

#[test]
fn a_reorder_shows_echoes_until_a_different_order_syncs() {
    let mut state = ready_state();
    state.spaces = vec![test_space(SPACE_A), test_space(SPACE_B)];

    let writes = reorder(&mut state, &[SPACE_B, SPACE_A]);
    assert_eq!(
        writes.len(),
        1,
        "only the Space moved ahead of the room-ID tail"
    );
    assert_eq!(space_ids(&state), [SPACE_B, SPACE_A]);

    // Sync has not carried the write yet: the echo keeps the new order.
    reduce(&mut state, synced(&[(SPACE_A, None), (SPACE_B, None)]));
    assert_eq!(space_ids(&state), [SPACE_B, SPACE_A]);

    // Another client's order arrives instead: it wins and the echo ends.
    reduce(
        &mut state,
        synced(&[(SPACE_A, Some("A")), (SPACE_B, Some("Z"))]),
    );
    assert_eq!(space_ids(&state), [SPACE_A, SPACE_B]);
    assert!(state.space_order_echoes.is_empty());
}

#[test]
fn two_reorders_before_sync_do_not_flicker_when_the_first_write_lands() {
    let mut state = ready_state();
    state.spaces = vec![
        test_space(SPACE_A),
        test_space(SPACE_B),
        test_space(SPACE_C),
    ];

    let first = reorder(&mut state, &[SPACE_C, SPACE_A, SPACE_B]);
    let second = reorder(&mut state, &[SPACE_A, SPACE_C, SPACE_B]);
    let shown = space_ids(&state)
        .into_iter()
        .map(str::to_owned)
        .collect::<Vec<_>>();
    assert_eq!(shown, [SPACE_A, SPACE_C, SPACE_B]);

    // The first drag's write syncs back before the second's: the rail keeps
    // the second drag's order instead of jumping back to the first.
    let mut landed = state.spaces.clone();
    for space in &mut landed {
        space.order = first
            .iter()
            .find(|write| write.space_id == space.space_id)
            .map(|write| write.order.clone());
    }
    reduce(
        &mut state,
        AppAction::RoomListUpdated {
            spaces: landed,
            rooms: (Vec::new()),
        },
    );
    assert_eq!(space_ids(&state), shown);

    // Then the second write lands too, and every echo ends.
    let mut landed = state.spaces.clone();
    for space in &mut landed {
        if let Some(write) = second.iter().find(|write| write.space_id == space.space_id) {
            space.order = Some(write.order.clone());
        }
    }
    reduce(
        &mut state,
        AppAction::RoomListUpdated {
            spaces: landed,
            rooms: (Vec::new()),
        },
    );
    assert_eq!(space_ids(&state), shown);
    assert!(state.space_order_echoes.is_empty());
}

#[test]
fn a_failed_space_order_write_restores_the_synced_order() {
    let mut state = ready_state();
    state.spaces = vec![test_space(SPACE_A), test_space(SPACE_B)];
    let writes = reorder(&mut state, &[SPACE_B, SPACE_A]);
    assert_eq!(space_ids(&state), [SPACE_B, SPACE_A]);

    let effects = reduce(
        &mut state,
        AppAction::SpaceOrderWriteFailed {
            space_id: writes[0].space_id.clone(),
            order: writes[0].order.clone(),
        },
    );
    assert_eq!(
        effects,
        vec![AppEffect::EmitUiEvent(UiEvent::RoomListChanged)]
    );
    assert_eq!(space_ids(&state), [SPACE_A, SPACE_B]);
    assert!(state.space_order_echoes.is_empty());
}

#[test]
fn an_authoritative_list_without_the_space_drops_its_echo() {
    let mut state = ready_state();
    state.spaces = vec![test_space(SPACE_A), test_space(SPACE_B)];
    reorder(&mut state, &[SPACE_B, SPACE_A]);
    assert!(!state.space_order_echoes.is_empty());

    live_room_list(&mut state, vec![test_space(SPACE_A)]);
    assert!(state.space_order_echoes.is_empty());
}

fn live_room_list(state: &mut AppState, spaces: Vec<crate::state::SpaceSummary>) -> Vec<AppEffect> {
    state.room_list.readiness = crate::state::RoomListReadiness::Loading {
        source: crate::state::RoomListSource::Live,
        generation: 1,
    };
    reduce(
        state,
        AppAction::RoomListSnapshotAuthoritative {
            generation: 1,
            source: crate::state::RoomListSource::Live,
            spaces,
            rooms: (Vec::new()),
            invites: Vec::new(),
        },
    )
}

#[test]
fn the_old_local_order_seeds_m_space_order_once_on_the_first_live_list() {
    let mut state = ready_state();
    reduce(
        &mut state,
        AppAction::NavigationLoaded {
            navigation: NavigationState {
                legacy_space_order: vec![SPACE_C.to_owned(), SPACE_A.to_owned()],
                ..NavigationState::default()
            },
        },
    );

    // SPACE_B was never in the old order, so it follows in room-ID order.
    let effects = live_room_list(
        &mut state,
        vec![
            test_space(SPACE_A),
            test_space(SPACE_B),
            test_space(SPACE_C),
        ],
    );
    assert_eq!(space_ids(&state), [SPACE_C, SPACE_A, SPACE_B]);
    assert!(effects.iter().any(
        |effect| matches!(effect, AppEffect::WriteSpaceOrders { writes } if !writes.is_empty())
    ));
    assert!(state.navigation.legacy_space_order.is_empty());

    // Never twice.
    let effects = live_room_list(
        &mut state,
        vec![
            test_space(SPACE_A),
            test_space(SPACE_B),
            test_space(SPACE_C),
        ],
    );
    assert!(
        !effects
            .iter()
            .any(|effect| matches!(effect, AppEffect::WriteSpaceOrders { .. }))
    );
}

#[test]
fn an_existing_m_space_order_wins_over_the_old_local_order() {
    let mut state = ready_state();
    let effects = live_room_list(
        &mut state,
        vec![
            test_space_with_order(SPACE_A, Some("m")),
            test_space(SPACE_B),
        ],
    );
    assert!(
        effects
            .iter()
            .all(|effect| !matches!(effect, AppEffect::WriteSpaceOrders { .. }))
    );

    // The navigation store loads after the live list: the old order is dropped
    // unseeded because the account already has an order.
    let effects = reduce(
        &mut state,
        AppAction::NavigationLoaded {
            navigation: NavigationState {
                legacy_space_order: vec![SPACE_B.to_owned(), SPACE_A.to_owned()],
                ..NavigationState::default()
            },
        },
    );
    assert!(
        effects
            .iter()
            .all(|effect| !matches!(effect, AppEffect::WriteSpaceOrders { .. }))
    );
    assert!(state.navigation.legacy_space_order.is_empty());
    assert_eq!(space_ids(&state), [SPACE_A, SPACE_B]);
}

#[test]
fn a_cached_room_list_never_seeds_the_old_local_order() {
    // Cached Spaces from older builds carry no order even when the account has
    // one, so seeding waits for a live list.
    let mut state = ready_state();
    reduce(
        &mut state,
        AppAction::NavigationLoaded {
            navigation: NavigationState {
                legacy_space_order: vec![SPACE_B.to_owned(), SPACE_A.to_owned()],
                ..NavigationState::default()
            },
        },
    );
    let effects = reduce(&mut state, synced(&[(SPACE_A, None), (SPACE_B, None)]));
    assert!(
        effects
            .iter()
            .all(|effect| !matches!(effect, AppEffect::WriteSpaceOrders { .. }))
    );
    assert_eq!(state.navigation.legacy_space_order, [SPACE_B, SPACE_A]);
}

#[test]
fn subspaces_on_the_flat_rail_sort_by_their_own_order() {
    // The rail lists every joined Space; a subspace follows the same rule as
    // its parent (canon: "Space rail order").
    let mut state = ready_state();
    let mut parent = test_space_with_order(SPACE_B, Some("b"));
    parent.child_room_ids = vec![SPACE_A.to_owned()];
    parent.parent_side_child_room_ids = vec![SPACE_A.to_owned()];
    reduce(
        &mut state,
        AppAction::RoomListUpdated {
            spaces: vec![parent, test_space_with_order(SPACE_A, Some("a"))],
            rooms: (Vec::new()),
        },
    );
    assert_eq!(space_ids(&state), [SPACE_A, SPACE_B]);
}

#[path = "tests/room_mark_all_as_read.rs"]
mod room_mark_all_as_read;

/// Stage B (#2605): idle image-pack thumbnail metadata (`Ready`/`Failed`) is
/// bounded at 256 entries matching the byte cache cap, separately from live
/// `Loading` requests.
#[test]
fn repro_2605_image_pack_thumbnail_metadata_has_no_matching_eviction() {
    let mut state = ready_state();
    // Seed 3 live Loading entries; they must not be evicted by idle metadata pressure.
    for index in 0..3u64 {
        reduce(
            &mut state,
            AppAction::ImagePackThumbnailRequested {
                request_id: index + 1,
                mxc_uri: format!("mxc://example.invalid/live-{index}"),
            },
        );
    }
    for index in 0..300u64 {
        reduce(
            &mut state,
            AppAction::ImagePackThumbnailUpdated {
                mxc_uri: format!("mxc://example.invalid/pack-{index}"),
                thumbnail: AvatarThumbnailState::Ready {
                    source_ref: format!("image-pack/{index:016x}"),
                    width: None,
                    height: None,
                    mime_type: None,
                },
            },
        );
    }
    let idle = state
        .image_packs
        .thumbnails
        .values()
        .filter(|entry| !matches!(entry, AvatarThumbnailState::Loading { .. }))
        .count();
    let live = state
        .image_packs
        .thumbnails
        .values()
        .filter(|entry| matches!(entry, AvatarThumbnailState::Loading { .. }))
        .count();
    assert_eq!(idle, 256, "idle image-pack metadata is capped at 256");
    assert_eq!(live, 3, "live Loading requests stay separate from idle cap");
}

/// Stage B (#2605): idle GIF metadata (`Ready`/`Failed`) is bounded at 128
/// entries separately from live `Pending` requests.
#[test]
fn repro_2605_gif_metadata_reducer_caps_itself_at_128_entries() {
    assert_eq!(crate::MAX_GIF_PICKER_MEDIA_CACHE_ENTRIES, 128);
    let mut state = ready_state();
    state.settings.values.gif_picker.enabled = true;
    // Live Pending requests stay outside the idle metadata bound.
    reduce(
        &mut state,
        AppAction::GifRemoteMediaRequested {
            url: "https://provider.example.invalid/pending-live.gif".to_owned(),
        },
    );
    for index in 0..=crate::MAX_GIF_PICKER_MEDIA_CACHE_ENTRIES {
        reduce(
            &mut state,
            AppAction::GifRemoteMediaUpdated {
                url: format!("https://provider.example.invalid/gif-{index}.gif"),
                media_state: crate::GifRemoteMediaState::Ready {
                    source_ref: format!("gif-remote/{index:016x}"),
                    width: Some(64),
                    height: Some(64),
                    byte_count: 1024,
                },
            },
        );
    }
    let idle = state
        .gif_picker
        .media_cache
        .values()
        .filter(|entry| !matches!(entry, crate::GifRemoteMediaState::Pending))
        .count();
    assert_eq!(
        idle,
        crate::MAX_GIF_PICKER_MEDIA_CACHE_ENTRIES,
        "idle GIF metadata caps at 128 entries"
    );
    assert!(
        state
            .gif_picker
            .media_cache
            .contains_key("https://provider.example.invalid/pending-live.gif"),
        "live Pending request is preserved separately from idle cap"
    );
    assert!(
        !state
            .gif_picker
            .media_cache
            .contains_key("https://provider.example.invalid/gif-0.gif"),
        "oldest idle metadata entry was evicted"
    );
}

/// #2605 review: the idle bound evicts the least recently used entry, not the
/// alphabetically first key, so a just-`Ready` thumbnail survives; live
/// `Loading` requests are bounded separately by the same cap.
#[test]
fn image_pack_metadata_bound_evicts_least_recently_used_and_bounds_live_requests() {
    let ready = |index: u64| AvatarThumbnailState::Ready {
        source_ref: format!("image-pack/{index:016x}"),
        width: Some(32),
        height: Some(32),

        mime_type: None,
    };
    let mut state = ready_state();
    // "mxc://a/..." sorts before every other key; it becomes Ready last.
    let first_key = "mxc://a.example.invalid/just-ready".to_owned();
    for index in 0..256u64 {
        reduce(
            &mut state,
            AppAction::ImagePackThumbnailUpdated {
                mxc_uri: format!("mxc://example.invalid/idle-{index:03}"),
                thumbnail: ready(index),
            },
        );
    }
    reduce(
        &mut state,
        AppAction::ImagePackThumbnailUpdated {
            mxc_uri: first_key.clone(),
            thumbnail: ready(999),
        },
    );
    assert!(
        state.image_packs.thumbnails.contains_key(&first_key),
        "the most recent Ready entry is never the victim"
    );
    assert!(
        !state
            .image_packs
            .thumbnails
            .contains_key("mxc://example.invalid/idle-000"),
        "the least recently used idle entry was evicted"
    );
    // Touching an old entry protects it from the next eviction.
    reduce(
        &mut state,
        AppAction::ImagePackThumbnailUpdated {
            mxc_uri: "mxc://example.invalid/idle-001".to_owned(),
            thumbnail: ready(1),
        },
    );
    reduce(
        &mut state,
        AppAction::ImagePackThumbnailUpdated {
            mxc_uri: "mxc://example.invalid/idle-new".to_owned(),
            thumbnail: ready(1000),
        },
    );
    assert!(
        state
            .image_packs
            .thumbnails
            .contains_key("mxc://example.invalid/idle-001")
    );
    assert!(
        !state
            .image_packs
            .thumbnails
            .contains_key("mxc://example.invalid/idle-002")
    );

    // Live requests: at most 256, oldest request evicted first.
    for index in 0..257u64 {
        reduce(
            &mut state,
            AppAction::ImagePackThumbnailRequested {
                request_id: 10_000 + index,
                mxc_uri: format!("mxc://example.invalid/live-{index:03}"),
            },
        );
    }
    let live = state
        .image_packs
        .thumbnails
        .values()
        .filter(|entry| matches!(entry, AvatarThumbnailState::Loading { .. }))
        .count();
    assert_eq!(live, 256, "live Loading requests are bounded");
    assert!(
        !state
            .image_packs
            .thumbnails
            .contains_key("mxc://example.invalid/live-000")
    );
    assert!(
        state
            .image_packs
            .thumbnails
            .contains_key("mxc://example.invalid/live-256")
    );
}

/// #2605 review: GIF metadata evicts its least recently used idle entry.
#[test]
fn gif_metadata_bound_evicts_least_recently_used() {
    let ready = |index: usize| crate::GifRemoteMediaState::Ready {
        source_ref: format!("gif-remote/{index:016x}"),
        width: Some(64),
        height: Some(64),
        byte_count: 1024,
    };
    let mut state = ready_state();
    state.settings.values.gif_picker.enabled = true;
    for index in 0..crate::MAX_GIF_PICKER_MEDIA_CACHE_ENTRIES {
        reduce(
            &mut state,
            AppAction::GifRemoteMediaUpdated {
                url: format!("https://provider.example.invalid/gif-{index:03}.gif"),
                media_state: ready(index),
            },
        );
    }
    let first_key = "https://a.provider.example.invalid/just-ready.gif".to_owned();
    reduce(
        &mut state,
        AppAction::GifRemoteMediaUpdated {
            url: first_key.clone(),
            media_state: ready(999),
        },
    );
    assert!(state.gif_picker.media_cache.contains_key(&first_key));
    assert!(
        !state
            .gif_picker
            .media_cache
            .contains_key("https://provider.example.invalid/gif-000.gif")
    );
    assert_eq!(
        state.gif_picker.media_cache.len(),
        crate::MAX_GIF_PICKER_MEDIA_CACHE_ENTRIES
    );
}

#[test]
fn thread_badge_totals_rebuild_in_one_pass_over_rooms_and_roots() {
    use crate::state::ThreadRootAttention;
    use crate::state::shared_counters::{
        reset as reset_counters, thread_badge_room_visits, thread_badge_visits,
    };

    let mut state = ready_state();
    let rooms: Vec<_> = (0..120)
        .map(|index| test_room(&format!("!room-{index}:example.invalid"), None))
        .collect();
    let mut rooms = rooms;
    for index in 0..120 {
        for root in 0..3 {
            state.thread_unread.insert(
                (
                    format!("!room-{index}:example.invalid"),
                    format!("$root-{root}"),
                ),
                ThreadRootAttention {
                    unread: root + 1,
                    highlight: 0,
                },
            );
        }
    }
    reset_counters();
    super::thread::apply_thread_badge_totals(&state.thread_unread, &mut rooms);
    assert_eq!(thread_badge_visits(), 360, "one visit per root");
    assert_eq!(thread_badge_room_visits(), 120, "one visit per room");
    for room in &rooms {
        assert_eq!(room.thread_unread_count, 6);
        assert_eq!(room.thread_highlight_count, 0);
    }

    // A single root update adjusts only its room total and keeps the room list
    // exact after root removal.
    let mut state = ready_state();
    let mut room = test_room("!room-0:example.invalid", None);
    room.thread_unread_count = 6;
    state.rooms = vec![room].into();
    state.thread_unread.insert(
        ("!room-0:example.invalid".to_owned(), "$root-0".to_owned()),
        ThreadRootAttention {
            unread: 1,
            highlight: 0,
        },
    );
    state.thread_unread.insert(
        ("!room-0:example.invalid".to_owned(), "$root-1".to_owned()),
        ThreadRootAttention {
            unread: 2,
            highlight: 0,
        },
    );
    state.thread_unread.insert(
        ("!room-0:example.invalid".to_owned(), "$root-2".to_owned()),
        ThreadRootAttention {
            unread: 3,
            highlight: 0,
        },
    );
    reduce(
        &mut state,
        AppAction::ThreadUnreadObserved {
            room_id: "!room-0:example.invalid".to_owned(),
            root_event_id: "$root-0".to_owned(),
            unread: 5,
            highlight: 1,
        },
    );
    assert_eq!(state.rooms[0].thread_unread_count, 10);
    assert_eq!(state.rooms[0].thread_highlight_count, 1);
    reduce(
        &mut state,
        AppAction::ThreadUnreadObserved {
            room_id: "!room-0:example.invalid".to_owned(),
            root_event_id: "$root-0".to_owned(),
            unread: 0,
            highlight: 0,
        },
    );
    assert_eq!(state.rooms[0].thread_unread_count, 5);
    assert_eq!(state.rooms[0].thread_highlight_count, 0);
    assert!(super::thread::clear_room_thread_unread(
        &mut state,
        "!room-0:example.invalid"
    ));
    assert_eq!(state.rooms[0].thread_unread_count, 0);
    assert_eq!(state.rooms[0].thread_highlight_count, 0);
}

#[test]
fn open_space_scheduled_sends_skip_recomposition_for_unrelated_actions() {
    use crate::state::{
        ScheduledSendCapability, ScheduledSendHandle, ScheduledSendItem, ScheduledSendsListState,
        ScheduledSendsScope,
    };
    let mut state = ready_state();
    let room_id = "!room-0:example.invalid";
    let space_id = "!space:example.invalid";
    let mut space = test_space(space_id);
    space.child_room_ids = vec![room_id.to_owned()];
    state.spaces = vec![space];
    state.rooms = vec![test_room(room_id, None)].into();
    state.navigation.active_space_id = Some(space_id.to_owned());
    state.scheduled_sends.capability = ScheduledSendCapability::LocalFallback;
    state.scheduled_sends.insert(ScheduledSendItem {
        scheduled_id: "scheduled-1".to_owned(),
        room_id: room_id.to_owned(),
        thread_root_event_id: None,
        body: "later".to_owned(),
        document: None,
        send_at_ms: 10,
        handle: ScheduledSendHandle::Local,
        is_dispatching: false,
    });
    reduce(
        &mut state,
        AppAction::OpenScheduledSendsList {
            scope: ScheduledSendsScope::Space {
                space_id: space_id.to_owned(),
            },
        },
    );
    assert!(matches!(
        &state.scheduled_sends_list,
        ScheduledSendsListState::Open { items, .. } if items.len() == 1
    ));
    // Replace the derived items with a sentinel: an unrelated action must not
    // recompose the sidebar/list.
    if let ScheduledSendsListState::Open { items, .. } = &mut state.scheduled_sends_list {
        items.clear();
    }
    reduce(
        &mut state,
        AppAction::ThreadUnreadObserved {
            room_id: room_id.to_owned(),
            root_event_id: "$root".to_owned(),
            unread: 1,
            highlight: 0,
        },
    );
    assert!(matches!(
        &state.scheduled_sends_list,
        ScheduledSendsListState::Open { items, .. } if items.is_empty()
    ));
    // A relevant input change recomposes it.
    reduce(
        &mut state,
        AppAction::ScheduledSendCapabilityChanged {
            capability: ScheduledSendCapability::ServerDelayedEvents,
        },
    );
    assert!(matches!(
        &state.scheduled_sends_list,
        ScheduledSendsListState::Open { items, capability, .. }
            if items.len() == 1 && *capability == ScheduledSendCapability::ServerDelayedEvents
    ));
}
