use super::super::tests::unread_diagnostic_room;
use super::*;
use koushi_state::{
    ConversationActivity, ConversationActivitySource, RoomLatestEventSummary,
    RoomNotificationModeOperation, RoomNotificationSettings, RoomSummary, RoomTags, SpaceSummary,
    UserProfile,
};
use std::collections::BTreeSet;

#[test]
fn activity_does_not_project_server_only_unread_metrics() {
    let mut room = unread_diagnostic_room("!room:example.invalid");
    room.unread_count = 0;
    room.thread_unread_count = 0;
    room.notification_count = 7;
    room.highlight_count = 7;
    assert_eq!(room_activity_unread_count_for_mode(&room, None), 0);
}

#[test]
fn resolver_result_from_an_old_read_marker_cannot_verify_an_event() {
    let room_id = "!room:example.invalid";
    let mut projection = ActivityProjection::default();
    projection.record_resolution_request_markers(&[ActivityResolutionRequest {
        room_id: room_id.to_owned(),
        fully_read_event_id: Some("$marker-a:example.invalid".to_owned()),
        own_user_id: "@self:example.invalid".to_owned(),
    }]);
    let mut state = AppState::default();
    state.live_signals.rooms.insert(
        room_id.to_owned(),
        koushi_state::RoomLiveSignals {
            fully_read_event_id: Some("$marker-b:example.invalid".to_owned()),
            ..Default::default()
        },
    );
    projection.ingest_resolution_rows(
        vec![ActivityRow::event(
            room_id.to_owned(),
            "$old-result:example.invalid".to_owned(),
            Some("@peer:example.invalid".to_owned()),
            String::new(),
            None,
            None,
            1,
            false,
            false,
        )],
        &state,
    );
    assert!(projection.resolution_rows_by_event_id.is_empty());
}

#[test]
fn activity_resolution_can_succeed_while_verified_room_summaries_remain() {
    let generation = 7;
    let state = AppState {
        activity: ActivityState::Open {
            active_tab: ActivityTab::Unread,
            recent: ActivityStream::default(),
            unread: ActivityStream {
                rows: vec![ActivityRow {
                    kind: ActivityRowKind::RoomUnread,
                    room_id: "!room:example.invalid".to_owned(),
                    ..ActivityRow::default()
                }],
                next_batch: None,
                resolution: ActivityResolutionState::Resolving {
                    generation,
                    unresolved_room_count: 1,
                },
            },
            mark_read: Default::default(),
        },
        ..Default::default()
    };

    assert_eq!(
        guard_activity_resolution_completion(
            &state,
            AppAction::ActivityResolutionSucceeded { generation },
        ),
        AppAction::ActivityResolutionSucceeded { generation }
    );
}

#[test]
fn activity_resolution_rows_are_generation_guarded() {
    let generation = 7;
    let state = AppState {
        activity: ActivityState::Open {
            active_tab: ActivityTab::Unread,
            recent: ActivityStream::default(),
            unread: ActivityStream {
                rows: Vec::new(),
                next_batch: None,
                resolution: ActivityResolutionState::Resolving {
                    generation,
                    unresolved_room_count: 1,
                },
            },
            mark_read: Default::default(),
        },
        ..Default::default()
    };
    let row = ActivityRow::event(
        "!room:example.invalid".to_owned(),
        "$event:example.invalid".to_owned(),
        None,
        String::new(),
        None,
        None,
        1,
        false,
        false,
    );

    assert!(
        normalize_activity_resolution_action(
            &state,
            AppAction::ActivityResolutionRowsObserved {
                generation: generation - 1,
                rows: vec![row.clone()],
            },
        )
        .is_none()
    );
    assert_eq!(
        normalize_activity_resolution_action(
            &state,
            AppAction::ActivityResolutionRowsObserved {
                generation,
                rows: vec![row.clone()],
            },
        ),
        Some(AppAction::ActivityResolutionRowsObserved {
            generation,
            rows: vec![row],
        })
    );
}

#[test]
fn activity_resolution_request_batch_has_an_account_wide_cap() {
    let requests = (0..(MAX_ACTIVITY_RESOLUTION_ROOMS + 3))
        .map(|index| ActivityResolutionRequest {
            room_id: format!("!room-{index}:example.invalid"),
            fully_read_event_id: None,
            own_user_id: "@self:example.invalid".to_owned(),
        })
        .collect::<Vec<_>>();
    let first = cap_activity_resolution_requests(requests.clone(), 1);
    let second = cap_activity_resolution_requests(requests, 2);
    assert_eq!(first.len(), MAX_ACTIVITY_RESOLUTION_ROOMS);
    assert_eq!(second.len(), MAX_ACTIVITY_RESOLUTION_ROOMS);
    let attempted = first
        .into_iter()
        .chain(second)
        .map(|request| request.room_id)
        .collect::<BTreeSet<_>>();
    assert_eq!(attempted.len(), MAX_ACTIVITY_RESOLUTION_ROOMS + 3);
}

#[test]
fn activity_projection_ignores_plain_unread_count_for_activity_unread() {
    let state = AppState {
        rooms: vec![RoomSummary {
            display_name_placeholder: None,
            display_label_placeholder: None,
            room_id: "!room:example.invalid".to_owned(),
            display_name: "Room".to_owned(),
            display_label: "Room".to_owned(),
            original_display_label: "Room".to_owned(),
            avatar: None,
            is_dm: false,
            dm_user_ids: Vec::new(),
            tags: RoomTags::default(),
            unread_count: 3,
            notification_count: 0,
            highlight_count: 0,
            thread_unread_count: 0,
            thread_highlight_count: 0,
            marked_unread: false,
            recency_stamp: Some(42),
            conversation_activity: Some(ConversationActivity {
                timestamp_ms: 42,
                source: ConversationActivitySource::Message,
            }),
            latest_event: Some(RoomLatestEventSummary {
                preview_formulas: Vec::new(),
                event_id: "$latest:example.invalid".to_owned(),
                relation_type: None,
                relation_event_id: None,
                thread_root_event_id: None,
                sender_id: Some("@sender:example.invalid".to_owned()),
                sender_label: Some("Sender".to_owned()),
                sender_avatar: None,
                preview: Some("body".to_owned()),
                message_text: None,
                timestamp_ms: 42,
                is_redacted: false,
            }),
            parent_space_ids: Vec::new(),
            dm_space_ids: Vec::new(),
            is_encrypted: false,
            joined_members: 2,
        }]
        .into(),
        ..Default::default()
    };

    let mut projection = ActivityProjection::default();
    let (recent, unread, _excluded_room_ids) = projection.snapshot(&state);

    assert_eq!(unread.rows.len(), 1);
    assert_eq!(unread.rows[0].kind, ActivityRowKind::RoomUnread);
    assert!(unread.rows[0].event_id.is_none());
    assert_eq!(recent.rows.len(), 1);
    assert!(
        !recent.rows[0].unread,
        "plain unread message counts should not mark Activity recent rows unread"
    );
}

#[test]
fn canonical_activity_authority_hidden_reversal_and_redaction_tombstone_converge() {
    let room_id = "!room:example.invalid";
    let event_id = "$event:example.invalid";
    let row = |preview: &str, timestamp_ms| {
        ActivityRow::event(
            room_id.to_owned(),
            event_id.to_owned(),
            Some("@sender:example.invalid".to_owned()),
            "Room".to_owned(),
            Some("Sender".to_owned()),
            Some(preview.to_owned()),
            timestamp_ms,
            false,
            false,
        )
    };
    let mut projection = ActivityProjection::default();
    projection.ingest_resolution_rows(vec![row("resolver", 1)], &AppState::default());
    projection.reconcile_canonical_window(
        room_id.to_owned(),
        vec![row("canonical", 2)],
        Vec::new(),
        Vec::new(),
    );
    assert_eq!(
        projection
            .effective_rows()
            .values()
            .next()
            .and_then(|row| row.preview.as_deref()),
        Some("canonical")
    );

    projection.reconcile_canonical_window(
        room_id.to_owned(),
        vec![row("canonical", 2)],
        Vec::new(),
        vec![event_id.to_owned()],
    );
    assert!(projection.effective_rows().is_empty());
    projection.reconcile_canonical_window(
        room_id.to_owned(),
        vec![row("restored", 3)],
        Vec::new(),
        Vec::new(),
    );
    assert_eq!(
        projection
            .effective_rows()
            .values()
            .next()
            .and_then(|row| row.preview.as_deref()),
        Some("restored")
    );

    projection.reconcile_canonical_window(
        room_id.to_owned(),
        vec![row("redacted", 4)],
        vec![event_id.to_owned()],
        Vec::new(),
    );
    assert!(projection.effective_rows().is_empty());
    projection.reconcile_canonical_window(
        room_id.to_owned(),
        vec![row("must not resurrect", 5)],
        Vec::new(),
        Vec::new(),
    );
    assert!(projection.effective_rows().is_empty());
}

/// #2795: the timeline sends the difference between two windows; the projection
/// ends where a replacement of the whole window would have put it.
#[test]
fn a_window_change_converges_with_a_window_replacement() {
    let room_id = "!room:example.invalid";
    let row = |event: &str, preview: &str, timestamp_ms| {
        ActivityRow::event(
            room_id.to_owned(),
            event.to_owned(),
            Some("@sender:example.invalid".to_owned()),
            String::new(),
            None,
            Some(preview.to_owned()),
            timestamp_ms,
            false,
            false,
        )
    };
    let ids = |ids: &[&str]| ids.iter().map(|id| (*id).to_owned()).collect::<Vec<_>>();
    let mut changed = ActivityProjection::default();
    changed.reconcile_canonical_window(
        room_id.to_owned(),
        vec![
            row("$kept", "kept", 5),
            row("$edited", "before", 4),
            row("$redacted", "secret", 3),
            row("$hidden", "hidden", 2),
        ],
        Vec::new(),
        ids(&["$shown"]),
    );
    changed.apply_canonical_window_change(
        room_id.to_owned(),
        vec![
            row("$edited", "after", 4),
            row("$shown", "shown", 1),
            row("$promoted", "promoted", 0),
        ],
        ids(&["$redacted", "$hidden"]),
        ids(&["$redacted"]),
        ids(&["$hidden"]),
        ids(&["$shown"]),
    );

    let mut replaced = ActivityProjection::default();
    replaced.reconcile_canonical_window(
        room_id.to_owned(),
        vec![
            row("$kept", "kept", 5),
            row("$edited", "after", 4),
            row("$shown", "shown", 1),
            row("$promoted", "promoted", 0),
        ],
        ids(&["$redacted"]),
        ids(&["$hidden"]),
    );
    assert!(changed.effective_rows() == replaced.effective_rows());
    assert_eq!(changed.canonical_row_count, 4);
    assert_eq!(changed.canonical_row_count, replaced.canonical_row_count);
    assert_eq!(
        changed.hidden_event_ids_by_room,
        replaced.hidden_event_ids_by_room
    );
    assert_eq!(changed.redacted_event_ids, replaced.redacted_event_ids);

    // A row that arrives after its redaction stays out.
    changed.apply_canonical_window_change(
        room_id.to_owned(),
        vec![row("$redacted", "must not resurrect", 3)],
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
    );
    assert_eq!(changed.canonical_row_count, 4);

    changed.apply_canonical_window_change(
        room_id.to_owned(),
        Vec::new(),
        ids(&["$kept", "$edited", "$shown", "$promoted"]),
        Vec::new(),
        Vec::new(),
        ids(&["$hidden"]),
    );
    assert_eq!(changed.canonical_row_count, 0);
    assert!(changed.canonical_rows_by_room.is_empty());
    assert!(changed.room_ordinals.is_empty());
}

#[test]
fn releasing_room_history_drops_the_activity_window_but_keeps_redaction_evidence() {
    let room_id = "!cold-room:example.invalid";
    let latest = "$latest:example.invalid";
    let removed = "$redacted:example.invalid";
    let mut room = unread_diagnostic_room(room_id);
    room.latest_event = Some(RoomLatestEventSummary {
        preview_formulas: Vec::new(),
        event_id: latest.to_owned(),
        relation_type: None,
        relation_event_id: None,
        thread_root_event_id: None,
        sender_id: Some("@member:example.invalid".to_owned()),
        sender_label: None,
        sender_avatar: None,
        preview: Some("Room-list preview".to_owned()),
        message_text: None,
        timestamp_ms: 50,
        is_redacted: false,
    });
    let state = AppState {
        rooms: vec![room].into(),
        ..Default::default()
    };
    let row = ActivityRow::event(
        room_id.to_owned(),
        latest.to_owned(),
        None,
        String::new(),
        None,
        Some("Timeline preview".to_owned()),
        50,
        false,
        false,
    );
    let mut projection = ActivityProjection::default();
    projection.reconcile_canonical_window(
        room_id.to_owned(),
        vec![row],
        vec![removed.to_owned()],
        vec!["$hidden:example.invalid".to_owned()],
    );
    assert_eq!(
        projection.snapshot(&state).0.rows[0].preview.as_deref(),
        Some("Timeline preview")
    );

    projection.release_canonical_window(room_id);
    assert_eq!(
        projection.snapshot(&state).0.rows[0].preview.as_deref(),
        Some("Room-list preview")
    );
    assert!(!projection.hidden_event_ids_by_room.contains_key(room_id));
    assert!(projection.redacted_event_ids.contains(removed));
}

#[test]
fn canonical_activity_provenance_enforces_every_reviewed_bound() {
    let row = |room_index: usize, event_index: usize| {
        ActivityRow::event(
            format!("!room-{room_index}:example.invalid"),
            format!("$event-{room_index}-{event_index}:example.invalid"),
            None,
            String::new(),
            None,
            Some("body".to_owned()),
            event_index as u64,
            false,
            false,
        )
    };

    let mut room_bound = ActivityProjection::default();
    for room_index in 0..=MAX_CANONICAL_ROOM_SLOTS {
        room_bound.reconcile_canonical_window(
            format!("!room-{room_index}:example.invalid"),
            vec![row(room_index, 0)],
            Vec::new(),
            Vec::new(),
        );
    }
    assert_eq!(
        room_bound.canonical_rows_by_room.len(),
        MAX_CANONICAL_ROOM_SLOTS
    );

    let mut row_bound = ActivityProjection::default();
    row_bound.reconcile_canonical_window(
        "!room-0:example.invalid".to_owned(),
        (0..=MAX_CANONICAL_ROWS_PER_ROOM)
            .map(|event_index| row(0, event_index))
            .collect(),
        Vec::new(),
        (0..=MAX_CANONICAL_ROWS_PER_ROOM)
            .map(|index| format!("$hidden-{index}:example.invalid"))
            .collect(),
    );
    assert_eq!(
        row_bound.canonical_rows_by_room["!room-0:example.invalid"].len(),
        MAX_CANONICAL_ROWS_PER_ROOM
    );
    assert_eq!(
        row_bound.hidden_event_ids_by_room["!room-0:example.invalid"].len(),
        MAX_CANONICAL_ROWS_PER_ROOM
    );

    let mut global_bound = ActivityProjection::default();
    for room_index in 0..MAX_CANONICAL_ROOM_SLOTS {
        global_bound.reconcile_canonical_window(
            format!("!room-{room_index}:example.invalid"),
            (0..5)
                .map(|event_index| row(room_index, event_index))
                .collect(),
            Vec::new(),
            Vec::new(),
        );
    }
    assert_eq!(global_bound.canonical_row_count, MAX_CANONICAL_ROWS_GLOBAL);
    assert_eq!(
        global_bound
            .canonical_rows_by_room
            .values()
            .map(BTreeMap::len)
            .sum::<usize>(),
        MAX_CANONICAL_ROWS_GLOBAL
    );

    let mut resolver_bound = ActivityProjection::default();
    resolver_bound.requested_resolution_marker_by_room.insert(
        "!room-0:example.invalid".to_owned(),
        "$before:example.invalid".to_owned(),
    );
    let mut resolver_state = AppState::default();
    resolver_state.live_signals.rooms.insert(
        "!room-0:example.invalid".to_owned(),
        koushi_state::RoomLiveSignals {
            fully_read_event_id: Some("$before:example.invalid".to_owned()),
            ..Default::default()
        },
    );
    resolver_bound.ingest_resolution_rows(
        (0..=ACTIVITY_RECENT_MAX_ROWS)
            .map(|event_index| row(0, event_index))
            .collect(),
        &resolver_state,
    );
    assert_eq!(
        resolver_bound.resolution_rows_by_event_id.len(),
        ACTIVITY_RECENT_MAX_ROWS
    );

    let mut tombstone_bound = ActivityProjection::default();
    tombstone_bound.reconcile_canonical_window(
        "!room-0:example.invalid".to_owned(),
        Vec::new(),
        (0..=MAX_ACTIVITY_REDACTION_TOMBSTONES)
            .map(|index| format!("$redacted-{index}:example.invalid"))
            .collect(),
        Vec::new(),
    );
    assert_eq!(
        tombstone_bound.redacted_event_ids.len(),
        MAX_ACTIVITY_REDACTION_TOMBSTONES
    );
}

#[test]
fn activity_projection_bounds_recent_history_to_newest_observed_rows() {
    let mut state = AppState::default();
    let mut room = unread_diagnostic_room("!room:example.invalid");
    room.unread_count = 0;
    room.notification_count = 0;
    room.highlight_count = 0;
    room.marked_unread = false;
    state.rooms = (vec![room]).into();

    let mut projection = ActivityProjection::default();
    projection.ingest(
        (0..=ACTIVITY_RECENT_MAX_ROWS)
            .map(|index| {
                ActivityRow::event(
                    "!room:example.invalid".to_owned(),
                    format!("$event-{index}:example.invalid"),
                    Some("@sender:example.invalid".to_owned()),
                    "Room".to_owned(),
                    Some("Sender".to_owned()),
                    Some(format!("body {index}")),
                    index as u64,
                    false,
                    false,
                )
            })
            .collect(),
    );

    let (recent, _unread, _excluded_room_ids) = projection.snapshot(&state);

    assert_eq!(recent.rows.len(), ACTIVITY_RECENT_MAX_ROWS);
    assert_eq!(
        recent.rows.first().and_then(|row| row.event_id.as_deref()),
        Some("$event-200:example.invalid")
    );
    assert_eq!(
        recent.rows.last().and_then(|row| row.event_id.as_deref()),
        Some("$event-1:example.invalid")
    );
    assert_eq!(
        projection
            .canonical_rows_by_room
            .values()
            .map(BTreeMap::len)
            .sum::<usize>(),
        MAX_CANONICAL_ROWS_PER_ROOM
    );
    assert_eq!(projection.resolution_rows_by_event_id.len(), 81);
}

#[test]
fn activity_projection_does_not_label_cached_rows_unread_without_a_boundary() {
    let state = AppState {
        rooms: vec![unread_diagnostic_room("!room:example.invalid")].into(),
        ..Default::default()
    };

    let rows = (0..=ACTIVITY_RECENT_MAX_ROWS)
        .map(|index| {
            ActivityRow::event(
                "!room:example.invalid".to_owned(),
                format!("$event-{index}:example.invalid"),
                Some("@sender:example.invalid".to_owned()),
                "Room".to_owned(),
                Some("Sender".to_owned()),
                Some(format!("body {index}")),
                index as u64,
                false,
                false,
            )
        })
        .collect::<Vec<_>>();
    let mut projection = ActivityProjection::default();
    projection.ingest(rows);

    let (recent, unread, _excluded_room_ids) = projection.snapshot(&state);

    assert_eq!(recent.rows.len(), ACTIVITY_RECENT_MAX_ROWS);
    assert!(
        unread
            .rows
            .iter()
            .all(|row| row.kind != ActivityRowKind::Event)
    );
    assert_eq!(
        projection.effective_rows().len(),
        ACTIVITY_RECENT_MAX_ROWS + 1
    );
}

#[test]
fn activity_projection_ignores_plain_unread_count_for_ingested_event_rows() {
    let state = AppState {
        rooms: vec![RoomSummary {
            display_name_placeholder: None,
            display_label_placeholder: None,
            room_id: "!room:example.invalid".to_owned(),
            display_name: "Room".to_owned(),
            display_label: "Room".to_owned(),
            original_display_label: "Room".to_owned(),
            avatar: None,
            is_dm: false,
            dm_user_ids: Vec::new(),
            tags: RoomTags::default(),
            unread_count: 3,
            notification_count: 0,
            highlight_count: 0,
            thread_unread_count: 0,
            thread_highlight_count: 0,
            marked_unread: false,
            recency_stamp: Some(42),
            conversation_activity: None,
            latest_event: None,
            parent_space_ids: Vec::new(),
            dm_space_ids: Vec::new(),
            is_encrypted: false,
            joined_members: 2,
        }]
        .into(),
        ..Default::default()
    };

    let mut projection = ActivityProjection::default();
    projection.ingest(vec![ActivityRow::event(
        "!room:example.invalid".to_owned(),
        "$event:example.invalid".to_owned(),
        Some("@sender:example.invalid".to_owned()),
        "Room".to_owned(),
        Some("Sender".to_owned()),
        Some("body".to_owned()),
        42,
        true,
        false,
    )]);
    let (recent, unread, _excluded_room_ids) = projection.snapshot(&state);

    assert_eq!(unread.rows.len(), 1);
    assert_eq!(unread.rows[0].kind, ActivityRowKind::RoomUnread);
    assert_eq!(recent.rows.len(), 1);
    assert!(
        !recent.rows[0].unread,
        "ingested event rows must not inherit plain unread-only state"
    );
}

#[test]
fn activity_projection_skips_recent_rows_for_mentions_mode_without_highlight() {
    let mut state = AppState {
        rooms: vec![RoomSummary {
            display_name_placeholder: None,
            display_label_placeholder: None,
            room_id: "!room:example.invalid".to_owned(),
            display_name: "Room".to_owned(),
            display_label: "Room".to_owned(),
            original_display_label: "Room".to_owned(),
            avatar: None,
            is_dm: false,
            dm_user_ids: Vec::new(),
            tags: RoomTags::default(),
            unread_count: 1,
            notification_count: 1,
            highlight_count: 0,
            thread_unread_count: 0,
            thread_highlight_count: 0,
            marked_unread: false,
            recency_stamp: Some(42),
            conversation_activity: Some(ConversationActivity {
                timestamp_ms: 42,
                source: ConversationActivitySource::Message,
            }),
            latest_event: Some(RoomLatestEventSummary {
                preview_formulas: Vec::new(),
                event_id: "$latest:example.invalid".to_owned(),
                relation_type: None,
                relation_event_id: None,
                thread_root_event_id: None,
                sender_id: Some("@sender:example.invalid".to_owned()),
                sender_label: Some("Sender".to_owned()),
                sender_avatar: None,
                preview: Some("body".to_owned()),
                message_text: None,
                timestamp_ms: 42,
                is_redacted: false,
            }),
            parent_space_ids: Vec::new(),
            dm_space_ids: Vec::new(),
            is_encrypted: false,
            joined_members: 2,
        }]
        .into(),
        ..Default::default()
    };
    state.room_notification_settings.insert(
        "!room:example.invalid".to_owned(),
        RoomNotificationSettings {
            mode: RoomNotificationMode::Mentions,
            operation: RoomNotificationModeOperation::Idle,
        },
    );

    let mut projection = ActivityProjection::default();
    projection.ingest(vec![ActivityRow::event(
        "!room:example.invalid".to_owned(),
        "$event:example.invalid".to_owned(),
        Some("@sender:example.invalid".to_owned()),
        "Room".to_owned(),
        Some("Sender".to_owned()),
        Some("body".to_owned()),
        41,
        true,
        false,
    )]);
    let (recent, unread, _excluded_room_ids) = projection.snapshot(&state);

    assert!(recent.rows.is_empty());
    assert_eq!(unread.rows.len(), 1);
    assert_eq!(unread.rows[0].kind, ActivityRowKind::RoomUnread);
}

#[test]
fn activity_projection_context_label_uses_space_and_room_names() {
    let state = AppState {
        spaces: vec![SpaceSummary {
            space_id: "!space:example.invalid".to_owned(),
            raw_name: None,
            display_name: "Science".to_owned(),
            avatar: None,
            join_rule: None,
            topic: None,
            child_room_ids: vec!["!room:example.invalid".to_owned()],
            parent_side_child_room_ids: vec!["!room:example.invalid".to_owned()],
            order: None,
        }],
        rooms: vec![RoomSummary {
            display_name_placeholder: None,
            display_label_placeholder: None,
            room_id: "!room:example.invalid".to_owned(),
            display_name: "Room".to_owned(),
            display_label: "Papers".to_owned(),
            original_display_label: "Room".to_owned(),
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
            recency_stamp: Some(42),
            conversation_activity: Some(ConversationActivity {
                timestamp_ms: 42,
                source: ConversationActivitySource::Message,
            }),
            latest_event: Some(RoomLatestEventSummary {
                preview_formulas: Vec::new(),
                event_id: "$latest:example.invalid".to_owned(),
                relation_type: None,
                relation_event_id: None,
                thread_root_event_id: None,
                sender_id: Some("@sender:example.invalid".to_owned()),
                sender_label: Some("Sender".to_owned()),
                sender_avatar: None,
                preview: Some("body".to_owned()),
                message_text: None,
                timestamp_ms: 42,
                is_redacted: false,
            }),
            parent_space_ids: vec!["!space:example.invalid".to_owned()],
            dm_space_ids: Vec::new(),
            is_encrypted: false,
            joined_members: 2,
        }]
        .into(),
        ..Default::default()
    };

    let mut projection = ActivityProjection::default();
    let (recent, _unread, _excluded_room_ids) = projection.snapshot(&state);

    assert_eq!(recent.rows[0].context_label, "Science / Papers");
}

#[test]
fn activity_projection_ignores_latest_profile_event_after_message() {
    let mut state = AppState::default();
    let mut room = super::super::tests::unread_diagnostic_room("!room:example.invalid");
    room.unread_count = 0;
    room.notification_count = 0;
    room.highlight_count = 0;
    room.marked_unread = false;
    room.conversation_activity = Some(ConversationActivity {
        timestamp_ms: 42,
        source: ConversationActivitySource::Message,
    });
    room.latest_event = Some(RoomLatestEventSummary {
        preview_formulas: Vec::new(),
        event_id: "$profile-update:example.invalid".to_owned(),
        relation_type: None,
        relation_event_id: None,
        thread_root_event_id: None,
        sender_id: Some("@sender:example.invalid".to_owned()),
        sender_label: Some("Sender".to_owned()),
        sender_avatar: None,
        preview: None,
        message_text: None,
        timestamp_ms: 99,
        is_redacted: false,
    });
    state.rooms = (vec![room]).into();

    let mut projection = ActivityProjection::default();
    let (recent, unread, _excluded_room_ids) = projection.snapshot(&state);

    assert!(recent.rows.is_empty());
    assert!(unread.rows.is_empty());
    assert!(
        projection
            .fully_read_marker_updates(&state, &ActivityMarkReadTarget::All)
            .is_empty()
    );
}

#[test]
fn activity_projection_reconciles_replacement_latest_with_original_timeline_row() {
    let room_id = "!room:example.invalid";
    let original_event_id = "$original:example.invalid";
    let sender_id = "@sender:example.invalid";
    let mut state = AppState::default();
    state.profile.users.insert(
        sender_id.to_owned(),
        UserProfile {
            user_id: sender_id.to_owned(),
            display_name: Some("Sender".to_owned()),
            display_label: "Sender".to_owned(),
            original_display_label: "Sender".to_owned(),
            mention_search_terms: vec!["Sender".to_owned()],
            avatar: Some(koushi_state::AvatarImage {
                mxc_uri: "mxc://example.invalid/enriched".to_owned(),
                thumbnail: Default::default(),
            }),
        },
    );
    state.rooms = (vec![RoomSummary {
        display_name_placeholder: None,
        display_label_placeholder: None,
        room_id: room_id.to_owned(),
        display_name: "Room".to_owned(),
        display_label: "Room".to_owned(),
        original_display_label: "Room".to_owned(),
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
        recency_stamp: Some(42),
        conversation_activity: None,
        latest_event: Some(RoomLatestEventSummary {
            preview_formulas: Vec::new(),
            event_id: "$edit:example.invalid".to_owned(),
            relation_type: Some("m.replace".to_owned()),
            relation_event_id: Some(original_event_id.to_owned()),
            thread_root_event_id: None,
            sender_id: Some(sender_id.to_owned()),
            sender_label: Some("Sender".to_owned()),
            sender_avatar: None,
            preview: Some("edited body".to_owned()),
            message_text: None,
            timestamp_ms: 42,
            is_redacted: false,
        }),
        parent_space_ids: Vec::new(),
        dm_space_ids: Vec::new(),
        is_encrypted: false,
        joined_members: 2,
    }])
    .into();
    state.rooms[0].unread_count = 1;
    state.rooms[0].notification_count = 1;

    let mut fallback_projection = ActivityProjection::default();
    let (_recent, unread_without_canonical, _excluded) = fallback_projection.snapshot(&state);
    assert_eq!(
        unread_without_canonical.rows[0].kind,
        ActivityRowKind::RoomUnread
    );
    assert_eq!(unread_without_canonical.rows[0].event_id, None);
    assert!(
        fallback_projection
            .fully_read_marker_updates(&state, &ActivityMarkReadTarget::All)
            .is_empty(),
        "a defensive m.replace latest must not invent a fully-read target"
    );

    let mut projection = ActivityProjection::default();
    projection.ingest(vec![ActivityRow::event(
        room_id.to_owned(),
        original_event_id.to_owned(),
        Some(sender_id.to_owned()),
        "Room".to_owned(),
        Some("Sender".to_owned()),
        Some("edited body".to_owned()),
        41,
        false,
        false,
    )]);

    let (recent, _unread, _excluded) = projection.snapshot(&state);

    assert_eq!(recent.rows.len(), 1);
    assert_eq!(recent.rows[0].event_id.as_deref(), Some(original_event_id));
    assert_eq!(recent.rows[0].timestamp_ms, 41);
    assert_eq!(
        recent.rows[0]
            .sender_avatar
            .as_ref()
            .map(|avatar| avatar.mxc_uri.as_str()),
        Some("mxc://example.invalid/enriched")
    );
}

#[test]
fn room_unread_placeholder_guards_latest_identity_and_timestamp() {
    let latest = |relation_type: Option<&str>, is_redacted: bool| RoomLatestEventSummary {
        preview_formulas: Vec::new(),
        event_id: "$latest:example.invalid".to_owned(),
        relation_type: relation_type.map(ToOwned::to_owned),
        relation_event_id: Some("$target:example.invalid".to_owned()),
        thread_root_event_id: None,
        sender_id: Some("@sender:example.invalid".to_owned()),
        sender_label: Some("Sender".to_owned()),
        sender_avatar: None,
        preview: Some("body".to_owned()),
        message_text: None,
        timestamp_ms: 99,
        is_redacted,
    };

    for (relation_type, is_redacted) in [(None, true), (Some("m.replace"), false)] {
        let mut state = AppState::default();
        let mut room = super::super::tests::unread_diagnostic_room("!room:example.invalid");
        room.unread_count = 1;
        room.notification_count = 1;
        room.highlight_count = 0;
        room.marked_unread = false;
        room.conversation_activity = Some(ConversationActivity {
            timestamp_ms: 37,
            source: ConversationActivitySource::Message,
        });
        room.latest_event = Some(latest(relation_type, is_redacted));
        state.rooms = (vec![room]).into();

        let mut projection = ActivityProjection::default();
        let (_recent, unread, _excluded) = projection.snapshot(&state);
        let placeholder = unread
            .rows
            .first()
            .expect("guarded room unread placeholder");
        assert_eq!(placeholder.kind, ActivityRowKind::RoomUnread);
        assert_eq!(placeholder.timestamp_ms, 37);
        assert!(
            projection
                .fully_read_marker_updates(&state, &ActivityMarkReadTarget::All)
                .is_empty()
        );
    }
}

#[test]
fn activity_projection_does_not_append_annotation_latest_event() {
    let state = AppState {
        rooms: vec![RoomSummary {
            display_name_placeholder: None,
            display_label_placeholder: None,
            room_id: "!room:example.invalid".to_owned(),
            display_name: "Room".to_owned(),
            display_label: "Room".to_owned(),
            original_display_label: "Room".to_owned(),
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
            recency_stamp: Some(42),
            conversation_activity: None,
            latest_event: Some(RoomLatestEventSummary {
                preview_formulas: Vec::new(),
                event_id: "$reaction:example.invalid".to_owned(),
                relation_type: Some("m.annotation".to_owned()),
                relation_event_id: Some("$target:example.invalid".to_owned()),
                thread_root_event_id: None,
                sender_id: Some("@sender:example.invalid".to_owned()),
                sender_label: Some("Sender".to_owned()),
                sender_avatar: None,
                preview: None,
                message_text: None,
                timestamp_ms: 42,
                is_redacted: false,
            }),
            parent_space_ids: Vec::new(),
            dm_space_ids: Vec::new(),
            is_encrypted: false,
            joined_members: 2,
        }]
        .into(),
        ..Default::default()
    };

    let (recent, unread, _excluded) = ActivityProjection::default().snapshot(&state);

    assert!(recent.rows.is_empty());
    assert!(unread.rows.is_empty());
}

fn stale_unread_dm_state(latest: Option<RoomLatestEventSummary>) -> AppState {
    let mut room = super::super::tests::unread_diagnostic_room("!dm:example.invalid");
    room.is_dm = true;
    room.unread_count = 1;
    room.notification_count = 1;
    room.highlight_count = 0;
    room.marked_unread = false;
    room.conversation_activity = Some(ConversationActivity {
        timestamp_ms: 200,
        source: ConversationActivitySource::Message,
    });
    room.latest_event = latest;
    AppState {
        rooms: vec![room].into(),
        ..Default::default()
    }
}

fn stale_unread_dm_old_row() -> ActivityRow {
    ActivityRow::event(
        "!dm:example.invalid".to_owned(),
        "$old:example.invalid".to_owned(),
        Some("@sender:example.invalid".to_owned()),
        "DM".to_owned(),
        Some("Sender".to_owned()),
        Some("old body".to_owned()),
        100,
        true,
        false,
    )
}

#[test]
fn old_row_without_observed_read_boundary_is_not_claimed_unread() {
    // #1061 gap 2: an old cached unread row is not proof that newer
    // conversation activity was resolved.
    let state = stale_unread_dm_state(None);
    let mut projection = ActivityProjection::default();
    projection.ingest(vec![stale_unread_dm_old_row()]);

    let (recent, unread, _excluded) = projection.snapshot(&state);

    assert_eq!(recent.rows.len(), 1);
    assert!(
        unread
            .rows
            .iter()
            .all(|row| row.kind != ActivityRowKind::Event)
    );
    let placeholder = unread
        .rows
        .iter()
        .find(|row| row.kind == ActivityRowKind::RoomUnread)
        .expect("newer unresolved activity is queued as a resolution candidate");
    assert_eq!(placeholder.room_id, "!dm:example.invalid");
    assert_eq!(placeholder.timestamp_ms, 200);
}

#[test]
fn latest_row_without_observed_read_boundary_is_not_claimed_unread() {
    let state = stale_unread_dm_state(Some(RoomLatestEventSummary {
        preview_formulas: Vec::new(),
        event_id: "$new:example.invalid".to_owned(),
        relation_type: None,
        relation_event_id: None,
        thread_root_event_id: None,
        sender_id: Some("@sender:example.invalid".to_owned()),
        sender_label: Some("Sender".to_owned()),
        sender_avatar: None,
        preview: Some("new body".to_owned()),
        message_text: None,
        timestamp_ms: 200,
        is_redacted: false,
    }));
    let mut projection = ActivityProjection::default();
    projection.ingest(vec![stale_unread_dm_old_row()]);

    let (recent, unread, _excluded) = projection.snapshot(&state);

    assert!(
        recent
            .rows
            .iter()
            .any(|row| row.event_id.as_deref() == Some("$new:example.invalid"))
    );
    assert!(
        unread
            .rows
            .iter()
            .all(|row| row.kind != ActivityRowKind::Event)
    );
}

#[test]
fn row_refresh_preserves_the_in_flight_resolution_generation() {
    // PaginateActivity refreshes rows; resetting `Resolving` to `Idle` would
    // make the running generation's settlement inadmissible.
    let mut state = stale_unread_dm_state(None);
    let resolving = ActivityResolutionState::Resolving {
        generation: 3,
        unresolved_room_count: 1,
    };
    state.activity = ActivityState::Open {
        active_tab: ActivityTab::Unread,
        recent: ActivityStream::default(),
        unread: ActivityStream {
            resolution: resolving,
            ..ActivityStream::default()
        },
        mark_read: Default::default(),
    };

    let (_recent, unread, _excluded) =
        ActivityProjection::default().snapshot_preserving_resolution(&state);

    assert_eq!(unread.resolution, resolving);
}

#[test]
fn activity_sender_avatar_falls_back_to_the_own_profile_for_both_row_paths() {
    let own_user_id = "@self:example.invalid";
    let canonical_room_id = "!canonical:example.invalid";
    let latest_room_id = "!latest:example.invalid";
    let own_avatar = koushi_state::AvatarImage {
        mxc_uri: "mxc://example.invalid/own-avatar".to_owned(),
        thumbnail: Default::default(),
    };
    let mut state = AppState {
        session: koushi_state::SessionState::Ready(koushi_state::SessionInfo {
            homeserver: "https://example.invalid".to_owned(),
            user_id: own_user_id.to_owned(),
            device_id: "DEVICE".to_owned(),
            authentication_method: Default::default(),
        }),
        ..Default::default()
    };
    state.profile.own.avatar = Some(own_avatar.clone());

    let mut canonical_room = unread_diagnostic_room(canonical_room_id);
    canonical_room.latest_event = Some(RoomLatestEventSummary {
        preview_formulas: Vec::new(),
        event_id: "$canonical:example.invalid".to_owned(),
        relation_type: None,
        relation_event_id: None,
        thread_root_event_id: None,
        sender_id: Some(own_user_id.to_owned()),
        sender_label: Some("Self".to_owned()),
        sender_avatar: None,
        preview: Some("Synthetic body".to_owned()),
        message_text: None,
        timestamp_ms: 42,
        is_redacted: false,
    });
    let mut latest_room = unread_diagnostic_room(latest_room_id);
    latest_room.latest_event = Some(RoomLatestEventSummary {
        preview_formulas: Vec::new(),
        event_id: "$latest:example.invalid".to_owned(),
        relation_type: None,
        relation_event_id: None,
        thread_root_event_id: None,
        sender_id: Some(own_user_id.to_owned()),
        sender_label: Some("Self".to_owned()),
        sender_avatar: None,
        preview: Some("Synthetic body".to_owned()),
        message_text: None,
        timestamp_ms: 41,
        is_redacted: false,
    });
    state.rooms = (vec![canonical_room, latest_room]).into();

    let mut projection = ActivityProjection::default();
    projection.ingest(vec![ActivityRow::event(
        canonical_room_id.to_owned(),
        "$canonical:example.invalid".to_owned(),
        Some(own_user_id.to_owned()),
        "Canonical room".to_owned(),
        Some("Self".to_owned()),
        Some("Synthetic body".to_owned()),
        42,
        false,
        false,
    )]);

    let (recent, _unread, _excluded) = projection.snapshot(&state);

    assert_eq!(recent.rows.len(), 2);
    for row in recent.rows {
        assert_eq!(
            row.sender_avatar.as_ref(),
            Some(&own_avatar),
            "each row path must use the own profile when the sender avatar is the local user"
        );
    }
}

#[test]
fn activity_sender_without_display_name_is_named_by_account_name_on_both_row_paths() {
    let sender_id = "@frank:example.invalid";
    let canonical_room_id = "!canonical:example.invalid";
    let latest_room_id = "!latest:example.invalid";

    let mut canonical_room = unread_diagnostic_room(canonical_room_id);
    canonical_room.latest_event = Some(RoomLatestEventSummary {
        preview_formulas: Vec::new(),
        event_id: "$canonical:example.invalid".to_owned(),
        relation_type: None,
        relation_event_id: None,
        thread_root_event_id: None,
        sender_id: Some(sender_id.to_owned()),
        sender_label: None,
        sender_avatar: None,
        preview: Some("Synthetic body".to_owned()),
        message_text: None,
        timestamp_ms: 42,
        is_redacted: false,
    });
    let mut latest_room = unread_diagnostic_room(latest_room_id);
    latest_room.latest_event = Some(RoomLatestEventSummary {
        preview_formulas: Vec::new(),
        event_id: "$latest:example.invalid".to_owned(),
        relation_type: None,
        relation_event_id: None,
        thread_root_event_id: None,
        sender_id: Some(sender_id.to_owned()),
        sender_label: None,
        sender_avatar: None,
        preview: Some("Synthetic body".to_owned()),
        message_text: None,
        timestamp_ms: 41,
        is_redacted: false,
    });
    let state = AppState {
        rooms: vec![canonical_room, latest_room].into(),
        ..Default::default()
    };

    let mut projection = ActivityProjection::default();
    projection.ingest(vec![ActivityRow::event(
        canonical_room_id.to_owned(),
        "$canonical:example.invalid".to_owned(),
        Some(sender_id.to_owned()),
        "Canonical room".to_owned(),
        None,
        Some("Synthetic body".to_owned()),
        42,
        false,
        false,
    )]);

    let (recent, _unread, _excluded) = projection.snapshot(&state);

    assert_eq!(recent.rows.len(), 2);
    for row in recent.rows {
        assert_eq!(
            row.sender_label.as_deref(),
            Some("frank"),
            "each row path must name a sender without a display name by their account name"
        );
    }
}
