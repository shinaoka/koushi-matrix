//! Reducer and persistence-model tests for personal saved messages (#60).

use koushi_state::{
    AppAction, AppEffect, AppState, MAX_SAVED_MESSAGE_TIMESTAMP_MS, SavedMessageItem,
    SavedMessagesAccountData, SavedMessagesFailureKind, SavedMessagesLoadState,
    SavedMessagesOperation, SavedMessagesOperationState, SavedMessagesState,
    SessionAuthenticationMethod, SessionInfo, SessionState, UiEvent, apply_save_to_saved_messages,
    apply_unsave_to_saved_messages, normalize_saved_messages, reduce,
    validate_saved_message_target,
};

const ROOM_A: &str = "!room-a:example.invalid";
const ROOM_B: &str = "!room-b:example.invalid";
const EVENT_1: &str = "$event-1:example.invalid";
const EVENT_2: &str = "$event-2:example.invalid";
const EVENT_3: &str = "$event-3:example.invalid";

fn ready_state() -> AppState {
    AppState {
        session: SessionState::Ready(SessionInfo {
            homeserver: "https://example.invalid".to_owned(),
            user_id: "@alice:example.invalid".to_owned(),
            device_id: "DEV1".to_owned(),
            authentication_method: SessionAuthenticationMethod::Password,
        }),
        ..AppState::default()
    }
}

fn item(room_id: &str, event_id: &str, ts: u64) -> SavedMessageItem {
    SavedMessageItem {
        room_id: room_id.to_owned(),
        event_id: event_id.to_owned(),
        ts,
    }
}

#[test]
fn save_unsave_and_list_happy_path() {
    let mut state = ready_state();

    // Load initially empty list.
    assert_eq!(
        reduce(
            &mut state,
            AppAction::SavedMessagesLoadRequested { request_id: 1 }
        ),
        vec![AppEffect::EmitUiEvent(UiEvent::SavedMessagesChanged)]
    );
    assert_eq!(
        state.saved_messages.load,
        SavedMessagesLoadState::Loading { request_id: 1 }
    );
    assert_eq!(
        reduce(
            &mut state,
            AppAction::SavedMessagesLoaded {
                request_id: 1,
                items: Vec::new(),
            }
        ),
        vec![AppEffect::EmitUiEvent(UiEvent::SavedMessagesChanged)]
    );
    assert_eq!(state.saved_messages.load, SavedMessagesLoadState::Loaded);
    assert!(state.saved_messages.list().is_empty());

    // Save first message.
    assert_eq!(
        reduce(
            &mut state,
            AppAction::SavedMessageSaveRequested {
                request_id: 2,
                room_id: ROOM_A.to_owned(),
                event_id: EVENT_1.to_owned(),
            }
        ),
        vec![AppEffect::EmitUiEvent(UiEvent::SavedMessagesChanged)]
    );
    assert_eq!(
        state.saved_messages.operation,
        SavedMessagesOperationState::Working {
            request_id: 2,
            operation: SavedMessagesOperation::Save,
        }
    );
    // Not mutated optimistically before server confirmation.
    assert!(state.saved_messages.list().is_empty());

    let saved_1 = item(ROOM_A, EVENT_1, 1_000);
    assert_eq!(
        reduce(
            &mut state,
            AppAction::SavedMessageOperationSucceeded {
                request_id: 2,
                operation: SavedMessagesOperation::Save,
                items: vec![saved_1.clone()],
            }
        ),
        vec![AppEffect::EmitUiEvent(UiEvent::SavedMessagesChanged)]
    );
    assert_eq!(
        state.saved_messages.operation,
        SavedMessagesOperationState::Succeeded {
            request_id: 2,
            operation: SavedMessagesOperation::Save,
        }
    );
    assert!(state.saved_messages.is_saved(ROOM_A, EVENT_1));
    assert_eq!(state.saved_messages.list(), std::slice::from_ref(&saved_1));

    // Unsave message.
    assert_eq!(
        reduce(
            &mut state,
            AppAction::SavedMessageUnsaveRequested {
                request_id: 3,
                room_id: ROOM_A.to_owned(),
                event_id: EVENT_1.to_owned(),
            }
        ),
        vec![AppEffect::EmitUiEvent(UiEvent::SavedMessagesChanged)]
    );
    assert_eq!(
        reduce(
            &mut state,
            AppAction::SavedMessageOperationSucceeded {
                request_id: 3,
                operation: SavedMessagesOperation::Unsave,
                items: Vec::new(),
            }
        ),
        vec![AppEffect::EmitUiEvent(UiEvent::SavedMessagesChanged)]
    );
    assert_eq!(
        state.saved_messages.operation,
        SavedMessagesOperationState::Succeeded {
            request_id: 3,
            operation: SavedMessagesOperation::Unsave,
        }
    );
    assert!(!state.saved_messages.is_saved(ROOM_A, EVENT_1));
    assert!(state.saved_messages.list().is_empty());
}

#[test]
fn ordering_is_newest_save_first_with_deterministic_tie_break() {
    let unsorted = vec![
        item(ROOM_A, EVENT_1, 1_000),
        item(ROOM_B, EVENT_2, 3_000),
        item(ROOM_B, EVENT_1, 2_000),
        item(ROOM_A, EVENT_3, 2_000),
        item(ROOM_A, EVENT_2, 2_000),
    ];

    let normalized = normalize_saved_messages(unsorted.clone());
    assert_eq!(
        normalized,
        vec![
            item(ROOM_B, EVENT_2, 3_000),
            item(ROOM_A, EVENT_2, 2_000),
            item(ROOM_A, EVENT_3, 2_000),
            item(ROOM_B, EVENT_1, 2_000),
            item(ROOM_A, EVENT_1, 1_000),
        ]
    );

    // Reducer also enforces canonical ordering on load / hydration.
    let mut state = ready_state();
    assert_eq!(
        reduce(
            &mut state,
            AppAction::SavedMessagesHydrated { items: unsorted }
        ),
        vec![AppEffect::EmitUiEvent(UiEvent::SavedMessagesChanged)]
    );
    assert_eq!(state.saved_messages.list(), normalized.as_slice());
}

#[test]
fn duplicate_save_is_idempotent_and_preserves_existing_timestamp() {
    let initial = vec![item(ROOM_A, EVENT_1, 1_500)];
    let (after_first, changed_first) =
        apply_save_to_saved_messages(initial.clone(), ROOM_A, EVENT_1, 9_999)
            .expect("duplicate save should succeed idempotently");
    assert!(!changed_first);
    assert_eq!(after_first, initial);

    let (after_second, changed_second) =
        apply_save_to_saved_messages(after_first, ROOM_A, EVENT_2, 2_500)
            .expect("new save should succeed");
    assert!(changed_second);
    assert_eq!(
        after_second,
        vec![item(ROOM_A, EVENT_2, 2_500), item(ROOM_A, EVENT_1, 1_500)]
    );
}

#[test]
fn out_of_range_timestamps_are_dropped_and_max_ts_is_kept() {
    assert_eq!(MAX_SAVED_MESSAGE_TIMESTAMP_MS, 8_640_000_000_000_000);
    let max_ts = MAX_SAVED_MESSAGE_TIMESTAMP_MS;
    assert_eq!(
        normalize_saved_messages(vec![
            item(ROOM_A, EVENT_1, 1_000),
            item(ROOM_A, EVENT_2, max_ts + 1),
            item(ROOM_B, EVENT_3, u64::MAX),
            item(ROOM_B, EVENT_2, max_ts),
        ]),
        vec![item(ROOM_B, EVENT_2, max_ts), item(ROOM_A, EVENT_1, 1_000)]
    );

    let mut state = ready_state();
    reduce(
        &mut state,
        AppAction::SavedMessagesHydrated {
            items: vec![
                item(ROOM_A, EVENT_1, u64::MAX),
                item(ROOM_A, EVENT_2, 2_000),
            ],
        },
    );
    assert_eq!(state.saved_messages.list(), &[item(ROOM_A, EVENT_2, 2_000)]);

    let (saved, changed) = apply_save_to_saved_messages(Vec::new(), ROOM_A, EVENT_1, u64::MAX)
        .expect("save should succeed");
    assert!(changed);
    assert_eq!(saved, vec![item(ROOM_A, EVENT_1, max_ts)]);
}

#[test]
fn unsave_of_non_saved_item_returns_not_saved_failure_kind() {
    let existing = vec![item(ROOM_A, EVENT_1, 1_000)];
    assert_eq!(
        apply_unsave_to_saved_messages(existing.clone(), ROOM_A, EVENT_2),
        Err(SavedMessagesFailureKind::NotSaved)
    );
    assert_eq!(
        apply_unsave_to_saved_messages(existing.clone(), ROOM_B, EVENT_1),
        Err(SavedMessagesFailureKind::NotSaved)
    );

    let after_remove = apply_unsave_to_saved_messages(existing, ROOM_A, EVENT_1)
        .expect("saved item should be removed");
    assert!(after_remove.is_empty());
}

#[test]
fn invalid_input_is_rejected_without_mutating_saved_list() {
    assert_eq!(
        validate_saved_message_target("", EVENT_1),
        Err(SavedMessagesFailureKind::InvalidRoomId)
    );
    assert_eq!(
        validate_saved_message_target("room-without-sigil", EVENT_1),
        Err(SavedMessagesFailureKind::InvalidRoomId)
    );
    assert_eq!(
        validate_saved_message_target("!room with space:example.invalid", EVENT_1),
        Err(SavedMessagesFailureKind::InvalidRoomId)
    );
    assert_eq!(
        validate_saved_message_target(ROOM_A, ""),
        Err(SavedMessagesFailureKind::InvalidEventId)
    );
    assert_eq!(
        validate_saved_message_target(ROOM_A, "event-without-sigil"),
        Err(SavedMessagesFailureKind::InvalidEventId)
    );
    assert_eq!(
        validate_saved_message_target(ROOM_A, "$event\n:example.invalid"),
        Err(SavedMessagesFailureKind::InvalidEventId)
    );

    let mut state = ready_state();
    reduce(
        &mut state,
        AppAction::SavedMessagesHydrated {
            items: vec![item(ROOM_A, EVENT_1, 1_000)],
        },
    );

    assert_eq!(
        reduce(
            &mut state,
            AppAction::SavedMessageSaveRequested {
                request_id: 10,
                room_id: "invalid-room".to_owned(),
                event_id: EVENT_2.to_owned(),
            }
        ),
        vec![AppEffect::EmitUiEvent(UiEvent::SavedMessagesChanged)]
    );
    assert_eq!(
        state.saved_messages.operation,
        SavedMessagesOperationState::Failed {
            request_id: 10,
            operation: SavedMessagesOperation::Save,
            failure_kind: SavedMessagesFailureKind::InvalidRoomId,
        }
    );
    assert_eq!(state.saved_messages.list(), &[item(ROOM_A, EVENT_1, 1_000)]);

    assert_eq!(
        reduce(
            &mut state,
            AppAction::SavedMessageUnsaveRequested {
                request_id: 11,
                room_id: ROOM_A.to_owned(),
                event_id: "not-an-event".to_owned(),
            }
        ),
        vec![AppEffect::EmitUiEvent(UiEvent::SavedMessagesChanged)]
    );
    assert_eq!(
        state.saved_messages.operation,
        SavedMessagesOperationState::Failed {
            request_id: 11,
            operation: SavedMessagesOperation::Unsave,
            failure_kind: SavedMessagesFailureKind::InvalidEventId,
        }
    );
    assert_eq!(state.saved_messages.list(), &[item(ROOM_A, EVENT_1, 1_000)]);
}

#[test]
fn persistence_account_data_round_trip_contains_only_ids_and_ts() {
    let payload = SavedMessagesAccountData {
        items: normalize_saved_messages(vec![
            item(ROOM_A, EVENT_1, 1_000),
            item(ROOM_B, EVENT_2, 2_000),
        ]),
    };

    let json = serde_json::to_value(&payload).expect("serialize saved messages account data");
    let object = json.as_object().expect("top-level JSON object");
    assert_eq!(object.len(), 1);
    let items = object["items"].as_array().expect("items array");
    assert_eq!(items.len(), 2);
    for entry in items {
        let entry_obj = entry.as_object().expect("entry object");
        assert_eq!(entry_obj.len(), 3);
        assert!(entry_obj.contains_key("room_id"));
        assert!(entry_obj.contains_key("event_id"));
        assert!(entry_obj.contains_key("ts"));
    }

    let decoded: SavedMessagesAccountData =
        serde_json::from_value(json).expect("deserialize saved messages account data");
    assert_eq!(normalize_saved_messages(decoded.items), payload.items);

    // Malformed and duplicate raw account_data entries are cleaned on normalization.
    let raw_dirty = vec![
        item("bad-room", EVENT_1, 5_000),
        item(ROOM_A, "bad-event", 5_000),
        item(ROOM_A, EVENT_1, 1_000),
        item(ROOM_A, EVENT_1, 4_000),
        item(ROOM_B, EVENT_2, 2_000),
    ];
    assert_eq!(
        normalize_saved_messages(raw_dirty),
        vec![item(ROOM_A, EVENT_1, 4_000), item(ROOM_B, EVENT_2, 2_000)]
    );
}

#[test]
fn stale_request_ids_and_remote_account_data_changes_reconcile_cleanly() {
    let mut state = ready_state();

    // Start explicit load #1; hydration arriving mid-load must not clobber it.
    reduce(
        &mut state,
        AppAction::SavedMessagesLoadRequested { request_id: 1 },
    );
    assert!(
        reduce(
            &mut state,
            AppAction::SavedMessagesHydrated {
                items: vec![item(ROOM_A, EVENT_1, 1_000)],
            }
        )
        .is_empty()
    );
    assert_eq!(
        state.saved_messages.load,
        SavedMessagesLoadState::Loading { request_id: 1 }
    );

    // Newer load #2 supersedes #1; stale #1 completion is ignored.
    reduce(
        &mut state,
        AppAction::SavedMessagesLoadRequested { request_id: 2 },
    );
    assert!(
        reduce(
            &mut state,
            AppAction::SavedMessagesLoaded {
                request_id: 1,
                items: vec![item(ROOM_A, EVENT_1, 1_000)],
            }
        )
        .is_empty()
    );
    assert!(
        reduce(
            &mut state,
            AppAction::SavedMessagesLoadFailed {
                request_id: 1,
                failure_kind: SavedMessagesFailureKind::Network,
            }
        )
        .is_empty()
    );
    assert_eq!(
        state.saved_messages.load,
        SavedMessagesLoadState::Loading { request_id: 2 }
    );

    // Load #2 settles with item 1 + item 2.
    reduce(
        &mut state,
        AppAction::SavedMessagesLoaded {
            request_id: 2,
            items: vec![item(ROOM_A, EVENT_1, 1_000), item(ROOM_B, EVENT_2, 2_000)],
        },
    );
    assert_eq!(state.saved_messages.list().len(), 2);

    // Duplicate load #2 completion is ignored.
    assert!(
        reduce(
            &mut state,
            AppAction::SavedMessagesLoaded {
                request_id: 2,
                items: Vec::new(),
            }
        )
        .is_empty()
    );
    assert_eq!(state.saved_messages.list().len(), 2);

    // Unsave request #3 fails with NotSaved because another device already removed EVENT_1;
    // fresh authoritative list from the server reconciles local state!
    reduce(
        &mut state,
        AppAction::SavedMessageUnsaveRequested {
            request_id: 3,
            room_id: ROOM_A.to_owned(),
            event_id: EVENT_1.to_owned(),
        },
    );
    // Stale operation completion with wrong request_id or wrong operation is ignored.
    assert!(
        reduce(
            &mut state,
            AppAction::SavedMessageOperationSucceeded {
                request_id: 99,
                operation: SavedMessagesOperation::Unsave,
                items: Vec::new(),
            }
        )
        .is_empty()
    );
    assert!(
        reduce(
            &mut state,
            AppAction::SavedMessageOperationSucceeded {
                request_id: 3,
                operation: SavedMessagesOperation::Save,
                items: Vec::new(),
            }
        )
        .is_empty()
    );
    assert_eq!(
        reduce(
            &mut state,
            AppAction::SavedMessageOperationFailed {
                request_id: 3,
                operation: SavedMessagesOperation::Unsave,
                failure_kind: SavedMessagesFailureKind::NotSaved,
                items: Some(vec![item(ROOM_B, EVENT_2, 2_000)]),
            }
        ),
        vec![AppEffect::EmitUiEvent(UiEvent::SavedMessagesChanged)]
    );
    assert_eq!(
        state.saved_messages.operation,
        SavedMessagesOperationState::Failed {
            request_id: 3,
            operation: SavedMessagesOperation::Unsave,
            failure_kind: SavedMessagesFailureKind::NotSaved,
        }
    );
    assert_eq!(state.saved_messages.list(), &[item(ROOM_B, EVENT_2, 2_000)]);

    // Load failure preserves last confirmed list.
    reduce(
        &mut state,
        AppAction::SavedMessagesLoadRequested { request_id: 4 },
    );
    reduce(
        &mut state,
        AppAction::SavedMessagesLoadFailed {
            request_id: 4,
            failure_kind: SavedMessagesFailureKind::Network,
        },
    );
    assert_eq!(
        state.saved_messages.load,
        SavedMessagesLoadState::Failed {
            request_id: 4,
            failure_kind: SavedMessagesFailureKind::Network,
        }
    );
    assert_eq!(state.saved_messages.list(), &[item(ROOM_B, EVENT_2, 2_000)]);
}

#[test]
fn non_ready_sessions_reject_actions_and_logout_resets_saved_messages() {
    let mut signed_out = AppState::default();
    assert!(
        reduce(
            &mut signed_out,
            AppAction::SavedMessagesHydrated {
                items: vec![item(ROOM_A, EVENT_1, 1_000)],
            }
        )
        .is_empty()
    );
    assert!(
        reduce(
            &mut signed_out,
            AppAction::SavedMessagesLoadRequested { request_id: 1 }
        )
        .is_empty()
    );
    assert!(
        reduce(
            &mut signed_out,
            AppAction::SavedMessageSaveRequested {
                request_id: 2,
                room_id: ROOM_A.to_owned(),
                event_id: EVENT_1.to_owned(),
            }
        )
        .is_empty()
    );
    assert!(signed_out.saved_messages.list().is_empty());

    let mut ready = ready_state();
    reduce(
        &mut ready,
        AppAction::SavedMessagesHydrated {
            items: vec![item(ROOM_A, EVENT_1, 1_000)],
        },
    );
    assert_eq!(ready.saved_messages.list().len(), 1);

    let effects = reduce(&mut ready, AppAction::LogoutRequested);
    assert!(effects.contains(&AppEffect::EmitUiEvent(UiEvent::SavedMessagesChanged)));
    assert_eq!(ready.saved_messages, SavedMessagesState::default());
}

#[test]
fn saved_messages_debug_output_redacts_room_and_event_ids() {
    let saved = item(ROOM_A, EVENT_1, 1_234);
    let payload = SavedMessagesAccountData {
        items: vec![saved.clone()],
    };
    let mut state = ready_state();
    state.saved_messages.items = vec![saved.clone()];
    let action_save = AppAction::SavedMessageSaveRequested {
        request_id: 1,
        room_id: ROOM_A.to_owned(),
        event_id: EVENT_1.to_owned(),
    };
    let action_unsave = AppAction::SavedMessageUnsaveRequested {
        request_id: 2,
        room_id: ROOM_A.to_owned(),
        event_id: EVENT_1.to_owned(),
    };
    let action_loaded = AppAction::SavedMessagesLoaded {
        request_id: 3,
        items: vec![saved.clone()],
    };

    for output in [
        format!("{saved:?}"),
        format!("{payload:?}"),
        format!("{:?}", state.saved_messages),
        format!("{state:?}"),
        format!("{action_save:?}"),
        format!("{action_unsave:?}"),
        format!("{action_loaded:?}"),
    ] {
        assert!(!output.contains(ROOM_A), "room_id leaked: {output}");
        assert!(!output.contains(EVENT_1), "event_id leaked: {output}");
    }
}

#[test]
fn operation_completion_preserves_in_flight_load_and_invalid_supersedes_working() {
    let mut state = ready_state();

    // Start a Save (#1) and an explicit List (#2) before #1 settles.
    reduce(
        &mut state,
        AppAction::SavedMessageSaveRequested {
            request_id: 1,
            room_id: ROOM_A.to_owned(),
            event_id: EVENT_1.to_owned(),
        },
    );
    reduce(
        &mut state,
        AppAction::SavedMessagesLoadRequested { request_id: 2 },
    );

    // Save #1 succeeds while List #2 is still Loading: load stays Loading { 2 }.
    assert_eq!(
        reduce(
            &mut state,
            AppAction::SavedMessageOperationSucceeded {
                request_id: 1,
                operation: SavedMessagesOperation::Save,
                items: vec![item(ROOM_A, EVENT_1, 1_000)],
            }
        ),
        vec![AppEffect::EmitUiEvent(UiEvent::SavedMessagesChanged)]
    );
    assert_eq!(
        state.saved_messages.load,
        SavedMessagesLoadState::Loading { request_id: 2 }
    );
    assert_eq!(state.saved_messages.list(), &[item(ROOM_A, EVENT_1, 1_000)]);

    // List #2 can now settle with the freshest server list.
    assert_eq!(
        reduce(
            &mut state,
            AppAction::SavedMessagesLoaded {
                request_id: 2,
                items: vec![item(ROOM_B, EVENT_2, 2_000), item(ROOM_A, EVENT_1, 1_000)],
            }
        ),
        vec![AppEffect::EmitUiEvent(UiEvent::SavedMessagesChanged)]
    );
    assert_eq!(state.saved_messages.load, SavedMessagesLoadState::Loaded);
    assert_eq!(state.saved_messages.list().len(), 2);

    // Same invariant when a failed operation carries server-reconciled items while Loading.
    reduce(
        &mut state,
        AppAction::SavedMessageUnsaveRequested {
            request_id: 3,
            room_id: ROOM_A.to_owned(),
            event_id: EVENT_3.to_owned(),
        },
    );
    reduce(
        &mut state,
        AppAction::SavedMessagesLoadRequested { request_id: 4 },
    );
    reduce(
        &mut state,
        AppAction::SavedMessageOperationFailed {
            request_id: 3,
            operation: SavedMessagesOperation::Unsave,
            failure_kind: SavedMessagesFailureKind::NotSaved,
            items: Some(vec![item(ROOM_B, EVENT_2, 2_000)]),
        },
    );
    assert_eq!(
        state.saved_messages.load,
        SavedMessagesLoadState::Loading { request_id: 4 }
    );
    assert_eq!(state.saved_messages.list(), &[item(ROOM_B, EVENT_2, 2_000)]);

    // Invalid request while Working transitions Working -> Failed; the superseded
    // Save #5 already wrote to the homeserver, so its completion still reconciles
    // `items` without touching the newer `operation`.
    reduce(
        &mut state,
        AppAction::SavedMessageSaveRequested {
            request_id: 5,
            room_id: ROOM_A.to_owned(),
            event_id: EVENT_1.to_owned(),
        },
    );
    reduce(
        &mut state,
        AppAction::SavedMessageSaveRequested {
            request_id: 6,
            room_id: "invalid-room".to_owned(),
            event_id: EVENT_1.to_owned(),
        },
    );
    assert_eq!(
        state.saved_messages.operation,
        SavedMessagesOperationState::Failed {
            request_id: 6,
            operation: SavedMessagesOperation::Save,
            failure_kind: SavedMessagesFailureKind::InvalidRoomId,
        }
    );
    assert_eq!(
        reduce(
            &mut state,
            AppAction::SavedMessageOperationSucceeded {
                request_id: 5,
                operation: SavedMessagesOperation::Save,
                items: vec![item(ROOM_A, EVENT_1, 3_000), item(ROOM_B, EVENT_2, 2_000)],
            }
        ),
        vec![AppEffect::EmitUiEvent(UiEvent::SavedMessagesChanged)]
    );
    assert_eq!(
        state.saved_messages.list(),
        &[item(ROOM_A, EVENT_1, 3_000), item(ROOM_B, EVENT_2, 2_000)]
    );
    assert_eq!(
        state.saved_messages.operation,
        SavedMessagesOperationState::Failed {
            request_id: 6,
            operation: SavedMessagesOperation::Save,
            failure_kind: SavedMessagesFailureKind::InvalidRoomId,
        }
    );
    // An in-flight List is still preserved by a superseded reconcile.
    assert_eq!(
        state.saved_messages.load,
        SavedMessagesLoadState::Loading { request_id: 4 }
    );

    // A duplicate of the already-settled superseded completion is ignored.
    assert!(
        reduce(
            &mut state,
            AppAction::SavedMessageOperationSucceeded {
                request_id: 5,
                operation: SavedMessagesOperation::Save,
                items: Vec::new(),
            }
        )
        .is_empty()
    );
    assert_eq!(state.saved_messages.list().len(), 2);
}

#[test]
fn superseded_completion_reconciles_when_newer_mutation_fails_without_items() {
    let mut state = ready_state();
    reduce(
        &mut state,
        AppAction::SavedMessagesHydrated {
            items: vec![item(ROOM_B, EVENT_2, 2_000)],
        },
    );

    // Save #1 is superseded by Save #2 before #1 settles.
    reduce(
        &mut state,
        AppAction::SavedMessageSaveRequested {
            request_id: 1,
            room_id: ROOM_A.to_owned(),
            event_id: EVENT_1.to_owned(),
        },
    );
    reduce(
        &mut state,
        AppAction::SavedMessageSaveRequested {
            request_id: 2,
            room_id: ROOM_A.to_owned(),
            event_id: EVENT_3.to_owned(),
        },
    );

    // #1 wrote to the homeserver: its completion reconciles items but the
    // active operation stays Working { 2 }.
    assert_eq!(
        reduce(
            &mut state,
            AppAction::SavedMessageOperationSucceeded {
                request_id: 1,
                operation: SavedMessagesOperation::Save,
                items: vec![item(ROOM_A, EVENT_1, 3_000), item(ROOM_B, EVENT_2, 2_000)],
            }
        ),
        vec![AppEffect::EmitUiEvent(UiEvent::SavedMessagesChanged)]
    );
    assert_eq!(
        state.saved_messages.operation,
        SavedMessagesOperationState::Working {
            request_id: 2,
            operation: SavedMessagesOperation::Save,
        }
    );
    assert_eq!(state.saved_messages.load, SavedMessagesLoadState::Loaded);

    // The newer Save #2 fails with no server list: the reconciled #1 write stays.
    reduce(
        &mut state,
        AppAction::SavedMessageOperationFailed {
            request_id: 2,
            operation: SavedMessagesOperation::Save,
            failure_kind: SavedMessagesFailureKind::Network,
            items: None,
        },
    );
    assert_eq!(
        state.saved_messages.operation,
        SavedMessagesOperationState::Failed {
            request_id: 2,
            operation: SavedMessagesOperation::Save,
            failure_kind: SavedMessagesFailureKind::Network,
        }
    );
    assert_eq!(
        state.saved_messages.list(),
        &[item(ROOM_A, EVENT_1, 3_000), item(ROOM_B, EVENT_2, 2_000)]
    );

    // A superseded failure that carries the authoritative list reconciles too.
    reduce(
        &mut state,
        AppAction::SavedMessageUnsaveRequested {
            request_id: 3,
            room_id: ROOM_B.to_owned(),
            event_id: EVENT_3.to_owned(),
        },
    );
    reduce(
        &mut state,
        AppAction::SavedMessageSaveRequested {
            request_id: 4,
            room_id: "invalid-room".to_owned(),
            event_id: EVENT_1.to_owned(),
        },
    );
    assert_eq!(
        reduce(
            &mut state,
            AppAction::SavedMessageOperationFailed {
                request_id: 3,
                operation: SavedMessagesOperation::Unsave,
                failure_kind: SavedMessagesFailureKind::NotSaved,
                items: Some(vec![item(ROOM_A, EVENT_1, 3_000)]),
            }
        ),
        vec![AppEffect::EmitUiEvent(UiEvent::SavedMessagesChanged)]
    );
    assert_eq!(state.saved_messages.list(), &[item(ROOM_A, EVENT_1, 3_000)]);
    assert_eq!(
        state.saved_messages.operation,
        SavedMessagesOperationState::Failed {
            request_id: 4,
            operation: SavedMessagesOperation::Save,
            failure_kind: SavedMessagesFailureKind::InvalidRoomId,
        }
    );
}

#[test]
fn superseded_completion_never_regresses_a_newer_settled_list() {
    let mut state = ready_state();
    reduce(
        &mut state,
        AppAction::SavedMessageSaveRequested {
            request_id: 1,
            room_id: ROOM_A.to_owned(),
            event_id: EVENT_1.to_owned(),
        },
    );
    reduce(
        &mut state,
        AppAction::SavedMessageSaveRequested {
            request_id: 2,
            room_id: ROOM_B.to_owned(),
            event_id: EVENT_2.to_owned(),
        },
    );
    // Newer #2 settles first with the fresher authoritative list.
    reduce(
        &mut state,
        AppAction::SavedMessageOperationSucceeded {
            request_id: 2,
            operation: SavedMessagesOperation::Save,
            items: vec![item(ROOM_B, EVENT_2, 2_000), item(ROOM_A, EVENT_1, 1_000)],
        },
    );
    // A late #1 completion carries an older snapshot and must not regress items.
    assert!(
        reduce(
            &mut state,
            AppAction::SavedMessageOperationSucceeded {
                request_id: 1,
                operation: SavedMessagesOperation::Save,
                items: vec![item(ROOM_A, EVENT_1, 1_000)],
            }
        )
        .is_empty()
    );
    assert_eq!(state.saved_messages.list().len(), 2);
    assert_eq!(
        state.saved_messages.operation,
        SavedMessagesOperationState::Succeeded {
            request_id: 2,
            operation: SavedMessagesOperation::Save,
        }
    );
}
