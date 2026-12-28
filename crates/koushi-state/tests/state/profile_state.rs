use koushi_state::{
    AppAction, AppEffect, AppState, AvatarImage, AvatarThumbnailState, InvitePreview,
    LiveEventReceipts, LiveReadReceipt, LocalUserAliasUpdateState, OwnProfile,
    ProfileDisplayChange, ProfileResolutionInput, ProfileResolutionSource, ProfileUpdateRequest,
    ProfileUpdateState, RoomSummary, RoomTags, SessionInfo, SessionState, SpaceSummary, UiEvent,
    UserProfile, reduce, resolve_optional_user_display_name, resolve_people_label,
    resolve_user_display_name,
};
use std::collections::BTreeMap;

fn ready_state() -> AppState {
    AppState {
        session: SessionState::Ready(SessionInfo {
            homeserver: "http://127.0.0.1:6167".to_owned(),
            user_id: "@qa:localhost".to_owned(),
            device_id: "LOCALDEVICE".to_owned(),
            authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
        }),
        ..AppState::default()
    }
}

#[test]
fn relevant_room_profile_precedes_global_profile_cache() {
    let resolved = resolve_people_label(ProfileResolutionInput {
        user_id: None,
        local_alias: None,
        relevant_room_label: Some("Relevant room"),
        space_room_label: Some("Space room"),
        payload_label: None,
        cached_label: Some("Cached"),
        local_homeserver_label: None,
    });
    assert_eq!(resolved.label, "Relevant room");
    assert_eq!(resolved.source, ProfileResolutionSource::RelevantRoom);
}

#[test]
fn global_profile_cache_prevents_unknown_when_payload_label_is_missing() {
    let resolved = resolve_people_label(ProfileResolutionInput {
        user_id: None,
        local_alias: None,
        relevant_room_label: None,
        space_room_label: None,
        payload_label: None,
        cached_label: Some("Locally cached"),
        local_homeserver_label: None,
    });
    assert_eq!(resolved.label, "Locally cached");
    assert_eq!(resolved.source, ProfileResolutionSource::GlobalCache);
}

#[test]
fn local_alias_precedes_relevant_room_and_payload_labels() {
    let resolved = resolve_people_label(ProfileResolutionInput {
        user_id: None,
        local_alias: Some("Private alias"),
        relevant_room_label: Some("Room name"),
        space_room_label: Some("Space name"),
        payload_label: Some("Payload name"),
        cached_label: Some("Cached name"),
        local_homeserver_label: Some("Homeserver name"),
    });
    assert_eq!(resolved.label, "Private alias");
    assert_eq!(resolved.source, ProfileResolutionSource::LocalAlias);
}

#[test]
fn account_name_labels_a_person_without_any_display_name() {
    let resolved = resolve_people_label(ProfileResolutionInput {
        user_id: Some("@frank:example.invalid"),
        local_alias: None,
        relevant_room_label: None,
        space_room_label: None,
        payload_label: None,
        cached_label: None,
        local_homeserver_label: None,
    });
    assert_eq!(resolved.label, "frank");
    assert_eq!(resolved.source, ProfileResolutionSource::AccountName);
}

#[test]
fn account_name_fallback_keeps_the_alias_rule_and_the_unresolved_token() {
    let aliased = resolve_people_label(ProfileResolutionInput {
        user_id: Some("@frank:example.invalid"),
        local_alias: Some("Private alias"),
        relevant_room_label: None,
        space_room_label: None,
        payload_label: None,
        cached_label: None,
        local_homeserver_label: None,
    });
    assert_eq!(aliased.label, "Private alias");
    assert_eq!(aliased.source, ProfileResolutionSource::LocalAlias);

    let unusable_id = resolve_people_label(ProfileResolutionInput {
        user_id: Some("@frank"),
        local_alias: None,
        relevant_room_label: None,
        space_room_label: None,
        payload_label: None,
        cached_label: None,
        local_homeserver_label: None,
    });
    assert_eq!(unusable_id.label, "Unknown user");
    assert_eq!(unusable_id.source, ProfileResolutionSource::Unresolved);
}

#[test]
fn profile_resolution_debug_redacts_inputs_and_results() {
    let input = ProfileResolutionInput {
        user_id: None,
        local_alias: Some("Private alias"),
        relevant_room_label: Some("Room label"),
        space_room_label: Some("Space label"),
        payload_label: Some("Payload label"),
        cached_label: Some("Cached label"),
        local_homeserver_label: Some("mxc://example.invalid/private-avatar"),
    };
    let input_debug = format!("{input:?}");
    assert!(input_debug.contains("has_relevant_room_label"));
    assert!(!input_debug.contains("Private alias"));
    assert!(!input_debug.contains("Room label"));
    assert!(!input_debug.contains("Payload label"));
    assert!(!input_debug.contains("mxc://example.invalid/private-avatar"));

    let result = resolve_people_label(input);
    let result_debug = format!("{result:?}");
    assert!(result_debug.contains("source"));
    assert!(result_debug.contains("has_label"));
    assert!(!result_debug.contains("Private alias"));
}

fn avatar(mxc_uri: &str) -> AvatarImage {
    AvatarImage {
        mxc_uri: mxc_uri.to_owned(),
        thumbnail: AvatarThumbnailState::NotRequested,
    }
}

fn profile_changed(user_id: &str) -> Vec<AppEffect> {
    vec![AppEffect::EmitUiEvent(UiEvent::ProfileChanged(
        koushi_state::ProfileDisplayChange {
            user_ids: vec![user_id.to_owned()],
        },
    ))]
}

#[test]
fn avatar_thumbnail_update_refreshes_all_matching_receipt_copies() {
    let mut state = ready_state();
    let target_mxc = "mxc://example.invalid/shared-reader-avatar";
    let other_mxc = "mxc://example.invalid/other-reader-avatar";
    state.profile.users.insert(
        "@reader:localhost".to_owned(),
        UserProfile {
            user_id: "@reader:localhost".to_owned(),
            display_name: Some("Reader".to_owned()),
            display_label: "Reader".to_owned(),
            original_display_label: "Reader".to_owned(),
            mention_search_terms: Vec::new(),
            avatar: Some(avatar(target_mxc)),
        },
    );
    state.profile.room_users.insert(
        "!relevant:localhost".to_owned(),
        BTreeMap::from([(
            "@reader:localhost".to_owned(),
            UserProfile {
                user_id: "@reader:localhost".to_owned(),
                display_name: Some("Relevant reader".to_owned()),
                display_label: "Relevant reader".to_owned(),
                original_display_label: "Relevant reader".to_owned(),
                mention_search_terms: Vec::new(),
                avatar: Some(avatar(target_mxc)),
            },
        )])
        .into(),
    );

    for (room_id, event_id) in [
        ("!room-a:localhost", "$event-a:localhost"),
        ("!room-b:localhost", "$event-b:localhost"),
    ] {
        reduce(
            &mut state,
            AppAction::LiveRoomReceiptsWindowReconciled {
                room_id: room_id.to_owned(),
                scope: koushi_state::ReceiptScope::Main,
                scoped_event_ids: Vec::new(),
                receipts_by_event: vec![LiveEventReceipts {
                    event_id: event_id.to_owned(),
                    receipts: vec![
                        LiveReadReceipt {
                            user_id: "@reader:localhost".to_owned(),
                            display_name: Some("Reader".to_owned()),
                            original_display_label: "Reader".to_owned(),
                            avatar: Some(avatar(target_mxc)),
                            timestamp_ms: Some(2),
                        },
                        LiveReadReceipt {
                            user_id: "@other:localhost".to_owned(),
                            display_name: Some("Other".to_owned()),
                            original_display_label: "Other".to_owned(),
                            avatar: Some(avatar(other_mxc)),
                            timestamp_ms: Some(1),
                        },
                    ],
                }],
            },
        );
    }

    let ready = AvatarThumbnailState::Ready {
        source_ref: "avatar/0123456789abcdef".to_owned(),
        width: Some(18),
        height: Some(18),
        mime_type: Some("image/png".to_owned()),
    };
    let effects = reduce(
        &mut state,
        AppAction::AvatarThumbnailUpdated {
            mxc_uri: target_mxc.to_owned(),
            thumbnail: ready.clone(),
        },
    );

    assert_eq!(
        effects,
        vec![
            AppEffect::EmitUiEvent(UiEvent::ProfileChanged(ProfileDisplayChange {
                user_ids: vec!["@reader:localhost".to_owned()],
            },)),
            AppEffect::EmitUiEvent(UiEvent::LiveSignalsChanged),
        ]
    );
    assert_eq!(
        state.profile.room_users["!relevant:localhost"]["@reader:localhost"]
            .avatar
            .as_ref()
            .map(|avatar| &avatar.thumbnail),
        Some(&ready)
    );
    for (room_id, event_id) in [
        ("!room-a:localhost", "$event-a:localhost"),
        ("!room-b:localhost", "$event-b:localhost"),
    ] {
        let readers = &state.live_signals.rooms[room_id].receipts_by_event[event_id].readers;
        assert_eq!(
            readers[0].avatar.as_ref().map(|avatar| &avatar.thumbnail),
            Some(&ready)
        );
        assert_eq!(
            readers[1].avatar.as_ref().map(|avatar| &avatar.thumbnail),
            Some(&AvatarThumbnailState::NotRequested)
        );
    }

    assert!(
        reduce(
            &mut state,
            AppAction::AvatarThumbnailUpdated {
                mxc_uri: target_mxc.to_owned(),
                thumbnail: ready,
            },
        )
        .is_empty(),
        "an identical settled thumbnail must not churn live signals"
    );
    assert!(
        reduce(
            &mut state,
            AppAction::AvatarThumbnailUpdated {
                mxc_uri: "mxc://example.invalid/unrelated".to_owned(),
                thumbnail: AvatarThumbnailState::Loading { request_id: 99 },
            },
        )
        .is_empty(),
        "an unrelated MXC must be inert"
    );
}

#[test]
fn optional_people_facing_label_preserves_precedence_without_mxid_fallback() {
    let mut profiles = ready_state().profile;
    profiles.own.display_name = Some("Own Name".to_owned());
    profiles.users.insert(
        "@profile:example.invalid".to_owned(),
        UserProfile {
            user_id: "@profile:example.invalid".to_owned(),
            display_name: Some("Profile Name".to_owned()),
            display_label: String::new(),
            original_display_label: String::new(),
            mention_search_terms: Vec::new(),
            avatar: None,
        },
    );
    profiles.local_aliases.insert(
        "@aliased:example.invalid".to_owned(),
        "Local Alias".to_owned(),
    );

    assert_eq!(
        resolve_optional_user_display_name(
            &profiles,
            "@aliased:example.invalid",
            Some("Room Name"),
            Some("@me:example.invalid"),
        )
        .as_deref(),
        Some("Local Alias")
    );
    assert_eq!(
        resolve_optional_user_display_name(
            &profiles,
            "@room:example.invalid",
            Some("Room Name"),
            Some("@me:example.invalid"),
        )
        .as_deref(),
        Some("Room Name")
    );
    assert_eq!(
        resolve_optional_user_display_name(
            &profiles,
            "@profile:example.invalid",
            None,
            Some("@me:example.invalid"),
        )
        .as_deref(),
        Some("Profile Name")
    );
    assert_eq!(
        resolve_optional_user_display_name(
            &profiles,
            "@me:example.invalid",
            None,
            Some("@me:example.invalid"),
        )
        .as_deref(),
        Some("Own Name")
    );
    assert_eq!(
        resolve_optional_user_display_name(
            &profiles,
            "@unknown:example.invalid",
            None,
            Some("@me:example.invalid"),
        )
        .as_deref(),
        None
    );
    assert_eq!(
        resolve_optional_user_display_name(&profiles, "   ", None, Some("@me:example.invalid")),
        None
    );
}

#[test]
fn own_profile_updates_are_rust_owned_and_require_ready_session() {
    let profile = OwnProfile {
        display_name: Some("QA User".to_owned()),
        avatar: Some(avatar("mxc://localhost/qa-avatar")),
    };

    let mut signed_out = AppState::default();
    reduce(
        &mut signed_out,
        AppAction::OwnProfileUpdated {
            profile: profile.clone(),
        },
    );
    assert_eq!(signed_out.profile.own, OwnProfile::default());

    let mut state = ready_state();
    let effects = reduce(
        &mut state,
        AppAction::OwnProfileUpdated {
            profile: profile.clone(),
        },
    );

    assert_eq!(state.profile.own, profile);
    assert_eq!(effects, profile_changed("@qa:localhost"));
}

#[test]
fn user_profile_cache_merges_partial_rust_snapshots() {
    let mut state = ready_state();

    reduce(
        &mut state,
        AppAction::UserProfilesUpdated {
            profiles: vec![
                UserProfile {
                    user_id: "@bob:localhost".to_owned(),
                    display_name: Some("Bob".to_owned()),
                    display_label: String::new(),
                    original_display_label: String::new(),
                    mention_search_terms: Vec::new(),
                    avatar: Some(avatar("mxc://localhost/bob-avatar")),
                },
                UserProfile {
                    user_id: "@alice:localhost".to_owned(),
                    display_name: Some("Alice".to_owned()),
                    display_label: String::new(),
                    original_display_label: String::new(),
                    mention_search_terms: Vec::new(),
                    avatar: None,
                },
            ],
        },
    );

    assert_eq!(
        state.profile.users.keys().cloned().collect::<Vec<_>>(),
        vec!["@alice:localhost".to_owned(), "@bob:localhost".to_owned()]
    );
    assert_eq!(
        state.profile.users["@bob:localhost"].avatar,
        Some(avatar("mxc://localhost/bob-avatar"))
    );

    reduce(
        &mut state,
        AppAction::UserProfilesUpdated {
            profiles: vec![UserProfile {
                user_id: "@carol:localhost".to_owned(),
                display_name: Some("Carol".to_owned()),
                display_label: String::new(),
                original_display_label: String::new(),
                mention_search_terms: Vec::new(),
                avatar: None,
            }],
        },
    );
    assert_eq!(
        state.profile.users.keys().cloned().collect::<Vec<_>>(),
        vec![
            "@alice:localhost".to_owned(),
            "@bob:localhost".to_owned(),
            "@carol:localhost".to_owned()
        ]
    );
    assert_eq!(
        state.profile.users["@bob:localhost"].avatar,
        Some(avatar("mxc://localhost/bob-avatar"))
    );
}

#[test]
fn profile_update_state_is_request_correlated() {
    let mut state = ready_state();

    reduce(
        &mut state,
        AppAction::ProfileUpdateRequested {
            request_id: 7,
            request: ProfileUpdateRequest::SetDisplayName {
                display_name: Some("New QA Name".to_owned()),
            },
        },
    );
    assert_eq!(
        state.profile.update,
        ProfileUpdateState::SettingDisplayName {
            request_id: 7,
            display_name: Some("New QA Name".to_owned()),
        }
    );

    reduce(
        &mut state,
        AppAction::ProfileUpdateRequested {
            request_id: 8,
            request: ProfileUpdateRequest::SetAvatar {
                mime_type: "image/png".to_owned(),
                byte_count: 42,
            },
        },
    );
    assert_eq!(
        state.profile.update,
        ProfileUpdateState::SettingDisplayName {
            request_id: 7,
            display_name: Some("New QA Name".to_owned()),
        }
    );

    reduce(
        &mut state,
        AppAction::ProfileUpdateSucceeded {
            request_id: 999,
            profile: OwnProfile {
                display_name: Some("Stale".to_owned()),
                avatar: None,
            },
        },
    );
    assert_eq!(
        state.profile.update,
        ProfileUpdateState::SettingDisplayName {
            request_id: 7,
            display_name: Some("New QA Name".to_owned()),
        }
    );

    reduce(
        &mut state,
        AppAction::ProfileUpdateSucceeded {
            request_id: 7,
            profile: OwnProfile {
                display_name: Some("New QA Name".to_owned()),
                avatar: Some(avatar("mxc://localhost/new-avatar")),
            },
        },
    );
    assert_eq!(state.profile.update, ProfileUpdateState::Idle);
    assert_eq!(
        state.profile.own,
        OwnProfile {
            display_name: Some("New QA Name".to_owned()),
            avatar: Some(avatar("mxc://localhost/new-avatar")),
        }
    );
}

#[test]
fn profile_update_failure_requires_matching_in_flight_request() {
    let mut state = ready_state();

    reduce(
        &mut state,
        AppAction::ProfileUpdateFailed {
            request_id: 1,
            message: "network".to_owned(),
        },
    );
    assert_eq!(state.profile.update, ProfileUpdateState::Idle);
    assert!(state.errors.is_empty());

    reduce(
        &mut state,
        AppAction::ProfileUpdateRequested {
            request_id: 2,
            request: ProfileUpdateRequest::SetAvatar {
                mime_type: "image/jpeg".to_owned(),
                byte_count: 11,
            },
        },
    );
    reduce(
        &mut state,
        AppAction::ProfileUpdateFailed {
            request_id: 2,
            message: "network".to_owned(),
        },
    );

    assert_eq!(state.profile.update, ProfileUpdateState::Idle);
    assert_eq!(state.errors.len(), 1);
    assert_eq!(state.errors[0].code, "profile_update_failed");
}

#[test]
fn local_user_aliases_load_set_clear_and_settle_with_request_correlation() {
    let mut signed_out = AppState::default();
    reduce(
        &mut signed_out,
        AppAction::LocalUserAliasesLoaded {
            aliases: BTreeMap::from([("@bob:localhost".to_owned(), "Bobby".to_owned())]),
        },
    );
    assert!(signed_out.profile.local_aliases.is_empty());

    let mut state = ready_state();
    let effects = reduce(
        &mut state,
        AppAction::LocalUserAliasesLoaded {
            aliases: BTreeMap::from([("@bob:localhost".to_owned(), "Bobby".to_owned())]),
        },
    );
    assert_eq!(
        state
            .profile
            .local_aliases
            .get("@bob:localhost")
            .map(String::as_str),
        Some("Bobby")
    );
    assert_eq!(effects, profile_changed("@bob:localhost"));

    let effects = reduce(
        &mut state,
        AppAction::LocalUserAliasUpdateRequested {
            request_id: 7,
            user_id: "@bob:localhost".to_owned(),
            alias: Some("  Robert  ".to_owned()),
        },
    );
    assert_eq!(
        state
            .profile
            .local_aliases
            .get("@bob:localhost")
            .map(String::as_str),
        Some("Robert")
    );
    assert_eq!(
        state.profile.local_alias_update,
        LocalUserAliasUpdateState::Saving { request_id: 7 }
    );
    assert_eq!(effects, profile_changed("@bob:localhost"));

    reduce(
        &mut state,
        AppAction::LocalUserAliasUpdateRequested {
            request_id: 8,
            user_id: "@alice:localhost".to_owned(),
            alias: Some("Alice Alias".to_owned()),
        },
    );
    assert!(!state.profile.local_aliases.contains_key("@alice:localhost"));

    reduce(
        &mut state,
        AppAction::LocalUserAliasUpdateFailed {
            request_id: 99,
            message: "network".to_owned(),
        },
    );
    assert_eq!(
        state.profile.local_alias_update,
        LocalUserAliasUpdateState::Saving { request_id: 7 }
    );

    let effects = reduce(
        &mut state,
        AppAction::LocalUserAliasUpdateSucceeded { request_id: 7 },
    );
    assert_eq!(
        effects,
        vec![AppEffect::EmitUiEvent(UiEvent::ProfileChanged(
            Default::default()
        ))],
        "status completion must not relabel users"
    );
    assert_eq!(
        state.profile.local_alias_update,
        LocalUserAliasUpdateState::Idle
    );

    let effects = reduce(
        &mut state,
        AppAction::LocalUserAliasUpdateRequested {
            request_id: 9,
            user_id: "@bob:localhost".to_owned(),
            alias: Some(" ".to_owned()),
        },
    );
    assert!(!state.profile.local_aliases.contains_key("@bob:localhost"));
    assert_eq!(
        effects,
        profile_changed("@bob:localhost"),
        "removal must retain the deleted alias identity"
    );

    reduce(
        &mut state,
        AppAction::LocalUserAliasesLoaded {
            aliases: BTreeMap::from([("@old:localhost".to_owned(), "Old".to_owned())]),
        },
    );
    let effects = reduce(
        &mut state,
        AppAction::LocalUserAliasesLoaded {
            aliases: BTreeMap::from([("@new:localhost".to_owned(), "New".to_owned())]),
        },
    );
    assert_eq!(
        effects,
        vec![AppEffect::EmitUiEvent(UiEvent::ProfileChanged(
            koushi_state::ProfileDisplayChange {
                user_ids: vec!["@old:localhost".to_owned(), "@new:localhost".to_owned()],
            }
        ))],
        "replacement must include removed and newly loaded aliases"
    );
}

#[test]
fn local_user_aliases_take_precedence_in_display_name_resolution() {
    let mut state = ready_state();
    state.profile.users.insert(
        "@bob:localhost".to_owned(),
        UserProfile {
            user_id: "@bob:localhost".to_owned(),
            display_name: Some("Bob".to_owned()),
            display_label: String::new(),
            original_display_label: String::new(),
            mention_search_terms: Vec::new(),
            avatar: None,
        },
    );
    reduce(
        &mut state,
        AppAction::LocalUserAliasesLoaded {
            aliases: BTreeMap::from([("@bob:localhost".to_owned(), "Bobby".to_owned())]),
        },
    );

    assert_eq!(
        resolve_user_display_name(
            &state.profile,
            "@bob:localhost",
            Some("Robert"),
            Some("@qa:localhost")
        ),
        "Bobby"
    );
    assert_eq!(
        resolve_user_display_name(
            &state.profile,
            "@alice:localhost",
            Some("Alice"),
            Some("@qa:localhost")
        ),
        "Alice"
    );
    assert_eq!(
        resolve_user_display_name(
            &state.profile,
            "@carol:localhost",
            None,
            Some("@qa:localhost")
        ),
        "@carol:localhost"
    );
}

#[test]
fn local_user_aliases_project_profile_display_labels_and_mention_search_terms() {
    let mut state = ready_state();

    reduce(
        &mut state,
        AppAction::UserProfilesUpdated {
            profiles: vec![
                UserProfile {
                    user_id: "@bob:localhost".to_owned(),
                    display_name: Some("Bob Upstream".to_owned()),
                    display_label: String::new(),
                    original_display_label: String::new(),
                    mention_search_terms: Vec::new(),
                    avatar: None,
                },
                UserProfile {
                    user_id: "@carol:localhost".to_owned(),
                    display_name: None,
                    display_label: String::new(),
                    original_display_label: String::new(),
                    mention_search_terms: Vec::new(),
                    avatar: None,
                },
            ],
        },
    );
    reduce(
        &mut state,
        AppAction::LocalUserAliasesLoaded {
            aliases: BTreeMap::from([("@bob:localhost".to_owned(), "Bobby Local".to_owned())]),
        },
    );

    assert_eq!(
        state
            .profile
            .users
            .get("@bob:localhost")
            .map(|profile| profile.display_label.as_str()),
        Some("Bobby Local")
    );
    assert_eq!(
        state
            .profile
            .users
            .get("@carol:localhost")
            .map(|profile| profile.display_label.as_str()),
        Some("@carol:localhost")
    );
    assert_eq!(
        state
            .profile
            .users
            .get("@bob:localhost")
            .map(|profile| profile.original_display_label.as_str()),
        Some("Bob Upstream")
    );
    assert_eq!(
        state
            .profile
            .users
            .get("@carol:localhost")
            .map(|profile| profile.original_display_label.as_str()),
        Some("@carol:localhost")
    );
    assert_eq!(
        state
            .profile
            .users
            .get("@bob:localhost")
            .map(|profile| profile.mention_search_terms.clone())
            .unwrap_or_default(),
        vec![
            "Bobby Local".to_owned(),
            "Bob Upstream".to_owned(),
            "@bob:localhost".to_owned(),
        ]
    );

    reduce(
        &mut state,
        AppAction::LocalUserAliasUpdateRequested {
            request_id: 22,
            user_id: "@bob:localhost".to_owned(),
            alias: None,
        },
    );

    assert_eq!(
        state
            .profile
            .users
            .get("@bob:localhost")
            .map(|profile| profile.display_label.as_str()),
        Some("Bob Upstream")
    );
}

#[test]
fn local_user_aliases_project_receipt_original_display_labels() {
    let mut state = ready_state();

    reduce(
        &mut state,
        AppAction::UserProfilesUpdated {
            profiles: vec![UserProfile {
                user_id: "@bob:localhost".to_owned(),
                display_name: Some("Bob Upstream".to_owned()),
                display_label: String::new(),
                original_display_label: String::new(),
                mention_search_terms: Vec::new(),
                avatar: None,
            }],
        },
    );
    reduce(
        &mut state,
        AppAction::LocalUserAliasesLoaded {
            aliases: BTreeMap::from([("@bob:localhost".to_owned(), "Bobby".to_owned())]),
        },
    );

    let signals = koushi_state::LiveRoomSignalUpdate {
        receipts_by_event: vec![LiveEventReceipts {
            event_id: "$event:localhost".to_owned(),
            receipts: vec![LiveReadReceipt {
                user_id: "@bob:localhost".to_owned(),
                display_name: Some("Bob Room".to_owned()),
                original_display_label: String::new(),
                avatar: None,
                timestamp_ms: Some(200),
            }],
        }],
        fully_read_event_id: None,
        typing_user_ids: Vec::new(),
    }
    .into_room_signals_with_profiles(
        &state.profile,
        "!event-room:localhost",
        Some("@qa:localhost"),
    );
    let summary = signals
        .receipts_by_event
        .get("$event:localhost")
        .expect("receipt summary");

    assert_eq!(summary.readers[0].display_name.as_deref(), Some("Bobby"));
    assert_eq!(summary.readers[0].original_display_label, "Bob Room");
}

#[test]
fn local_user_aliases_debug_redacts_user_ids_and_aliases() {
    let mut profile = koushi_state::ProfileState {
        own: OwnProfile {
            display_name: Some("Visible Own Name".to_owned()),
            avatar: Some(AvatarImage {
                mxc_uri: "mxc://example.invalid/own-avatar".to_owned(),
                thumbnail: AvatarThumbnailState::NotRequested,
            }),
        },
        ..Default::default()
    };
    profile.users.insert(
        "@carol:localhost".to_owned(),
        UserProfile {
            user_id: "@carol:localhost".to_owned(),
            display_name: Some("Visible Carol".to_owned()),
            display_label: String::new(),
            original_display_label: String::new(),
            mention_search_terms: Vec::new(),
            avatar: Some(AvatarImage {
                mxc_uri: "mxc://example.invalid/carol-avatar".to_owned(),
                thumbnail: AvatarThumbnailState::NotRequested,
            }),
        },
    );
    profile
        .local_aliases
        .insert("@bob:localhost".to_owned(), "Bobby Private".to_owned());

    let debug = format!("{profile:?}");

    assert!(debug.contains("ProfileState"));
    assert!(debug.contains("user_count"));
    assert!(debug.contains("local_alias_count"));
    assert!(!debug.contains("Visible Own Name"));
    assert!(!debug.contains("Visible Carol"));
    assert!(!debug.contains("mxc://example.invalid"));
    assert!(!debug.contains("@carol:localhost"));
    assert!(!debug.contains("@bob:localhost"));
    assert!(!debug.contains("Bobby Private"));
}

#[test]
fn user_profile_debug_redacts_person_and_avatar_values() {
    let profile = UserProfile {
        user_id: "@carol:localhost".to_owned(),
        display_name: Some("Visible Carol".to_owned()),
        display_label: "Private Carol".to_owned(),
        original_display_label: "Private Carol".to_owned(),
        mention_search_terms: vec![
            "Private Carol".to_owned(),
            "Visible Carol".to_owned(),
            "@carol:localhost".to_owned(),
        ],
        avatar: Some(AvatarImage {
            mxc_uri: "mxc://example.invalid/carol-avatar".to_owned(),
            thumbnail: AvatarThumbnailState::Ready {
                source_ref: "avatar/1111111111111111".to_owned(),
                width: None,
                height: None,
                mime_type: Some("image/png".to_owned()),
            },
        }),
    };

    let debug = format!("{profile:?}");

    assert!(debug.contains("UserProfile"));
    assert!(debug.contains("has_avatar"));
    assert!(debug.contains("mention_search_terms"));
    assert!(!debug.contains("@carol:localhost"));
    assert!(!debug.contains("Visible Carol"));
    assert!(!debug.contains("Private Carol"));
    assert!(!debug.contains("mxc://example.invalid"));
    assert!(!debug.contains("data:image/png"));
}

#[test]
fn local_user_aliases_override_read_receipt_reader_labels() {
    let mut state = ready_state();
    state.profile.users.insert(
        "@bob:localhost".to_owned(),
        UserProfile {
            user_id: "@bob:localhost".to_owned(),
            display_name: Some("Bob".to_owned()),
            display_label: String::new(),
            original_display_label: String::new(),
            mention_search_terms: Vec::new(),
            avatar: None,
        },
    );
    reduce(
        &mut state,
        AppAction::LocalUserAliasesLoaded {
            aliases: BTreeMap::from([("@bob:localhost".to_owned(), "Bobby".to_owned())]),
        },
    );

    reduce(
        &mut state,
        AppAction::LiveRoomReceiptsWindowReconciled {
            room_id: "!room:localhost".to_owned(),
            scope: koushi_state::ReceiptScope::Main,
            scoped_event_ids: Vec::new(),
            receipts_by_event: vec![LiveEventReceipts {
                event_id: "$event:localhost".to_owned(),
                receipts: vec![LiveReadReceipt {
                    user_id: "@bob:localhost".to_owned(),
                    display_name: Some("Robert".to_owned()),
                    original_display_label: String::new(),
                    avatar: None,
                    timestamp_ms: Some(1),
                }],
            }],
        },
    );

    let summary = state.live_signals.rooms["!room:localhost"]
        .receipts_by_event
        .get("$event:localhost")
        .expect("receipt summary");
    assert_eq!(summary.readers[0].display_name.as_deref(), Some("Bobby"));
}

#[test]
fn relevant_room_observation_precedes_global_cache_for_seen_receipts() {
    let mut state = ready_state();
    state.profile.users.insert(
        "@room-user:localhost".to_owned(),
        UserProfile {
            user_id: "@room-user:localhost".to_owned(),
            display_name: Some("Global cache label".to_owned()),
            display_label: String::new(),
            original_display_label: String::new(),
            mention_search_terms: Vec::new(),
            avatar: None,
        },
    );
    reduce(
        &mut state,
        AppAction::LiveRoomProfilesObserved {
            room_id: "!room:localhost".to_owned(),
            profiles: vec![UserProfile {
                user_id: "@room-user:localhost".to_owned(),
                display_name: Some("Relevant room label".to_owned()),
                display_label: String::new(),
                original_display_label: String::new(),
                mention_search_terms: Vec::new(),
                avatar: None,
            }],
        },
    );
    reduce(
        &mut state,
        AppAction::LiveRoomReceiptsWindowReconciled {
            room_id: "!room:localhost".to_owned(),
            scope: koushi_state::ReceiptScope::Main,
            scoped_event_ids: Vec::new(),
            receipts_by_event: vec![LiveEventReceipts {
                event_id: "$room-seen:localhost".to_owned(),
                receipts: vec![LiveReadReceipt {
                    user_id: "@room-user:localhost".to_owned(),
                    display_name: None,
                    original_display_label: String::new(),
                    avatar: None,
                    timestamp_ms: Some(1),
                }],
            }],
        },
    );

    assert_eq!(
        state.live_signals.rooms["!room:localhost"].receipts_by_event["$room-seen:localhost"]
            .readers[0]
            .display_name
            .as_deref(),
        Some("Relevant room label")
    );
}

#[test]
fn profile_cache_updates_existing_receipt_after_space_child_observation() {
    let mut state = ready_state();
    reduce(
        &mut state,
        AppAction::LiveRoomReceiptsWindowReconciled {
            room_id: "!child:localhost".to_owned(),
            scope: koushi_state::ReceiptScope::Main,
            scoped_event_ids: Vec::new(),
            receipts_by_event: vec![LiveEventReceipts {
                event_id: "$seen:localhost".to_owned(),
                receipts: vec![LiveReadReceipt {
                    user_id: "@child:localhost".to_owned(),
                    display_name: None,
                    original_display_label: String::new(),
                    avatar: None,
                    timestamp_ms: Some(1),
                }],
            }],
        },
    );
    assert_eq!(
        state.live_signals.rooms["!child:localhost"].receipts_by_event["$seen:localhost"].readers
            [0]
        .display_name
        .as_deref(),
        Some("child")
    );

    reduce(
        &mut state,
        AppAction::UserProfilesUpdated {
            profiles: vec![UserProfile {
                user_id: "@child:localhost".to_owned(),
                display_name: Some("Observed child profile".to_owned()),
                display_label: String::new(),
                original_display_label: String::new(),
                mention_search_terms: Vec::new(),
                avatar: None,
            }],
        },
    );
    assert_eq!(
        state.live_signals.rooms["!child:localhost"].receipts_by_event["$seen:localhost"].readers
            [0]
        .display_name
        .as_deref(),
        Some("Observed child profile")
    );
}

#[test]
fn typing_user_labels_follow_profile_and_local_alias_updates_with_account_name_fallback() {
    let mut state = ready_state();

    reduce(
        &mut state,
        AppAction::TypingUsersUpdated {
            room_id: "!room:localhost".to_owned(),
            user_ids: vec!["@unknown:localhost".to_owned(), "@bob:localhost".to_owned()],
        },
    );
    assert_eq!(
        state.live_signals.rooms["!room:localhost"].typing_users,
        vec![
            koushi_state::LiveTypingUser {
                user_id: "@bob:localhost".to_owned(),
                display_label: Some("bob".to_owned()),
            },
            koushi_state::LiveTypingUser {
                user_id: "@unknown:localhost".to_owned(),
                display_label: Some("unknown".to_owned()),
            },
        ]
    );

    reduce(
        &mut state,
        AppAction::UserProfilesUpdated {
            profiles: vec![UserProfile {
                user_id: "@bob:localhost".to_owned(),
                display_name: Some("Bob Upstream".to_owned()),
                display_label: String::new(),
                original_display_label: String::new(),
                mention_search_terms: Vec::new(),
                avatar: None,
            }],
        },
    );
    assert_eq!(
        state.live_signals.rooms["!room:localhost"].typing_users[0]
            .display_label
            .as_deref(),
        Some("Bob Upstream")
    );

    reduce(
        &mut state,
        AppAction::LocalUserAliasesLoaded {
            aliases: BTreeMap::from([("@bob:localhost".to_owned(), "Bobby".to_owned())]),
        },
    );
    assert_eq!(
        state.live_signals.rooms["!room:localhost"].typing_users[0]
            .display_label
            .as_deref(),
        Some("Bobby")
    );
}

/// #2345: a typer known only through the room's member list (never posted, so
/// not in `profiles.users`) is named by the room profile, and one with no
/// display name by the account name, as the timeline labels them.
#[test]
fn typing_user_label_uses_room_member_profile_then_account_name() {
    let mut state = ready_state();
    reduce(
        &mut state,
        AppAction::LiveRoomProfilesObserved {
            room_id: "!room:localhost".to_owned(),
            profiles: vec![UserProfile {
                user_id: "@gina:localhost".to_owned(),
                display_name: Some("Gina Walsh".to_owned()),
                display_label: String::new(),
                original_display_label: String::new(),
                mention_search_terms: Vec::new(),
                avatar: None,
            }],
        },
    );

    for (typer, expected) in [
        ("@gina:localhost", "Gina Walsh"),
        ("@frank:localhost", "frank"),
    ] {
        reduce(
            &mut state,
            AppAction::TypingUsersUpdated {
                room_id: "!room:localhost".to_owned(),
                user_ids: vec![typer.to_owned()],
            },
        );
        assert_eq!(
            state.live_signals.rooms["!room:localhost"].typing_users[0]
                .display_label
                .as_deref(),
            Some(expected)
        );
    }

    // The member list arriving after the typing notice also updates the label.
    reduce(
        &mut state,
        AppAction::TypingUsersUpdated {
            room_id: "!room:localhost".to_owned(),
            user_ids: vec!["@hana:localhost".to_owned()],
        },
    );
    reduce(
        &mut state,
        AppAction::LiveRoomProfilesObserved {
            room_id: "!room:localhost".to_owned(),
            profiles: vec![UserProfile {
                user_id: "@hana:localhost".to_owned(),
                display_name: Some("Hana Late".to_owned()),
                display_label: String::new(),
                original_display_label: String::new(),
                mention_search_terms: Vec::new(),
                avatar: None,
            }],
        },
    );
    assert_eq!(
        state.live_signals.rooms["!room:localhost"].typing_users[0]
            .display_label
            .as_deref(),
        Some("Hana Late")
    );
}

#[test]
fn receipt_window_reconcile_clears_missing_scoped_events_and_preserves_outside_scope() {
    let mut state = ready_state();
    for event_id in [
        "$removed:localhost",
        "$updated:localhost",
        "$outside:localhost",
    ] {
        reduce(
            &mut state,
            AppAction::LiveRoomReceiptsWindowReconciled {
                room_id: "!room:localhost".to_owned(),
                scope: koushi_state::ReceiptScope::Main,
                scoped_event_ids: Vec::new(),
                receipts_by_event: vec![LiveEventReceipts {
                    event_id: event_id.to_owned(),
                    receipts: vec![LiveReadReceipt {
                        user_id: "@bob:localhost".to_owned(),
                        display_name: None,
                        original_display_label: String::new(),
                        avatar: None,
                        timestamp_ms: Some(1),
                    }],
                }],
            },
        );
    }

    reduce(
        &mut state,
        AppAction::LiveRoomReceiptsWindowReconciled {
            room_id: "!room:localhost".to_owned(),
            scope: koushi_state::ReceiptScope::Main,
            scoped_event_ids: vec![
                "$removed:localhost".to_owned(),
                "$updated:localhost".to_owned(),
            ],
            receipts_by_event: vec![LiveEventReceipts {
                event_id: "$updated:localhost".to_owned(),
                receipts: Vec::new(),
            }],
        },
    );

    let receipts = &state.live_signals.rooms["!room:localhost"].receipts_by_event;
    assert!(!receipts.contains_key("$removed:localhost"));
    assert_eq!(receipts["$updated:localhost"].total_count, 0);
    assert!(receipts.contains_key("$outside:localhost"));
}

#[test]
fn room_space_and_invite_summaries_surface_avatar_mxc() {
    let mut state = ready_state();

    reduce(
        &mut state,
        AppAction::RoomListUpdated {
            spaces: vec![SpaceSummary {
                space_id: "!space:localhost".to_owned(),
                raw_name: None,
                display_name: "Space".to_owned(),
                avatar: Some(avatar("mxc://localhost/space-avatar")),
                join_rule: None,
                topic: None,
                child_room_ids: vec!["!room:localhost".to_owned()],
                parent_side_child_room_ids: vec!["!room:localhost".to_owned()],
                order: None,
            }],
            rooms: vec![RoomSummary {
                display_name_placeholder: None,
                display_label_placeholder: None,
                room_id: "!room:localhost".to_owned(),
                display_name: "Room".to_owned(),
                display_label: "Room".to_owned(),
                original_display_label: "Room".to_owned(),
                avatar: Some(avatar("mxc://localhost/room-avatar")),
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
                parent_space_ids: vec!["!space:localhost".to_owned()],
                dm_space_ids: Vec::new(),
                is_encrypted: false,
                joined_members: 0,
            }],
        },
    );
    reduce(
        &mut state,
        AppAction::InviteListUpdated {
            invites: vec![InvitePreview {
                room_id: "!invite:localhost".to_owned(),
                display_name: "Invite".to_owned(),
                display_name_placeholder: None,
                avatar: Some(avatar("mxc://localhost/invite-avatar")),
                topic: None,
                inviter_display_name: Some("Inviter".to_owned()),
                inviter_user_id: Some("@inviter:localhost".to_owned()),
                is_dm: false,
                is_space: false,
            }],
        },
    );

    assert_eq!(
        state.spaces[0].avatar,
        Some(avatar("mxc://localhost/space-avatar"))
    );
    assert_eq!(
        state.rooms[0].avatar,
        Some(avatar("mxc://localhost/room-avatar"))
    );
    assert_eq!(
        state.invites[0].avatar,
        Some(avatar("mxc://localhost/invite-avatar"))
    );
}

#[test]
fn ignored_users_load_filters_invites_and_presence() {
    let mut state = ready_state();
    state.invites = vec![InvitePreview {
        room_id: "!invite:localhost".to_owned(),
        display_name: "Invite".to_owned(),
        display_name_placeholder: None,
        avatar: None,
        topic: None,
        inviter_display_name: Some("Inviter".to_owned()),
        inviter_user_id: Some("@ignored:localhost".to_owned()),
        is_dm: false,
        is_space: false,
    }];
    state.live_signals.presence.insert(
        "@ignored:localhost".to_owned(),
        koushi_state::PresenceKind::Online,
    );
    state.room_list.active_filter = koushi_state::RoomListFilter::Invites;

    let effects = reduce(
        &mut state,
        AppAction::IgnoredUsersLoaded {
            user_ids: ["@ignored:localhost".to_owned()].into_iter().collect(),
        },
    );

    assert!(
        state
            .profile
            .ignored_user_ids
            .contains("@ignored:localhost")
    );
    assert!(state.room_list.items.is_empty());
    assert!(state.live_signals.presence.is_empty());
    assert!(
        effects
            .iter()
            .any(|effect| matches!(effect, AppEffect::EmitUiEvent(UiEvent::ProfileChanged(_))))
    );
    assert!(
        effects
            .iter()
            .any(|effect| matches!(effect, AppEffect::EmitUiEvent(UiEvent::RoomListChanged)))
    );
}

#[test]
fn ignored_user_update_request_is_optimistic_and_sets_saving_state() {
    let mut state = ready_state();
    let effects = reduce(
        &mut state,
        AppAction::IgnoredUserUpdateRequested {
            request_id: 7,
            user_id: "@ignored:localhost".to_owned(),
            ignored: true,
        },
    );

    assert!(
        state
            .profile
            .ignored_user_ids
            .contains("@ignored:localhost")
    );
    assert_eq!(
        state.profile.ignored_user_update,
        koushi_state::IgnoredUserUpdateState::Saving { request_id: 7 }
    );
    assert!(
        effects
            .iter()
            .any(|effect| matches!(effect, AppEffect::EmitUiEvent(UiEvent::ProfileChanged(_))))
    );
}

#[test]
fn ignored_user_update_failed_reverts_optimistic_mutation() {
    let mut state = ready_state();
    reduce(
        &mut state,
        AppAction::IgnoredUserUpdateRequested {
            request_id: 7,
            user_id: "@ignored:localhost".to_owned(),
            ignored: true,
        },
    );
    assert!(
        state
            .profile
            .ignored_user_ids
            .contains("@ignored:localhost")
    );

    let effects = reduce(
        &mut state,
        AppAction::IgnoredUserUpdateFailed {
            request_id: 7,
            user_id: "@ignored:localhost".to_owned(),
            ignored: true,
            message: "failed".to_owned(),
        },
    );

    assert!(
        !state
            .profile
            .ignored_user_ids
            .contains("@ignored:localhost")
    );
    assert!(state.profile.ignored_user_update.is_idle());
    assert!(
        effects
            .iter()
            .any(|effect| matches!(effect, AppEffect::EmitUiEvent(UiEvent::ProfileChanged(_))))
    );
    assert!(
        effects
            .iter()
            .any(|effect| matches!(effect, AppEffect::EmitUiEvent(UiEvent::ErrorChanged)))
    );
}

#[test]
fn user_profile_avatar_thumbnail_is_preserved_across_partial_profile_update() {
    // Reproduces the DM-avatar flicker root cause: handle_user_profiles_updated previously
    // replaced state.profile.users wholesale, resetting NotRequested avatars even when
    // the same mxc_uri already had a Ready thumbnail in state.
    let mut state = ready_state();

    // Seed the user with a Ready thumbnail.
    let mxc = "mxc://example.test/bob-avatar";
    let ready_thumbnail = AvatarThumbnailState::Ready {
        source_ref: "avatar/2222222222222222".to_owned(),
        width: Some(64),
        height: Some(64),
        mime_type: Some("image/png".to_owned()),
    };
    state.profile.users.insert(
        "@bob:example.test".to_owned(),
        UserProfile {
            user_id: "@bob:example.test".to_owned(),
            display_name: Some("Bob".to_owned()),
            display_label: String::new(),
            original_display_label: String::new(),
            mention_search_terms: Vec::new(),
            avatar: Some(AvatarImage {
                mxc_uri: mxc.to_owned(),
                thumbnail: ready_thumbnail.clone(),
            }),
        },
    );

    // Dispatch UserProfilesUpdated carrying the same user with the same mxc_uri
    // but a NotRequested thumbnail (as a fresh sync observation would produce).
    reduce(
        &mut state,
        AppAction::UserProfilesUpdated {
            profiles: vec![UserProfile {
                user_id: "@bob:example.test".to_owned(),
                display_name: Some("Bob".to_owned()),
                display_label: String::new(),
                original_display_label: String::new(),
                mention_search_terms: Vec::new(),
                avatar: Some(AvatarImage {
                    mxc_uri: mxc.to_owned(),
                    thumbnail: AvatarThumbnailState::NotRequested,
                }),
            }],
        },
    );

    // The thumbnail must have been preserved from the known state, not reset.
    assert_eq!(
        state
            .profile
            .users
            .get("@bob:example.test")
            .and_then(|p| p.avatar.as_ref())
            .map(|a| &a.thumbnail),
        Some(&ready_thumbnail),
        "thumbnail was reset to NotRequested; DM avatar flicker fix did not apply"
    );
}

#[test]
fn profile_state_clears_with_session_views() {
    let mut state = ready_state();
    reduce(
        &mut state,
        AppAction::OwnProfileUpdated {
            profile: OwnProfile {
                display_name: Some("QA User".to_owned()),
                avatar: Some(avatar("mxc://localhost/qa-avatar")),
            },
        },
    );
    reduce(
        &mut state,
        AppAction::UserProfilesUpdated {
            profiles: vec![UserProfile {
                user_id: "@bob:localhost".to_owned(),
                display_name: Some("Bob".to_owned()),
                display_label: String::new(),
                original_display_label: String::new(),
                mention_search_terms: Vec::new(),
                avatar: Some(avatar("mxc://localhost/bob-avatar")),
            }],
        },
    );

    let effects = reduce(&mut state, AppAction::LogoutRequested);

    assert_eq!(state.profile.own, OwnProfile::default());
    assert!(state.profile.users.is_empty());
    assert!(
        effects
            .iter()
            .any(|effect| matches!(effect, AppEffect::EmitUiEvent(UiEvent::ProfileChanged(_))))
    );
}

#[test]
fn avatar_image_debug_redacts_mxc_uri_and_thumbnail_source_ref() {
    let image = AvatarImage {
        mxc_uri: "mxc://localhost/private-avatar".to_owned(),
        thumbnail: AvatarThumbnailState::Ready {
            source_ref: "avatar/3333333333333333".to_owned(),
            width: Some(64),
            height: Some(64),
            mime_type: Some("image/png".to_owned()),
        },
    };
    let debug = format!("{:?}", image);
    assert!(!debug.contains("mxc://localhost/private-avatar"), "{debug}");
    assert!(!debug.contains("avatar/3333333333333333"), "{debug}");
    assert!(debug.contains("has_mxc_uri"), "{debug}");
    assert!(debug.contains("Ready"), "{debug}");
}

#[test]
fn avatar_thumbnail_state_debug_redacts_ready_source_ref() {
    let ready = AvatarThumbnailState::Ready {
        source_ref: "avatar/4444444444444444".to_owned(),
        width: Some(128),
        height: None,
        mime_type: Some("image/jpeg".to_owned()),
    };
    let debug = format!("{:?}", ready);
    assert!(!debug.contains("avatar/4444444444444444"), "{debug}");
    assert!(debug.contains("has_source_ref"), "{debug}");
    assert!(debug.contains("width"), "{debug}");

    let loading = AvatarThumbnailState::Loading { request_id: 7 };
    let loading_debug = format!("{:?}", loading);
    assert!(loading_debug.contains("request_id"), "{loading_debug}");

    let failed = AvatarThumbnailState::Failed {
        request_id: 9,
        kind: koushi_state::AvatarThumbnailFailureKind::Network,
    };
    let failed_debug = format!("{:?}", failed);
    assert!(failed_debug.contains("request_id"), "{failed_debug}");
    assert!(failed_debug.contains("kind"), "{failed_debug}");
}

#[test]
fn live_receipt_debug_redacts_identifiers_names_and_mxc_uris() {
    let receipts = LiveEventReceipts {
        event_id: "$private-event:example.invalid".to_owned(),
        receipts: vec![LiveReadReceipt {
            user_id: "@private:example.invalid".to_owned(),
            display_name: Some("Private name".to_owned()),
            original_display_label: "Private original".to_owned(),
            avatar: Some(avatar("mxc://example.invalid/private-avatar")),
            timestamp_ms: Some(42),
        }],
    };
    let debug = format!("{receipts:?}");
    assert!(!debug.contains("$private-event:example.invalid"), "{debug}");
    assert!(!debug.contains("@private:example.invalid"), "{debug}");
    assert!(!debug.contains("Private name"), "{debug}");
    assert!(
        !debug.contains("mxc://example.invalid/private-avatar"),
        "{debug}"
    );
}

#[test]
fn own_profile_metadata_refresh_preserves_same_source_thumbnail_state() {
    for thumbnail in [
        AvatarThumbnailState::Loading { request_id: 12 },
        AvatarThumbnailState::Ready {
            source_ref: "qa-thumbnail".to_owned(),
            width: Some(120),
            height: Some(120),
            mime_type: None,
        },
        AvatarThumbnailState::Failed {
            request_id: 12,
            kind: koushi_state::AvatarThumbnailFailureKind::Network,
        },
    ] {
        for update_succeeded in [false, true] {
            let mut state = ready_state();
            state.profile.own.avatar = Some(AvatarImage {
                mxc_uri: "mxc://localhost/own".into(),
                thumbnail: thumbnail.clone(),
            });
            // An unrelated copy must not overwrite the own avatar's stronger state.
            state.profile.users.insert(
                "@other:localhost".into(),
                UserProfile {
                    user_id: "@other:localhost".into(),
                    display_name: None,
                    display_label: String::new(),
                    original_display_label: String::new(),
                    mention_search_terms: vec![],
                    avatar: Some(AvatarImage {
                        mxc_uri: "mxc://localhost/own".into(),
                        thumbnail: AvatarThumbnailState::Failed {
                            request_id: 99,
                            kind: koushi_state::AvatarThumbnailFailureKind::Capacity,
                        },
                    }),
                },
            );
            let profile = OwnProfile {
                display_name: Some("Refreshed QA name".into()),
                avatar: Some(avatar("mxc://localhost/own")),
            };
            let action = if update_succeeded {
                state.profile.update = ProfileUpdateState::SettingDisplayName {
                    request_id: 12,
                    display_name: Some("Refreshed QA name".into()),
                };
                AppAction::ProfileUpdateSucceeded {
                    request_id: 12,
                    profile,
                }
            } else {
                AppAction::OwnProfileUpdated { profile }
            };
            reduce(&mut state, action);
            assert_eq!(
                state.profile.own.avatar.as_ref().unwrap().thumbnail,
                thumbnail
            );
            assert_eq!(
                state.profile.own.display_name.as_deref(),
                Some("Refreshed QA name")
            );
        }
    }
}

#[test]
fn own_profile_refresh_honors_changed_removed_and_explicit_thumbnail_sources() {
    for update_succeeded in [false, true] {
        for next in [
            Some(AvatarImage {
                mxc_uri: "mxc://localhost/own".into(),
                thumbnail: AvatarThumbnailState::Ready {
                    source_ref: "qa-replacement-thumbnail".into(),
                    width: None,
                    height: None,
                    mime_type: None,
                },
            }),
            Some(AvatarImage {
                mxc_uri: "mxc://localhost/own".into(),
                thumbnail: AvatarThumbnailState::Failed {
                    request_id: 99,
                    kind: koushi_state::AvatarThumbnailFailureKind::Network,
                },
            }),
            None,
            Some(avatar("mxc://localhost/new")),
            Some(AvatarImage {
                mxc_uri: "mxc://localhost/own".into(),
                thumbnail: AvatarThumbnailState::Loading { request_id: 99 },
            }),
        ] {
            let mut state = ready_state();
            state.profile.own.avatar = Some(AvatarImage {
                mxc_uri: "mxc://localhost/own".into(),
                thumbnail: AvatarThumbnailState::Ready {
                    source_ref: "qa-old-thumbnail".into(),
                    width: None,
                    height: None,
                    mime_type: None,
                },
            });
            let profile = OwnProfile {
                display_name: None,
                avatar: next.clone(),
            };
            let action = if update_succeeded {
                state.profile.update = ProfileUpdateState::SettingAvatar {
                    request_id: 12,
                    mime_type: "image/png".into(),
                    byte_count: 12,
                };
                AppAction::ProfileUpdateSucceeded {
                    request_id: 12,
                    profile,
                }
            } else {
                AppAction::OwnProfileUpdated { profile }
            };
            reduce(&mut state, action);
            assert_eq!(state.profile.own.avatar, next);
        }
    }
}

#[test]
fn stale_profile_update_cannot_replace_own_avatar_thumbnail() {
    let mut state = ready_state();
    state.profile.own.avatar = Some(AvatarImage {
        mxc_uri: "mxc://localhost/own".into(),
        thumbnail: AvatarThumbnailState::Loading { request_id: 12 },
    });
    state.profile.update = ProfileUpdateState::SettingDisplayName {
        request_id: 12,
        display_name: Some("QA name".into()),
    };
    let before = state.clone();
    let effects = reduce(
        &mut state,
        AppAction::ProfileUpdateSucceeded {
            request_id: 99,
            profile: OwnProfile {
                display_name: None,
                avatar: None,
            },
        },
    );
    assert_eq!(state.profile.own, before.profile.own);
    assert_eq!(state.profile.update, before.profile.update);
    assert!(effects.is_empty());
}
