use koushi_state::{
    AppAction, AppEffect, AppState, EffectiveIndexingPolicy, LocalIndexingOverride,
    LocalIndexingSource, RoomPreference, RoomPreferencesState, RoomSummary, RoomTags, SessionInfo,
    SessionState, SpaceSummary, disabled_indexing_rooms, effective_room_indexing_policy,
    effective_space_indexing_policy, indexing_override_for, reduce,
};

fn session_info() -> SessionInfo {
    SessionInfo {
        homeserver: "https://server.example.invalid".to_owned(),
        user_id: "@alice:example.invalid".to_owned(),
        device_id: "ALICEDEVICE".to_owned(),
        authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
    }
}

fn room(room_id: &str, parents: &[&str]) -> RoomSummary {
    RoomSummary {
        display_name_placeholder: None,
        display_label_placeholder: None,
        room_id: room_id.to_owned(),
        display_name: room_id.to_owned(),
        display_label: room_id.to_owned(),
        original_display_label: room_id.to_owned(),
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
        parent_space_ids: parents.iter().map(|p| (*p).to_owned()).collect(),
        dm_space_ids: Vec::new(),
        is_encrypted: false,
        joined_members: 0,
    }
}

fn space(space_id: &str, children: &[&str]) -> SpaceSummary {
    SpaceSummary {
        space_id: space_id.to_owned(),
        raw_name: None,
        display_name: space_id.to_owned(),
        avatar: None,
        join_rule: None,
        topic: None,
        child_room_ids: children.iter().map(|c| (*c).to_owned()).collect(),
        parent_side_child_room_ids: children.iter().map(|c| (*c).to_owned()).collect(),
        order: None,
    }
}

fn pref(local_indexing: Option<LocalIndexingOverride>) -> RoomPreference {
    RoomPreference {
        local_indexing,
        ..RoomPreference::default()
    }
}

fn state_with(
    rooms: Vec<RoomSummary>,
    spaces: Vec<SpaceSummary>,
    prefs: Vec<(&str, Option<LocalIndexingOverride>)>,
) -> AppState {
    AppState {
        session: SessionState::Ready(session_info()),
        rooms: rooms.into(),
        spaces,
        room_preferences: RoomPreferencesState {
            rooms: prefs
                .into_iter()
                .map(|(id, value)| (id.to_owned(), pref(value)))
                .collect(),
        },
        ..AppState::default()
    }
}

#[test]
fn default_is_enabled_and_old_preferences_deserialize_as_inherit() {
    let state = state_with(vec![room("!r", &[])], vec![], vec![]);
    let effective = effective_room_indexing_policy(&state, "!r");
    assert!(effective.enabled);
    assert_eq!(effective.source, LocalIndexingSource::AccountDefault);
    assert!(!effective.inherited_from_space);

    let old: RoomPreference =
        serde_json::from_str(r#"{"url_previews_enabled_override":false}"#).unwrap();
    assert_eq!(old.local_indexing, None);
}

#[test]
fn disabled_room_and_explicit_allow_override_space() {
    let state = state_with(
        vec![room("!r", &["!s"])],
        vec![space("!s", &["!r"])],
        vec![
            ("!s", Some(LocalIndexingOverride::Disable)),
            ("!r", Some(LocalIndexingOverride::Allow)),
        ],
    );
    let effective = effective_room_indexing_policy(&state, "!r");
    assert!(effective.enabled);
    assert_eq!(effective.source, LocalIndexingSource::Room);

    let state = state_with(
        vec![room("!r", &[])],
        vec![],
        vec![("!r", Some(LocalIndexingOverride::Disable))],
    );
    let effective = effective_room_indexing_policy(&state, "!r");
    assert!(!effective.enabled);
    assert_eq!(effective.source, LocalIndexingSource::Room);
}

#[test]
fn disabled_nested_space_stops_descendant_and_multiple_parents_any_disabled_wins() {
    let state = state_with(
        vec![room("!r", &["!a", "!b"])],
        vec![
            space("!outer", &["!inner"]),
            space("!inner", &["!r"]),
            space("!a", &[]),
            space("!b", &["!r"]),
        ],
        vec![
            ("!outer", Some(LocalIndexingOverride::Disable)),
            ("!b", Some(LocalIndexingOverride::Disable)),
        ],
    );
    let effective = effective_room_indexing_policy(&state, "!r");
    assert!(!effective.enabled);
    assert!(effective.inherited_from_space);
    assert!(matches!(
        effective.source,
        LocalIndexingSource::Space { .. }
    ));
    assert_eq!(disabled_indexing_rooms(&state), ["!r".to_owned()].into());
}

#[test]
fn cycles_terminate_and_clear_space_override_restores_inheritance() {
    let state = state_with(
        vec![room("!r", &["!a"])],
        vec![space("!a", &["!b", "!r"]), space("!b", &["!a"])],
        vec![("!a", Some(LocalIndexingOverride::Disable))],
    );
    let effective = effective_room_indexing_policy(&state, "!r");
    assert!(!effective.enabled);
    assert_eq!(effective.inherited_space_id(), Some("!a"));

    let mut state = state;
    let effects = reduce(
        &mut state,
        AppAction::RoomIndexingOverrideSet {
            request_id: 1,
            room_id: "!a".to_owned(),
            preference: None,
        },
    );
    assert!(indexing_override_for(&state, "!a").is_none());
    assert!(effective_room_indexing_policy(&state, "!r").enabled);
    assert!(
        effects
            .iter()
            .any(|effect| matches!(effect, AppEffect::PersistRoomPreferences { .. }))
    );
    assert!(effects.iter().any(|effect| matches!(
        effect,
        AppEffect::NotifySearchCrawlerRoomsAvailable { disabled_room_ids, .. }
            if disabled_room_ids.is_empty()
    )));
}

#[test]
fn membership_change_recomputes_affected_rooms_and_space_allow_is_rejected() {
    let mut state = state_with(
        vec![room("!r", &[]), room("!other", &[])],
        vec![space("!s", &[])],
        vec![("!s", Some(LocalIndexingOverride::Disable))],
    );
    assert!(effective_room_indexing_policy(&state, "!r").enabled);

    let effects = reduce(
        &mut state,
        AppAction::RoomListUpdated {
            spaces: vec![space("!s", &["!r"])],
            rooms: vec![room("!r", &["!s"]), room("!other", &[])],
        },
    );
    assert!(!effective_room_indexing_policy(&state, "!r").enabled);
    assert!(effective_room_indexing_policy(&state, "!other").enabled);
    assert!(effects.iter().any(|effect| matches!(
        effect,
        AppEffect::NotifySearchCrawlerRoomsAvailable { disabled_room_ids, .. }
            if disabled_room_ids.contains("!r") && !disabled_room_ids.contains("!other")
    )));

    let effects = reduce(
        &mut state,
        AppAction::RoomIndexingOverrideSet {
            request_id: 2,
            room_id: "!s".to_owned(),
            preference: Some(LocalIndexingOverride::Allow),
        },
    );
    assert!(effects.is_empty());
    assert_eq!(
        indexing_override_for(&state, "!s"),
        Some(LocalIndexingOverride::Disable)
    );
    assert_eq!(
        effective_space_indexing_policy(&state, "!s").source,
        LocalIndexingSource::Room
    );
    let _: EffectiveIndexingPolicy = effective_room_indexing_policy(&state, "!r");
}
