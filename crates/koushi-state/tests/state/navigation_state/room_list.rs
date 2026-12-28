use super::support::{
    avatar, initial_attention_diagnostic, ready_state, rooms, search_crawler_settings_standard,
    session_info, spaces,
};
use koushi_state::{
    AppAction, AppEffect, AppState, AvatarImage, AvatarThumbnailState, InvitePreview,
    NativeAttentionObservationKind, NativeAttentionProjectionInput, RoomLatestEventSummary,
    RoomListFilter, RoomSummary, RoomTags, SessionState, SpaceSummary, ThreadPaneState,
    TimelinePaneState, UiEvent, UserProfile, compose_sidebar, native_attention_state_from_rooms,
    reduce,
};
use serde_json::json;
use std::collections::BTreeMap;

fn ready_avatar_thumbnail(label: &str) -> AvatarThumbnailState {
    AvatarThumbnailState::Ready {
        source_ref: format!("avatar/{:016x}", label.len()),
        width: Some(64),
        height: Some(64),
        mime_type: Some("image/png".to_owned()),
    }
}

fn observed_latest_event() -> RoomLatestEventSummary {
    RoomLatestEventSummary {
        preview_formulas: Vec::new(),
        event_id: "$observed:example.invalid".to_owned(),
        relation_type: None,
        relation_event_id: None,
        thread_root_event_id: None,
        sender_id: None,
        sender_label: None,
        sender_avatar: None,
        preview: None,
        message_text: None,
        timestamp_ms: 1,
        is_redacted: false,
    }
}

#[test]
fn room_list_source_wire_is_exactly_cache_or_live() {
    for (wire, expected) in [
        (json!("cache"), koushi_state::RoomListSource::Cache),
        (json!("live"), koushi_state::RoomListSource::Live),
    ] {
        assert_eq!(
            serde_json::from_value::<koushi_state::RoomListSource>(wire)
                .expect("supported room-list source"),
            expected
        );
    }

    for unsupported in [json!("legacy"), json!("syncService")] {
        assert!(
            serde_json::from_value::<koushi_state::RoomListSource>(unsupported).is_err(),
            "obsolete room-list source must be rejected"
        );
    }
}

#[test]
fn room_list_readiness_round_trips_every_engine_neutral_wire_state() {
    let cases = [
        (
            koushi_state::RoomListReadiness::Uninitialized,
            json!({"kind": "uninitialized"}),
        ),
        (
            koushi_state::RoomListReadiness::Loading {
                source: koushi_state::RoomListSource::Live,
                generation: 7,
            },
            json!({"kind": "loading", "source": "live", "generation": 7}),
        ),
        (
            koushi_state::RoomListReadiness::Ready {
                source: koushi_state::RoomListSource::Live,
                generation: 8,
            },
            json!({"kind": "ready", "source": "live", "generation": 8}),
        ),
        (
            koushi_state::RoomListReadiness::Failed {
                source: koushi_state::RoomListSource::Cache,
                generation: 9,
                kind: koushi_state::RoomListFailureKind::Connectivity,
            },
            json!({
                "kind": "failed",
                "source": "cache",
                "generation": 9,
                "failureKind": "connectivity"
            }),
        ),
    ];

    for (readiness, expected) in cases {
        let encoded = serde_json::to_value(readiness).expect("serialize room-list readiness");
        assert_eq!(encoded, expected);
        let decoded: koushi_state::RoomListReadiness =
            serde_json::from_value(encoded).expect("deserialize room-list readiness");
        assert_eq!(decoded, readiness);
    }
}

#[test]
fn room_summary_serializes_projected_label_and_dm_identity_contract() {
    let room = RoomSummary {
        display_name_placeholder: None,
        display_label_placeholder: None,
        room_id: "dm-a".to_owned(),
        display_name: "Alice Upstream".to_owned(),
        display_label: "Alice Upstream".to_owned(),
        original_display_label: "Alice Upstream".to_owned(),
        avatar: None,
        is_dm: true,
        dm_user_ids: Vec::new(),
        tags: RoomTags::default(),
        unread_count: 3,
        notification_count: 3,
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
    };

    let value = serde_json::to_value(&room).expect("serialize room summary");

    assert_eq!(value["display_label"], json!("Alice Upstream"));
    assert_eq!(value["original_display_label"], json!("Alice Upstream"));
    assert_eq!(value["dm_user_ids"], json!([]));
}

#[test]
fn room_summary_legacy_json_defaults_activity_fields_to_none() {
    let value = json!({
        "room_id": "dm-a",
        "display_name": "Alice",
        "display_label": "Alice",
        "is_dm": true,
        "tags": { "favourite": null, "low_priority": null },
        "unread_count": 0,
        "notification_count": 0,
        "highlight_count": 0,
        "parent_space_ids": [],
        "is_encrypted": false
    });

    let room: RoomSummary = serde_json::from_value(value).expect("deserialize legacy room");

    assert_eq!(room.recency_stamp, None);
    assert_eq!(room.conversation_activity, None);
}

#[test]
fn room_list_update_projects_dm_room_display_labels_from_aliases() {
    let mut state = ready_state();
    reduce(
        &mut state,
        AppAction::LocalUserAliasesLoaded {
            aliases: BTreeMap::from([(
                "@alice:example.invalid".to_owned(),
                "Alice Local".to_owned(),
            )]),
        },
    );

    reduce(
        &mut state,
        AppAction::RoomListUpdated {
            spaces: Vec::new(),
            rooms: vec![RoomSummary {
                display_name_placeholder: None,
                display_label_placeholder: None,
                room_id: "dm-a".to_owned(),
                display_name: "Alice Upstream".to_owned(),
                display_label: "Alice Upstream".to_owned(),
                original_display_label: "Alice Upstream".to_owned(),
                avatar: None,
                is_dm: true,
                dm_user_ids: vec!["@alice:example.invalid".to_owned()],
                tags: RoomTags::default(),
                unread_count: 3,
                notification_count: 3,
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
            }],
        },
    );

    let room = state.rooms.first().expect("projected room");
    let value = serde_json::to_value(room).expect("serialize room summary");

    assert_eq!(room.display_name, "Alice Upstream");
    assert_eq!(room.display_label, "Alice Local");
    assert_eq!(room.original_display_label, "Alice Upstream");
    assert_eq!(value["display_name"], json!("Alice Upstream"));
    assert_eq!(value["display_label"], json!("Alice Local"));
    assert_eq!(value["original_display_label"], json!("Alice Upstream"));
}

#[test]
fn room_list_update_projects_dm_room_avatar_from_counterpart_profile() {
    let mut state = ready_state();
    state.profile.users.insert(
        "@alice:example.invalid".to_owned(),
        UserProfile {
            user_id: "@alice:example.invalid".to_owned(),
            display_name: Some("Alice Upstream".to_owned()),
            display_label: "Alice Upstream".to_owned(),
            original_display_label: "Alice Upstream".to_owned(),
            mention_search_terms: vec!["@alice:example.invalid".to_owned()],
            avatar: Some(avatar("mxc://example.invalid/alice-avatar")),
        },
    );

    reduce(
        &mut state,
        AppAction::RoomListUpdated {
            spaces: Vec::new(),
            rooms: vec![RoomSummary {
                display_name_placeholder: None,
                display_label_placeholder: None,
                room_id: "dm-a".to_owned(),
                display_name: "Alice Upstream".to_owned(),
                display_label: "Alice Upstream".to_owned(),
                original_display_label: "Alice Upstream".to_owned(),
                avatar: None,
                is_dm: true,
                dm_user_ids: vec!["@alice:example.invalid".to_owned()],
                tags: RoomTags::default(),
                unread_count: 3,
                notification_count: 3,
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
            }],
        },
    );

    assert_eq!(
        state.rooms[0]
            .avatar
            .as_ref()
            .map(|avatar| avatar.mxc_uri.as_str()),
        Some("mxc://example.invalid/alice-avatar")
    );
    let sidebar = compose_sidebar(None, &state.spaces, &state.rooms);
    assert_eq!(
        sidebar.global_dms[0]
            .avatar
            .as_ref()
            .map(|avatar| avatar.mxc_uri.as_str()),
        Some("mxc://example.invalid/alice-avatar")
    );
}

#[test]
fn avatar_thumbnail_update_refreshes_people_filter_room_avatar_surface() {
    let mut state = ready_state();
    let mxc_uri = "mxc://example.invalid/dm-avatar";
    let thumbnail = ready_avatar_thumbnail("people-filter");
    state.rooms = (vec![RoomSummary {
        display_name_placeholder: None,
        display_label_placeholder: None,
        room_id: "dm-a".to_owned(),
        display_name: "Alice".to_owned(),
        display_label: "Alice".to_owned(),
        original_display_label: "Alice".to_owned(),
        avatar: Some(AvatarImage {
            mxc_uri: mxc_uri.to_owned(),
            thumbnail: AvatarThumbnailState::NotRequested,
        }),
        is_dm: true,
        dm_user_ids: Vec::new(),
        tags: RoomTags::default(),
        unread_count: 3,
        notification_count: 3,
        highlight_count: 0,
        thread_unread_count: 0,
        thread_highlight_count: 0,
        marked_unread: false,
        recency_stamp: None,
        conversation_activity: None,
        latest_event: None,
        parent_space_ids: vec!["space-a".to_owned()],
        dm_space_ids: vec!["space-a".to_owned()],
        is_encrypted: false,
        joined_members: 0,
    }])
    .into();

    reduce(
        &mut state,
        AppAction::RoomListFilterSelected {
            filter: RoomListFilter::People,
        },
    );
    assert_eq!(state.room_list.active_filter, RoomListFilter::People);
    assert_eq!(state.room_list.items.len(), 1);

    reduce(
        &mut state,
        AppAction::AvatarThumbnailUpdated {
            mxc_uri: mxc_uri.to_owned(),
            thumbnail: thumbnail.clone(),
        },
    );

    assert_eq!(
        state.rooms[0]
            .avatar
            .as_ref()
            .map(|avatar| &avatar.thumbnail),
        Some(&thumbnail)
    );
    assert_eq!(state.room_list.active_filter, RoomListFilter::People);
    assert_eq!(state.room_list.items.len(), 1);
    let sidebar = compose_sidebar(None, &state.spaces, &state.rooms);
    assert_eq!(
        sidebar.global_dms[0]
            .avatar
            .as_ref()
            .map(|avatar| &avatar.thumbnail),
        Some(&thumbnail)
    );
}

#[test]
fn local_alias_update_refreshes_open_dm_room_labels_and_notification_candidate() {
    let mut state = ready_state();
    state.rooms = (vec![RoomSummary {
        display_name_placeholder: None,
        display_label_placeholder: None,
        room_id: "dm-a".to_owned(),
        display_name: "Alice Upstream".to_owned(),
        display_label: "Alice Upstream".to_owned(),
        original_display_label: "Alice Upstream".to_owned(),
        avatar: None,
        is_dm: true,
        dm_user_ids: vec!["@alice:example.invalid".to_owned()],
        tags: RoomTags::default(),
        unread_count: 3,
        notification_count: 3,
        highlight_count: 0,
        thread_unread_count: 0,
        thread_highlight_count: 0,
        marked_unread: false,
        recency_stamp: None,
        conversation_activity: None,
        latest_event: Some(observed_latest_event()),
        parent_space_ids: Vec::new(),
        dm_space_ids: Vec::new(),
        is_encrypted: false,
        joined_members: 0,
    }])
    .into();
    state.native_attention = native_attention_state_from_rooms(NativeAttentionProjectionInput {
        rooms: &state.rooms.to_vec(),
        active_room_id: None,
        muted_room_ids: &[],
        room_notification_modes: &std::collections::HashMap::new(),
        ignored_user_ids: &std::collections::BTreeSet::new(),
        window_focused: false,
        observation: NativeAttentionObservationKind::Live,
        previous_candidate: None,
        message_previews: false,
        capabilities: Default::default(),
        locale: koushi_state::CatalogLocale::En,
    });

    let effects = reduce(
        &mut state,
        AppAction::LocalUserAliasUpdateRequested {
            request_id: 64,
            user_id: "@alice:example.invalid".to_owned(),
            alias: Some("Alice Local".to_owned()),
        },
    );

    assert_eq!(state.rooms[0].display_name, "Alice Upstream");
    assert_eq!(state.rooms[0].display_label, "Alice Local");
    assert_eq!(
        state
            .native_attention
            .summary
            .candidate
            .as_ref()
            .map(|candidate| candidate.room_display_name.as_str()),
        Some("Alice Local")
    );
    assert!(
        effects
            .iter()
            .any(|effect| matches!(effect, AppEffect::EmitUiEvent(UiEvent::ProfileChanged(_))))
    );
    assert!(effects.contains(&AppEffect::EmitUiEvent(UiEvent::RoomListChanged)));
    assert!(effects.contains(&AppEffect::EmitUiEvent(UiEvent::NativeAttentionChanged)));
}

#[test]
fn local_alias_update_keeps_candidate_on_eligible_room_when_muted_room_ties() {
    let mut state = ready_state();
    let mut muted_room = rooms().remove(1);
    muted_room.room_id = "dm-muted".to_owned();
    muted_room.display_name = "Aaron Upstream".to_owned();
    muted_room.display_label = "Aaron Upstream".to_owned();
    muted_room.original_display_label = "Aaron Upstream".to_owned();
    muted_room.dm_user_ids = vec!["@aaron:example.invalid".to_owned()];
    muted_room.latest_event = Some(observed_latest_event());
    let mut eligible_room = muted_room.clone();
    eligible_room.room_id = "dm-eligible".to_owned();
    eligible_room.display_name = "Bob Upstream".to_owned();
    eligible_room.display_label = "Bob Upstream".to_owned();
    eligible_room.original_display_label = "Bob Upstream".to_owned();
    eligible_room.dm_user_ids = vec!["@bob:example.invalid".to_owned()];
    state.rooms = (vec![muted_room.clone(), eligible_room]).into();
    state.room_notification_settings.insert(
        muted_room.room_id,
        koushi_state::RoomNotificationSettings {
            mode: koushi_state::RoomNotificationMode::Mute,
            ..Default::default()
        },
    );
    let room_notification_modes = std::collections::HashMap::from([(
        "dm-muted".to_owned(),
        koushi_state::RoomNotificationMode::Mute,
    )]);
    state.native_attention = native_attention_state_from_rooms(NativeAttentionProjectionInput {
        rooms: &state.rooms.to_vec(),
        active_room_id: None,
        muted_room_ids: &[],
        room_notification_modes: &room_notification_modes,
        ignored_user_ids: &std::collections::BTreeSet::new(),
        window_focused: false,
        observation: NativeAttentionObservationKind::Live,
        previous_candidate: None,
        message_previews: false,
        capabilities: Default::default(),
        locale: koushi_state::CatalogLocale::En,
    });
    assert_eq!(
        state
            .native_attention
            .summary
            .candidate
            .as_ref()
            .map(|candidate| candidate.room_display_name.as_str()),
        Some("Bob Upstream")
    );
    assert_eq!(
        state
            .native_attention
            .notification
            .as_ref()
            .map(|notification| notification.target.room_id.as_str()),
        Some("dm-eligible")
    );

    reduce(
        &mut state,
        AppAction::LocalUserAliasUpdateRequested {
            request_id: 65,
            user_id: "@bob:example.invalid".to_owned(),
            alias: Some("Zelda".to_owned()),
        },
    );

    assert_eq!(state.rooms[0].display_label, "Aaron Upstream");
    assert_eq!(state.rooms[1].display_label, "Zelda");
    assert_eq!(
        state
            .native_attention
            .summary
            .candidate
            .as_ref()
            .map(|candidate| candidate.room_display_name.as_str()),
        Some("Zelda")
    );
    assert_eq!(
        state
            .native_attention
            .notification
            .as_ref()
            .map(|notification| notification.title.as_str()),
        Some("Direct message in Zelda")
    );
}

#[test]
fn room_list_update_replaces_state_and_emits_room_list_event() {
    let mut state = ready_state();

    let effects = reduce(
        &mut state,
        AppAction::RoomListUpdated {
            spaces: spaces(),
            rooms: rooms(),
        },
    );

    assert_eq!(state.spaces.len(), 1);
    assert_eq!(state.rooms.len(), 3);
    assert_eq!(state.rooms[0].notification_count, 5);
    assert_eq!(state.rooms[0].highlight_count, 1);
    assert_eq!(
        effects,
        vec![
            AppEffect::EmitUiEvent(UiEvent::RoomListChanged),
            initial_attention_diagnostic(10, 3, false),
            AppEffect::EmitUiEvent(UiEvent::NativeAttentionChanged),
            AppEffect::NotifySearchCrawlerRoomsAvailable {
                room_ids: vec![
                    "room-a".to_owned(),
                    "dm-a".to_owned(),
                    "global-room".to_owned(),
                ],
                latest_event_ids: Default::default(),
                disabled_room_ids: Default::default(),
                settings: search_crawler_settings_standard(),
            },
            AppEffect::SubscribeTimeline {
                room_id: "room-a".to_owned(),
            },
            AppEffect::EmitUiEvent(UiEvent::TimelineChanged {
                room_id: "room-a".to_owned(),
            }),
        ]
    );
}

#[test]
fn room_list_update_is_ignored_while_session_is_locked() {
    let mut state = ready_state();
    state.session = SessionState::Locked(session_info());

    let effects = reduce(
        &mut state,
        AppAction::RoomListUpdated {
            spaces: spaces(),
            rooms: rooms(),
        },
    );

    assert!(state.spaces.is_empty());
    assert!(state.rooms.is_empty());
    assert!(effects.is_empty());
}

#[test]
fn transient_room_list_update_is_whole_state_inert_before_readiness_bump() {
    for session in [
        SessionState::Locked(session_info()),
        SessionState::SignedOut,
        SessionState::SwitchingAccount {
            info: session_info(),
        },
    ] {
        let mut state = ready_state();
        state.session = session;
        state.room_list.readiness = koushi_state::RoomListReadiness::Uninitialized;
        state.spaces = spaces();
        state.rooms = (rooms()).into();
        let before = state.clone();

        assert!(
            reduce(
                &mut state,
                AppAction::RoomListUpdated {
                    spaces: spaces(),
                    rooms: rooms(),
                },
            )
            .is_empty()
        );
        assert_eq!(state, before);
    }
}

#[test]
fn transient_room_list_snapshots_are_whole_state_inert_before_invites_write() {
    let existing_invite = InvitePreview {
        room_id: "!existing:example.invalid".to_owned(),
        display_name: "Existing invite".to_owned(),
        display_name_placeholder: None,
        avatar: None,
        topic: None,
        inviter_display_name: None,
        inviter_user_id: None,
        is_dm: false,
        is_space: false,
    };

    for session in [
        SessionState::Locked(session_info()),
        SessionState::SignedOut,
        SessionState::SwitchingAccount {
            info: session_info(),
        },
    ] {
        let mut provisional = ready_state();
        provisional.session = session.clone();
        provisional.room_list.readiness = koushi_state::RoomListReadiness::Uninitialized;
        provisional.invites = vec![existing_invite.clone()];
        provisional.spaces = spaces();
        provisional.rooms = (rooms()).into();
        let before = provisional.clone();
        assert!(
            reduce(
                &mut provisional,
                AppAction::RoomListSnapshotProvisional {
                    generation: 0,
                    source: koushi_state::RoomListSource::Cache,
                    spaces: spaces(),
                    rooms: rooms(),
                    invites: vec![],
                },
            )
            .is_empty()
        );
        assert_eq!(provisional, before);

        let mut authoritative = ready_state();
        authoritative.session = session;
        authoritative.room_list.readiness = koushi_state::RoomListReadiness::Ready {
            source: koushi_state::RoomListSource::Cache,
            generation: 0,
        };
        authoritative.invites = vec![existing_invite.clone()];
        authoritative.spaces = spaces();
        authoritative.rooms = (rooms()).into();
        let before = authoritative.clone();
        assert!(
            reduce(
                &mut authoritative,
                AppAction::RoomListSnapshotAuthoritative {
                    generation: 0,
                    source: koushi_state::RoomListSource::Cache,
                    spaces: vec![],
                    rooms: vec![],
                    invites: vec![],
                },
            )
            .is_empty()
        );
        assert_eq!(authoritative, before);
    }
}

#[test]
fn room_list_update_selects_first_room_when_no_room_is_active() {
    let mut state = ready_state();

    let effects = reduce(
        &mut state,
        AppAction::RoomListUpdated {
            spaces: spaces(),
            rooms: rooms(),
        },
    );

    assert_eq!(state.navigation.active_room_id.as_deref(), Some("room-a"));
    assert_eq!(state.timeline.room_id.as_deref(), Some("room-a"));
    assert!(!state.timeline.is_subscribed);
    assert_eq!(
        effects,
        vec![
            AppEffect::EmitUiEvent(UiEvent::RoomListChanged),
            initial_attention_diagnostic(10, 3, false),
            AppEffect::EmitUiEvent(UiEvent::NativeAttentionChanged),
            AppEffect::NotifySearchCrawlerRoomsAvailable {
                room_ids: vec![
                    "room-a".to_owned(),
                    "dm-a".to_owned(),
                    "global-room".to_owned(),
                ],
                latest_event_ids: Default::default(),
                disabled_room_ids: Default::default(),
                settings: search_crawler_settings_standard(),
            },
            AppEffect::SubscribeTimeline {
                room_id: "room-a".to_owned(),
            },
            AppEffect::EmitUiEvent(UiEvent::TimelineChanged {
                room_id: "room-a".to_owned(),
            }),
        ]
    );
}

#[test]
fn room_list_update_clears_missing_active_space_and_room() {
    let mut state = AppState {
        session: SessionState::Ready(session_info()),
        spaces: spaces(),
        rooms: rooms().into(),
        navigation: koushi_state::NavigationState {
            active_space_id: Some("space-a".to_owned()),
            active_room_id: Some("room-a".to_owned()),
            ..Default::default()
        },
        timeline: TimelinePaneState {
            room_id: Some("room-a".to_owned()),
            is_subscribed: true,
            is_paginating_backwards: false,
            composer: Default::default(),
            submission_registry: Default::default(),
            scheduled_send_capability: Default::default(),
            scheduled_sends: Vec::new(),
            staged_uploads: Vec::new(),
            media_gallery: Vec::new(),
            media_gallery_pagination: Default::default(),
            display_media: Default::default(),
            media_downloads: Default::default(),
            reply_quote_thumbnails: Default::default(),
            continuity: Default::default(),
        },
        thread: ThreadPaneState::Open {
            room_id: "room-a".to_owned(),
            root_event_id: "$root".to_owned(),
            intent: koushi_state::ThreadOpenIntent::ExistingThread,
            is_subscribed: true,
            composer: Default::default(),
            staged_uploads: Vec::new(),
        },
        ..AppState::default()
    };

    let effects = reduce(
        &mut state,
        AppAction::RoomListUpdated {
            spaces: Vec::new(),
            rooms: vec![RoomSummary {
                display_name_placeholder: None,
                display_label_placeholder: None,
                room_id: "global-room".to_owned(),
                display_name: "Global Room".to_owned(),
                display_label: "Global Room".to_owned(),
                original_display_label: "Global Room".to_owned(),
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
                recency_stamp: None,
                conversation_activity: None,
                latest_event: None,
                parent_space_ids: vec![],
                dm_space_ids: vec![],
                is_encrypted: false,
                joined_members: 0,
            }],
        },
    );

    assert_eq!(state.navigation.active_space_id, None);
    assert_eq!(state.navigation.active_room_id, None);
    assert_eq!(state.timeline, TimelinePaneState::default());
    assert_eq!(state.thread, ThreadPaneState::Closed);
    assert_eq!(
        effects,
        vec![
            AppEffect::EmitUiEvent(UiEvent::RoomListChanged),
            initial_attention_diagnostic(0, 1, false),
            AppEffect::NotifySearchCrawlerRoomsAvailable {
                room_ids: vec!["global-room".to_owned()],
                latest_event_ids: Default::default(),
                disabled_room_ids: Default::default(),
                settings: search_crawler_settings_standard(),
            },
            AppEffect::EmitUiEvent(UiEvent::TimelineChanged {
                room_id: "room-a".to_owned(),
            }),
            AppEffect::EmitUiEvent(UiEvent::ThreadChanged),
        ]
    );
}

#[test]
fn room_list_update_moves_active_room_when_it_leaves_selected_space() {
    let mut state = AppState {
        session: SessionState::Ready(session_info()),
        spaces: vec![SpaceSummary {
            space_id: "space-a".to_owned(),
            raw_name: None,
            display_name: "Space A".to_owned(),
            avatar: None,
            join_rule: None,
            topic: None,
            child_room_ids: vec!["room-a".to_owned()],
            parent_side_child_room_ids: vec!["room-a".to_owned()],
            order: None,
        }],
        rooms: vec![
            RoomSummary {
                display_name_placeholder: None,
                display_label_placeholder: None,
                room_id: "room-a".to_owned(),
                display_name: "Room A".to_owned(),
                display_label: "Room A".to_owned(),
                original_display_label: "Room A".to_owned(),
                avatar: None,
                is_dm: false,
                dm_user_ids: Vec::new(),
                tags: RoomTags::default(),
                unread_count: 5,
                notification_count: 5,
                highlight_count: 0,
                thread_unread_count: 0,
                thread_highlight_count: 0,
                marked_unread: false,
                recency_stamp: None,
                conversation_activity: None,
                latest_event: None,
                parent_space_ids: vec!["space-a".to_owned()],
                dm_space_ids: Vec::new(),
                is_encrypted: false,
                joined_members: 0,
            },
            RoomSummary {
                display_name_placeholder: None,
                display_label_placeholder: None,
                room_id: "room-b".to_owned(),
                display_name: "Room B".to_owned(),
                display_label: "Room B".to_owned(),
                original_display_label: "Room B".to_owned(),
                avatar: None,
                is_dm: false,
                dm_user_ids: Vec::new(),
                tags: RoomTags::default(),
                unread_count: 2,
                notification_count: 2,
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
            },
        ]
        .into(),
        navigation: koushi_state::NavigationState {
            active_space_id: Some("space-a".to_owned()),
            active_room_id: Some("room-a".to_owned()),
            ..Default::default()
        },
        timeline: TimelinePaneState {
            room_id: Some("room-a".to_owned()),
            is_subscribed: true,
            is_paginating_backwards: false,
            composer: Default::default(),
            submission_registry: Default::default(),
            scheduled_send_capability: Default::default(),
            scheduled_sends: Vec::new(),
            staged_uploads: Vec::new(),
            media_gallery: Vec::new(),
            media_gallery_pagination: Default::default(),
            display_media: Default::default(),
            media_downloads: Default::default(),
            reply_quote_thumbnails: Default::default(),
            continuity: Default::default(),
        },
        thread: ThreadPaneState::Open {
            room_id: "room-a".to_owned(),
            root_event_id: "$root".to_owned(),
            intent: koushi_state::ThreadOpenIntent::ExistingThread,
            is_subscribed: true,
            composer: Default::default(),
            staged_uploads: Vec::new(),
        },
        ..AppState::default()
    };

    let effects = reduce(
        &mut state,
        AppAction::RoomListUpdated {
            spaces: vec![SpaceSummary {
                space_id: "space-a".to_owned(),
                raw_name: None,
                display_name: "Space A".to_owned(),
                avatar: None,
                join_rule: None,
                topic: None,
                child_room_ids: vec!["room-b".to_owned()],
                parent_side_child_room_ids: vec!["room-b".to_owned()],
                order: None,
            }],
            rooms: vec![
                RoomSummary {
                    display_name_placeholder: None,
                    display_label_placeholder: None,
                    room_id: "room-a".to_owned(),
                    display_name: "Room A".to_owned(),
                    display_label: "Room A".to_owned(),
                    original_display_label: "Room A".to_owned(),
                    avatar: None,
                    is_dm: false,
                    dm_user_ids: Vec::new(),
                    tags: RoomTags::default(),
                    unread_count: 5,
                    notification_count: 5,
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
                },
                RoomSummary {
                    display_name_placeholder: None,
                    display_label_placeholder: None,
                    room_id: "room-b".to_owned(),
                    display_name: "Room B".to_owned(),
                    display_label: "Room B".to_owned(),
                    original_display_label: "Room B".to_owned(),
                    avatar: None,
                    is_dm: false,
                    dm_user_ids: Vec::new(),
                    tags: RoomTags::default(),
                    unread_count: 2,
                    notification_count: 2,
                    highlight_count: 0,
                    thread_unread_count: 0,
                    thread_highlight_count: 0,
                    marked_unread: false,
                    recency_stamp: None,
                    conversation_activity: None,
                    latest_event: None,
                    parent_space_ids: vec!["space-a".to_owned()],
                    dm_space_ids: Vec::new(),
                    is_encrypted: false,
                    joined_members: 0,
                },
            ],
        },
    );

    assert_eq!(state.navigation.active_space_id.as_deref(), Some("space-a"));
    assert_eq!(state.navigation.active_room_id.as_deref(), Some("room-b"));
    assert_eq!(state.timeline.room_id.as_deref(), Some("room-b"));
    assert!(!state.timeline.is_subscribed);
    assert_eq!(state.thread, ThreadPaneState::Closed);
    assert_eq!(
        effects,
        vec![
            AppEffect::EmitUiEvent(UiEvent::RoomListChanged),
            initial_attention_diagnostic(7, 2, true),
            AppEffect::EmitUiEvent(UiEvent::NativeAttentionChanged),
            AppEffect::NotifySearchCrawlerRoomsAvailable {
                room_ids: vec!["room-a".to_owned(), "room-b".to_owned()],
                latest_event_ids: Default::default(),
                disabled_room_ids: Default::default(),
                settings: search_crawler_settings_standard(),
            },
            AppEffect::SubscribeTimeline {
                room_id: "room-b".to_owned(),
            },
            AppEffect::EmitUiEvent(UiEvent::TimelineChanged {
                room_id: "room-b".to_owned(),
            }),
            AppEffect::EmitUiEvent(UiEvent::ThreadChanged),
        ]
    );
}

#[test]
fn room_list_update_moves_active_room_when_it_disappears_from_selected_space() {
    let mut state = AppState {
        session: SessionState::Ready(session_info()),
        spaces: vec![SpaceSummary {
            space_id: "space-a".to_owned(),
            raw_name: None,
            display_name: "Space A".to_owned(),
            avatar: None,
            join_rule: None,
            topic: None,
            child_room_ids: vec!["room-a".to_owned()],
            parent_side_child_room_ids: vec!["room-a".to_owned()],
            order: None,
        }],
        rooms: vec![RoomSummary {
            display_name_placeholder: None,
            display_label_placeholder: None,
            room_id: "room-a".to_owned(),
            display_name: "Room A".to_owned(),
            display_label: "Room A".to_owned(),
            original_display_label: "Room A".to_owned(),
            avatar: None,
            is_dm: false,
            dm_user_ids: Vec::new(),
            tags: RoomTags::default(),
            unread_count: 5,
            notification_count: 5,
            highlight_count: 0,
            thread_unread_count: 0,
            thread_highlight_count: 0,
            marked_unread: false,
            recency_stamp: None,
            conversation_activity: None,
            latest_event: None,
            parent_space_ids: vec!["space-a".to_owned()],
            dm_space_ids: Vec::new(),
            is_encrypted: false,
            joined_members: 0,
        }]
        .into(),
        navigation: koushi_state::NavigationState {
            active_space_id: Some("space-a".to_owned()),
            active_room_id: Some("room-a".to_owned()),
            ..Default::default()
        },
        timeline: TimelinePaneState {
            room_id: Some("room-a".to_owned()),
            is_subscribed: true,
            is_paginating_backwards: false,
            composer: Default::default(),
            submission_registry: Default::default(),
            scheduled_send_capability: Default::default(),
            scheduled_sends: Vec::new(),
            staged_uploads: Vec::new(),
            media_gallery: Vec::new(),
            media_gallery_pagination: Default::default(),
            display_media: Default::default(),
            media_downloads: Default::default(),
            reply_quote_thumbnails: Default::default(),
            continuity: Default::default(),
        },
        ..AppState::default()
    };

    let effects = reduce(
        &mut state,
        AppAction::RoomListUpdated {
            spaces: vec![SpaceSummary {
                space_id: "space-a".to_owned(),
                raw_name: None,
                display_name: "Space A".to_owned(),
                avatar: None,
                join_rule: None,
                topic: None,
                child_room_ids: vec!["room-b".to_owned()],
                parent_side_child_room_ids: vec!["room-b".to_owned()],
                order: None,
            }],
            rooms: vec![RoomSummary {
                display_name_placeholder: None,
                display_label_placeholder: None,
                room_id: "room-b".to_owned(),
                display_name: "Room B".to_owned(),
                display_label: "Room B".to_owned(),
                original_display_label: "Room B".to_owned(),
                avatar: None,
                is_dm: false,
                dm_user_ids: Vec::new(),
                tags: RoomTags::default(),
                unread_count: 2,
                notification_count: 2,
                highlight_count: 0,
                thread_unread_count: 0,
                thread_highlight_count: 0,
                marked_unread: false,
                recency_stamp: None,
                conversation_activity: None,
                latest_event: None,
                parent_space_ids: vec!["space-a".to_owned()],
                dm_space_ids: Vec::new(),
                is_encrypted: false,
                joined_members: 0,
            }],
        },
    );

    assert_eq!(state.navigation.active_space_id.as_deref(), Some("space-a"));
    assert_eq!(state.navigation.active_room_id.as_deref(), Some("room-b"));
    assert_eq!(state.timeline.room_id.as_deref(), Some("room-b"));
    assert!(!state.timeline.is_subscribed);
    assert_eq!(
        effects,
        vec![
            AppEffect::EmitUiEvent(UiEvent::RoomListChanged),
            initial_attention_diagnostic(2, 1, false),
            AppEffect::EmitUiEvent(UiEvent::NativeAttentionChanged),
            AppEffect::NotifySearchCrawlerRoomsAvailable {
                room_ids: vec!["room-b".to_owned()],
                latest_event_ids: Default::default(),
                disabled_room_ids: Default::default(),
                settings: search_crawler_settings_standard(),
            },
            AppEffect::EmitUiEvent(UiEvent::TimelineChanged {
                room_id: "room-a".to_owned(),
            }),
            AppEffect::SubscribeTimeline {
                room_id: "room-b".to_owned(),
            },
            AppEffect::EmitUiEvent(UiEvent::TimelineChanged {
                room_id: "room-b".to_owned(),
            }),
        ]
    );
}

#[test]
fn room_list_update_keeps_active_dm_global_with_selected_space() {
    let mut state = AppState {
        session: SessionState::Ready(session_info()),
        spaces: spaces(),
        rooms: rooms().into(),
        navigation: koushi_state::NavigationState {
            active_space_id: Some("space-a".to_owned()),
            active_room_id: Some("dm-a".to_owned()),
            ..Default::default()
        },
        timeline: TimelinePaneState {
            room_id: Some("dm-a".to_owned()),
            is_subscribed: true,
            is_paginating_backwards: false,
            composer: Default::default(),
            submission_registry: Default::default(),
            scheduled_send_capability: Default::default(),
            scheduled_sends: Vec::new(),
            staged_uploads: Vec::new(),
            media_gallery: Vec::new(),
            media_gallery_pagination: Default::default(),
            display_media: Default::default(),
            media_downloads: Default::default(),
            reply_quote_thumbnails: Default::default(),
            continuity: Default::default(),
        },
        ..AppState::default()
    };

    let effects = reduce(
        &mut state,
        AppAction::RoomListUpdated {
            spaces: vec![SpaceSummary {
                space_id: "space-a".to_owned(),
                raw_name: None,
                display_name: "Space A".to_owned(),
                avatar: None,
                join_rule: None,
                topic: None,
                child_room_ids: vec!["room-a".to_owned()],
                parent_side_child_room_ids: vec!["room-a".to_owned()],
                order: None,
            }],
            rooms: rooms(),
        },
    );

    assert_eq!(state.navigation.active_space_id.as_deref(), Some("space-a"));
    assert_eq!(state.navigation.active_room_id.as_deref(), Some("dm-a"));
    assert_eq!(state.timeline.room_id.as_deref(), Some("dm-a"));
    assert!(state.timeline.is_subscribed);
    assert_eq!(
        effects,
        vec![
            AppEffect::EmitUiEvent(UiEvent::RoomListChanged),
            initial_attention_diagnostic(10, 3, false),
            AppEffect::EmitUiEvent(UiEvent::NativeAttentionChanged),
            AppEffect::NotifySearchCrawlerRoomsAvailable {
                room_ids: vec![
                    "room-a".to_owned(),
                    "dm-a".to_owned(),
                    "global-room".to_owned(),
                ],
                latest_event_ids: Default::default(),
                disabled_room_ids: Default::default(),
                settings: search_crawler_settings_standard(),
            },
        ]
    );
}

/// #1166: the access slice rides its room-list snapshot's generation/source
/// decision: an authoritative projection replaces it, a provisional one merges,
/// a stale one is ignored, a local leave prunes the room, and the restricted
/// allow-condition facts travel with the join rule.
#[test]
fn room_access_projection_follows_its_room_list_snapshot() {
    use koushi_state::{RestrictedConditions, RoomAccessCondition};

    fn condition(
        join_rule: koushi_state::RoomJoinRule,
        restricted: Option<RestrictedConditions>,
    ) -> koushi_state::RoomAccessObservation {
        koushi_state::RoomAccessObservation {
            access: RoomAccessCondition {
                join_rule: Some(join_rule),
                restricted,
                allow_targets: Vec::new(),
            },
            history_visibility: koushi_state::RoomHistoryVisibility::Shared,
        }
    }

    let mut state = ready_state();
    assert!(state.room_access.is_empty());

    // The room-list service must be loading this generation/source before an
    // authoritative snapshot for it is accepted.
    state.room_list.readiness = koushi_state::RoomListReadiness::Loading {
        source: koushi_state::RoomListSource::Live,
        generation: 1,
    };
    reduce(
        &mut state,
        AppAction::RoomListSnapshotAuthoritative {
            generation: 1,
            source: koushi_state::RoomListSource::Live,
            spaces: Vec::new(),
            rooms: rooms(),
            invites: Vec::new(),
        },
    );
    let effects = reduce(
        &mut state,
        AppAction::RoomAccessUpdated {
            generation: 1,
            source: koushi_state::RoomListSource::Live,
            authoritative: true,
            observations: BTreeMap::from([
                (
                    "room-a".to_owned(),
                    condition(
                        koushi_state::RoomJoinRule::Restricted,
                        Some(RestrictedConditions::ConfirmedEmpty),
                    ),
                ),
                (
                    "global-room".to_owned(),
                    condition(koushi_state::RoomJoinRule::Knock, None),
                ),
            ]),
        },
    );
    assert_eq!(
        effects,
        vec![AppEffect::EmitUiEvent(UiEvent::RoomListChanged)]
    );
    assert_eq!(
        state
            .room_access
            .get("room-a")
            .and_then(|access| access.join_rule),
        Some(koushi_state::RoomJoinRule::Restricted)
    );
    assert_eq!(
        state
            .room_access
            .get("room-a")
            .and_then(|access| access.restricted),
        Some(RestrictedConditions::ConfirmedEmpty)
    );
    assert_eq!(
        state
            .room_access
            .get("global-room")
            .and_then(|access| access.restricted),
        None,
        "a non-restricted rule carries no allow-condition claim"
    );

    // The same observations are not an event.
    let unchanged = state
        .room_access_observed
        .iter()
        .map(|(room_id, observation)| (room_id.clone(), observation.clone()))
        .collect();
    assert!(
        reduce(
            &mut state,
            AppAction::RoomAccessUpdated {
                generation: 1,
                source: koushi_state::RoomListSource::Live,
                authoritative: true,
                observations: unchanged,
            },
        )
        .is_empty()
    );

    // A stale snapshot (different generation) cannot overwrite it.
    assert!(
        reduce(
            &mut state,
            AppAction::RoomAccessUpdated {
                generation: 0,
                source: koushi_state::RoomListSource::Live,
                authoritative: true,
                observations: BTreeMap::from([(
                    "room-a".to_owned(),
                    condition(koushi_state::RoomJoinRule::Invite, None),
                )]),
            },
        )
        .is_empty()
    );
    assert_eq!(
        state
            .room_access
            .get("room-a")
            .and_then(|access| access.join_rule),
        Some(koushi_state::RoomJoinRule::Restricted)
    );

    // A provisional projection merges instead of erasing the rest.
    state.room_list.readiness = koushi_state::RoomListReadiness::Loading {
        source: koushi_state::RoomListSource::Live,
        generation: 2,
    };
    reduce(
        &mut state,
        AppAction::RoomListSnapshotProvisional {
            generation: 2,
            source: koushi_state::RoomListSource::Live,
            spaces: Vec::new(),
            rooms: rooms(),
            invites: Vec::new(),
        },
    );
    reduce(
        &mut state,
        AppAction::RoomAccessUpdated {
            generation: 2,
            source: koushi_state::RoomListSource::Live,
            authoritative: false,
            observations: BTreeMap::from([(
                "room-a".to_owned(),
                condition(
                    koushi_state::RoomJoinRule::Restricted,
                    Some(RestrictedConditions::MembershipOnly),
                ),
            )]),
        },
    );
    assert_eq!(
        state
            .room_access
            .get("room-a")
            .and_then(|access| access.restricted),
        Some(RestrictedConditions::MembershipOnly),
        "a provisional projection updates the room it carries"
    );
    assert_eq!(
        state
            .room_access
            .get("global-room")
            .and_then(|access| access.join_rule),
        Some(koushi_state::RoomJoinRule::Knock),
        "a provisional projection keeps the rooms it does not carry"
    );

    // A local leave removes the room's condition with the room.
    reduce(
        &mut state,
        AppAction::RoomLeftLocally {
            room_id: "room-a".to_owned(),
        },
    );
    assert!(!state.room_access.contains_key("room-a"));

    // A later provisional snapshot that still carries the left room must not
    // resurrect its condition: the room is filtered out of the accepted list, so
    // its access entry is filtered out with it.
    state.room_list.readiness = koushi_state::RoomListReadiness::Loading {
        source: koushi_state::RoomListSource::Live,
        generation: 3,
    };
    reduce(
        &mut state,
        AppAction::RoomListSnapshotProvisional {
            generation: 3,
            source: koushi_state::RoomListSource::Live,
            spaces: Vec::new(),
            rooms: rooms(),
            invites: Vec::new(),
        },
    );
    reduce(
        &mut state,
        AppAction::RoomAccessUpdated {
            generation: 3,
            source: koushi_state::RoomListSource::Live,
            authoritative: false,
            observations: BTreeMap::from([
                (
                    "room-a".to_owned(),
                    condition(koushi_state::RoomJoinRule::Public, None),
                ),
                (
                    "global-room".to_owned(),
                    condition(koushi_state::RoomJoinRule::Invite, None),
                ),
            ]),
        },
    );
    assert!(
        !state.room_access.contains_key("room-a"),
        "a stale provisional payload must not resurrect a left room's condition"
    );
    assert_eq!(
        state
            .room_access
            .get("global-room")
            .and_then(|access| access.join_rule),
        Some(koushi_state::RoomJoinRule::Invite),
        "a retained room still gains its projected condition"
    );

    // Retiring the session withdraws the whole slice.
    reduce(&mut state, AppAction::LogoutRequested);
    assert!(state.room_access.is_empty());
}

#[test]
fn room_access_projection_is_ignored_without_a_ready_session() {
    let mut state = AppState::default();
    let effects = reduce(
        &mut state,
        AppAction::RoomAccessUpdated {
            generation: 0,
            source: koushi_state::RoomListSource::Cache,
            authoritative: false,
            observations: BTreeMap::from([(
                "room-a".to_owned(),
                koushi_state::RoomAccessObservation {
                    access: koushi_state::RoomAccessCondition {
                        join_rule: Some(koushi_state::RoomJoinRule::Public),
                        restricted: None,
                        allow_targets: Vec::new(),
                    },
                    history_visibility: koushi_state::RoomHistoryVisibility::Joined,
                },
            )]),
        },
    );
    assert!(effects.is_empty());
    assert!(state.room_access.is_empty());
}
