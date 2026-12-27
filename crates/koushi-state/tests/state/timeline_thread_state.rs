use koushi_state::{
    AppAction, AppEffect, AppState, ComposerMode, ComposerState, ComposerSubmissionTarget,
    ComposerSubmissionTerminalOutcome, NavigationState, OperationFailureKind,
    PendingComposerSendKind, RoomSummary, RoomTags, SessionInfo, SessionState, SubmissionId,
    ThreadAttentionState, ThreadListOrder, ThreadOpenIntent, ThreadPaneState, ThreadsListItem,
    TimelinePaneState, UiEvent, reduce,
};

fn session_info() -> SessionInfo {
    SessionInfo {
        homeserver: "https://matrix.example.org".to_owned(),
        user_id: "@user-a:example.invalid".to_owned(),
        device_id: "DEVICE".to_owned(),
        authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
    }
}

fn room(room_id: &str) -> RoomSummary {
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
        parent_space_ids: Vec::new(),
        dm_space_ids: Vec::new(),
        is_encrypted: false,
        joined_members: 0,
    }
}

fn ready_state() -> AppState {
    AppState {
        session: SessionState::Ready(session_info()),
        rooms: vec![room("room-a"), room("room-b")].into(),
        ..AppState::default()
    }
}

fn selected_room_state(room_id: &str) -> AppState {
    let mut state = ready_state();

    let effects = reduce(
        &mut state,
        AppAction::SelectRoom {
            room_id: room_id.to_owned(),
        },
    );

    assert_eq!(state.navigation.active_room_id.as_deref(), Some(room_id));
    assert_eq!(state.timeline.room_id.as_deref(), Some(room_id));
    assert_eq!(
        effects,
        vec![
            AppEffect::SubscribeTimeline {
                room_id: room_id.to_owned(),
            },
            AppEffect::EmitUiEvent(UiEvent::TimelineChanged {
                room_id: room_id.to_owned(),
            }),
        ]
    );

    state
}

#[test]
fn timeline_subscription_success_marks_selected_room_subscribed() {
    let mut state = selected_room_state("room-a");

    let effects = reduce(
        &mut state,
        AppAction::TimelineSubscribed {
            room_id: "room-a".to_owned(),
        },
    );

    assert!(state.timeline.is_subscribed);
    assert_eq!(
        effects,
        vec![AppEffect::EmitUiEvent(UiEvent::TimelineChanged {
            room_id: "room-a".to_owned(),
        })]
    );
}

#[test]
fn timeline_subscription_failure_records_error_for_active_room() {
    let mut state = selected_room_state("room-a");

    let effects = reduce(
        &mut state,
        AppAction::TimelineSubscriptionFailed {
            room_id: "room-a".to_owned(),
            message: "fixture-access-token rejected synthetic-password".to_owned(),
        },
    );

    assert_eq!(state.errors.len(), 1);
    assert_eq!(state.errors[0].code, "timeline_subscription_failed");
    assert_eq!(
        state.errors[0].message,
        "Matrix timeline subscription failed"
    );
    let formatted_errors = format!("{:?}", state.errors);
    assert!(!formatted_errors.contains("fixture-access-token"));
    assert!(!formatted_errors.contains("synthetic-password"));
    assert!(state.errors[0].recoverable);
    assert_eq!(
        effects,
        vec![
            AppEffect::EmitUiEvent(UiEvent::TimelineChanged {
                room_id: "room-a".to_owned(),
            }),
            AppEffect::EmitUiEvent(UiEvent::ErrorChanged),
        ]
    );
}

#[test]
fn timeline_subscription_signals_for_stale_room_are_ignored() {
    let mut state = selected_room_state("room-a");
    let previous_state = state.clone();

    assert_eq!(
        reduce(
            &mut state,
            AppAction::TimelineSubscribed {
                room_id: "room-b".to_owned(),
            },
        ),
        Vec::new()
    );
    assert_eq!(
        reduce(
            &mut state,
            AppAction::TimelineSubscriptionFailed {
                room_id: "room-b".to_owned(),
                message: "late failure".to_owned(),
            },
        ),
        Vec::new()
    );
    assert_eq!(state, previous_state);
}

#[test]
fn composer_draft_change_only_affects_active_room() {
    let mut state = selected_room_state("room-a");

    let effects = reduce(
        &mut state,
        AppAction::ComposerDraftChanged {
            room_id: "room-b".to_owned(),
            document: "ignored".into(),
        },
    );
    assert_eq!(effects, Vec::new());
    assert_eq!(state.timeline.composer.draft, "");

    let effects = reduce(
        &mut state,
        AppAction::ComposerDraftChanged {
            room_id: "room-a".to_owned(),
            document: "hello".into(),
        },
    );

    assert_eq!(state.timeline.composer.draft, "hello");
    assert_eq!(
        effects,
        vec![AppEffect::EmitUiEvent(UiEvent::TimelineChanged {
            room_id: "room-a".to_owned(),
        })]
    );
}

#[test]
fn composer_draft_is_restored_when_switching_back_to_room() {
    let mut state = selected_room_state("room-a");
    reduce(
        &mut state,
        AppAction::ComposerDraftChanged {
            room_id: "room-a".to_owned(),
            document: "room a draft".into(),
        },
    );

    reduce(
        &mut state,
        AppAction::SelectRoom {
            room_id: "room-b".to_owned(),
        },
    );
    assert_eq!(state.timeline.composer.draft, "");

    reduce(
        &mut state,
        AppAction::ComposerDraftChanged {
            room_id: "room-b".to_owned(),
            document: "room b draft".into(),
        },
    );
    reduce(
        &mut state,
        AppAction::SelectRoom {
            room_id: "room-a".to_owned(),
        },
    );

    assert_eq!(state.timeline.composer.draft, "room a draft");

    reduce(
        &mut state,
        AppAction::SelectRoom {
            room_id: "room-b".to_owned(),
        },
    );
    assert_eq!(state.timeline.composer.draft, "room b draft");
}

#[test]
fn composer_draft_store_is_cleared_on_send_and_room_removal() {
    let mut state = selected_room_state("room-a");
    reduce(
        &mut state,
        AppAction::ComposerDraftChanged {
            room_id: "room-a".to_owned(),
            document: "send me".into(),
        },
    );
    reduce(
        &mut state,
        AppAction::SendTextSubmitted {
            room_id: "room-a".to_owned(),
            transaction_id: "txn1".to_owned(),
            body: "send me".to_owned(),
        },
    );
    reduce(
        &mut state,
        AppAction::SelectRoom {
            room_id: "room-b".to_owned(),
        },
    );
    reduce(
        &mut state,
        AppAction::SelectRoom {
            room_id: "room-a".to_owned(),
        },
    );
    assert_eq!(state.timeline.composer.draft, "");

    reduce(
        &mut state,
        AppAction::ComposerDraftChanged {
            room_id: "room-a".to_owned(),
            document: "prune me".into(),
        },
    );
    reduce(
        &mut state,
        AppAction::RoomListUpdated {
            spaces: Vec::new(),
            rooms: vec![room("room-b")],
        },
    );

    assert!(state.composer_drafts.rooms.is_empty());
}

#[test]
fn composer_draft_revision_fences_late_persist_after_accepted_send() {
    let mut state = selected_room_state("room-a");
    reduce(
        &mut state,
        AppAction::ComposerDraftChangedAtRevision {
            room_id: "room-a".to_owned(),
            document: "sent text".into(),
            revision: 1.into(),
        },
    );
    reduce(
        &mut state,
        AppAction::SendTextSubmittedAtRevision {
            room_id: "room-a".to_owned(),
            transaction_id: "txn-sent".to_owned(),
            body: "sent text".to_owned(),
            draft_revision: 1.into(),
        },
    );

    // This models a debounced draft IPC that started before acceptance but
    // reached the reducer after the accepted clear.
    reduce(
        &mut state,
        AppAction::ComposerDraftChangedAtRevision {
            room_id: "room-a".to_owned(),
            document: "sent text".into(),
            revision: 1.into(),
        },
    );

    assert_eq!(state.timeline.composer.draft, "");
    assert!(!state.composer_drafts.rooms.contains_key("room-a"));
}

#[test]
fn composer_draft_revision_keeps_immediate_next_input_over_old_completion() {
    let mut state = selected_room_state("room-a");
    reduce(
        &mut state,
        AppAction::ComposerDraftChangedAtRevision {
            room_id: "room-a".to_owned(),
            document: "first message".into(),
            revision: 1.into(),
        },
    );
    reduce(
        &mut state,
        AppAction::SendTextSubmittedAtRevision {
            room_id: "room-a".to_owned(),
            transaction_id: "txn-first".to_owned(),
            body: "first message".to_owned(),
            draft_revision: 1.into(),
        },
    );
    reduce(
        &mut state,
        AppAction::ComposerDraftChangedAtRevision {
            room_id: "room-a".to_owned(),
            document: "next message".into(),
            revision: 3.into(),
        },
    );
    reduce(
        &mut state,
        AppAction::ComposerDraftChangedAtRevision {
            room_id: "room-a".to_owned(),
            document: "first message".into(),
            revision: 1.into(),
        },
    );

    assert_eq!(state.timeline.composer.draft, "next message");
    assert_eq!(
        state
            .composer_drafts
            .rooms
            .get("room-a")
            .map(koushi_state::ComposerDocument::plain_body),
        Some("next message".to_owned())
    );
}

#[test]
fn composer_draft_revision_keeps_next_input_when_it_persists_before_acceptance() {
    let mut state = selected_room_state("room-a");
    reduce(
        &mut state,
        AppAction::ComposerDraftChangedAtRevision {
            room_id: "room-a".to_owned(),
            document: "first message".into(),
            revision: 1.into(),
        },
    );
    reduce(
        &mut state,
        AppAction::ComposerDraftChangedAtRevision {
            room_id: "room-a".to_owned(),
            document: "next message".into(),
            revision: 2.into(),
        },
    );

    reduce(
        &mut state,
        AppAction::SendTextSubmittedAtRevision {
            room_id: "room-a".to_owned(),
            transaction_id: "txn-first".to_owned(),
            body: "first message".to_owned(),
            draft_revision: 1.into(),
        },
    );

    assert_eq!(state.timeline.composer.draft, "next message");
    assert_eq!(state.timeline.composer.draft_revision, 3.into());
    assert_eq!(
        state
            .composer_drafts
            .rooms
            .get("room-a")
            .map(koushi_state::ComposerDocument::plain_body),
        Some("next message".to_owned())
    );
}

#[test]
fn composer_draft_revision_persists_captured_target_across_room_switch() {
    let mut state = selected_room_state("room-a");
    reduce(
        &mut state,
        AppAction::SelectRoom {
            room_id: "room-b".to_owned(),
        },
    );
    reduce(
        &mut state,
        AppAction::ComposerDraftChangedAtRevision {
            room_id: "room-a".to_owned(),
            document: "room a draft".into(),
            revision: 1.into(),
        },
    );

    assert_eq!(state.timeline.room_id.as_deref(), Some("room-b"));
    assert!(state.timeline.composer.draft.is_empty());

    reduce(
        &mut state,
        AppAction::SelectRoom {
            room_id: "room-a".to_owned(),
        },
    );

    assert_eq!(state.timeline.composer.draft, "room a draft");
    assert_eq!(state.timeline.composer.draft_revision, 1.into());
}

#[test]
fn send_text_sets_pending_transaction_and_emits_send_effect() {
    let mut state = selected_room_state("room-a");
    state.timeline.composer.draft = "hello".to_owned();

    let effects = reduce(
        &mut state,
        AppAction::SendTextSubmitted {
            room_id: "room-a".to_owned(),
            transaction_id: "txn1".to_owned(),
            body: "hello".to_owned(),
        },
    );

    assert_eq!(
        state.timeline.composer.pending_transaction_id.as_deref(),
        Some("txn1")
    );
    assert_eq!(state.timeline.composer.draft, "");
    assert_eq!(
        effects,
        vec![
            AppEffect::SendText {
                room_id: "room-a".to_owned(),
                transaction_id: "txn1".to_owned(),
                body: "hello".to_owned(),
            },
            AppEffect::EmitUiEvent(UiEvent::TimelineChanged {
                room_id: "room-a".to_owned(),
            }),
            AppEffect::CancelPendingMainTimelineNavigation {
                room_id: "room-a".to_owned(),
            },
        ]
    );
}

#[test]
fn send_text_submission_is_ignored_while_send_is_pending() {
    let mut state = selected_room_state("room-a");
    reduce(
        &mut state,
        AppAction::SendTextSubmitted {
            room_id: "room-a".to_owned(),
            transaction_id: "txn1".to_owned(),
            body: "hello".to_owned(),
        },
    );
    state.timeline.composer.draft = "second".to_owned();

    let effects = reduce(
        &mut state,
        AppAction::SendTextSubmitted {
            room_id: "room-a".to_owned(),
            transaction_id: "txn2".to_owned(),
            body: "second".to_owned(),
        },
    );

    assert_eq!(effects, Vec::new());
    assert_eq!(
        state.timeline.composer.pending_transaction_id.as_deref(),
        Some("txn1")
    );
    assert_eq!(state.timeline.composer.draft, "second");
}

#[test]
fn duplicate_submission_id_is_accepted_once_and_stale_completion_is_ignored() {
    let mut state = selected_room_state("room-a");
    state.timeline.composer.draft = "hello".to_owned();
    let submission_id = SubmissionId::new("submission-opaque");

    let first = reduce(
        &mut state,
        AppAction::ComposerSubmissionAccepted {
            submission_id: submission_id.clone(),
            room_id: "room-a".to_owned(),
            transaction_id: "txn1".to_owned(),
            body: "hello".to_owned(),
        },
    );
    let duplicate = reduce(
        &mut state,
        AppAction::ComposerSubmissionAccepted {
            submission_id: submission_id.clone(),
            room_id: "room-a".to_owned(),
            transaction_id: "txn2".to_owned(),
            body: "hello".to_owned(),
        },
    );
    let stale = reduce(
        &mut state,
        AppAction::ComposerSubmissionFinished {
            submission_id: SubmissionId::new("other-submission"),
            room_id: "room-a".to_owned(),
            transaction_id: "txn1".to_owned(),
        },
    );
    let finished = reduce(
        &mut state,
        AppAction::ComposerSubmissionSettled {
            submission_id: submission_id.clone(),
            transaction_id: "txn1".to_owned(),
            target: ComposerSubmissionTarget::Main {
                room_id: "room-a".to_owned(),
            },
            outcome: ComposerSubmissionTerminalOutcome::Succeeded,
        },
    );
    let replay = reduce(
        &mut state,
        AppAction::ComposerSubmissionAccepted {
            submission_id: submission_id.clone(),
            room_id: "room-a".to_owned(),
            transaction_id: "txn3".to_owned(),
            body: "hello".to_owned(),
        },
    );

    // SendText, TimelineChanged, and the #1037 main-pane navigation cancel.
    assert_eq!(first.len(), 3);
    assert!(duplicate.is_empty());
    assert!(stale.is_empty());
    assert_eq!(finished.len(), 1);
    assert!(replay.is_empty());
    assert_eq!(state.timeline.composer.pending_submission_id, None);
    assert_eq!(state.timeline.composer.pending_transaction_id, None);
}

#[test]
fn durable_enqueue_releases_the_composer_without_losing_the_first_terminal() {
    let mut state = selected_room_state("room-a");
    let first = SubmissionId::new("first");
    let second = SubmissionId::new("second");
    let target = ComposerSubmissionTarget::Main {
        room_id: "room-a".to_owned(),
    };
    reduce(
        &mut state,
        AppAction::ComposerSubmissionAccepted {
            submission_id: first.clone(),
            room_id: "room-a".to_owned(),
            transaction_id: "txn-first".to_owned(),
            body: "first".to_owned(),
        },
    );
    reduce(
        &mut state,
        AppAction::ComposerSubmissionQueued {
            submission_id: first.clone(),
            transaction_id: "txn-first".to_owned(),
            target: target.clone(),
            draft_revision: 0.into(),
        },
    );
    assert_eq!(state.timeline.composer.pending_submission_id, None);
    assert!(
        state
            .timeline
            .submission_registry
            .accepted_submission_ids
            .contains(&first)
    );

    reduce(
        &mut state,
        AppAction::ComposerSubmissionAccepted {
            submission_id: second.clone(),
            room_id: "room-a".to_owned(),
            transaction_id: "txn-second".to_owned(),
            body: "second".to_owned(),
        },
    );
    reduce(
        &mut state,
        AppAction::ComposerSubmissionSettled {
            submission_id: first.clone(),
            transaction_id: "txn-first".to_owned(),
            target: target.clone(),
            outcome: ComposerSubmissionTerminalOutcome::Succeeded,
        },
    );
    assert_eq!(
        state.timeline.composer.pending_submission_id,
        Some(second.clone())
    );
    assert!(
        !state
            .timeline
            .submission_registry
            .accepted_submission_ids
            .contains(&first)
    );
    reduce(
        &mut state,
        AppAction::ComposerSubmissionSettled {
            submission_id: second,
            transaction_id: "txn-second".to_owned(),
            target,
            outcome: ComposerSubmissionTerminalOutcome::Succeeded,
        },
    );
    assert_eq!(state.timeline.composer.pending_submission_id, None);
}

#[test]
fn terminal_submission_requires_matching_id_and_transaction() {
    let mut state = selected_room_state("room-a");
    let active = SubmissionId::new("active-submission");
    reduce(
        &mut state,
        AppAction::ComposerSubmissionAccepted {
            submission_id: active.clone(),
            room_id: "room-a".to_owned(),
            transaction_id: "txn-active".to_owned(),
            body: "draft".to_owned(),
        },
    );
    for (submission_id, transaction_id, room_id) in [
        (
            SubmissionId::new("stale-submission"),
            "txn-active",
            "room-a",
        ),
        (active.clone(), "txn-collision", "room-a"),
        (active.clone(), "txn-active", "wrong-room"),
    ] {
        assert!(
            reduce(
                &mut state,
                AppAction::ComposerSubmissionSettled {
                    submission_id,
                    transaction_id: transaction_id.to_owned(),
                    target: ComposerSubmissionTarget::Main {
                        room_id: room_id.to_owned(),
                    },
                    outcome: ComposerSubmissionTerminalOutcome::Succeeded,
                },
            )
            .is_empty()
        );
        assert_eq!(
            state.timeline.composer.pending_submission_id,
            Some(active.clone())
        );
        assert!(
            state
                .timeline
                .submission_registry
                .accepted_submission_ids
                .contains(&active)
        );
    }
    let effects = reduce(
        &mut state,
        AppAction::ComposerSubmissionSettled {
            submission_id: active.clone(),
            transaction_id: "txn-active".to_owned(),
            target: ComposerSubmissionTarget::Main {
                room_id: "room-a".to_owned(),
            },
            outcome: ComposerSubmissionTerminalOutcome::Succeeded,
        },
    );
    assert_eq!(effects.len(), 1);
    assert_eq!(state.timeline.composer.pending_submission_id, None);
    assert!(
        !state
            .timeline
            .submission_registry
            .accepted_submission_ids
            .contains(&active)
    );
}

#[test]
fn submission_tombstones_are_bounded_without_evicting_pending() {
    let mut state = selected_room_state("room-a");
    for index in 0..129 {
        let submission_id = SubmissionId::new(format!("submission-{index}"));
        let transaction_id = format!("txn-{index}");
        reduce(
            &mut state,
            AppAction::ComposerSubmissionAccepted {
                submission_id: submission_id.clone(),
                room_id: "room-a".to_owned(),
                transaction_id: transaction_id.clone(),
                body: "body".to_owned(),
            },
        );
        reduce(
            &mut state,
            AppAction::ComposerSubmissionSettled {
                submission_id,
                transaction_id,
                target: ComposerSubmissionTarget::Main {
                    room_id: "room-a".to_owned(),
                },
                outcome: ComposerSubmissionTerminalOutcome::Succeeded,
            },
        );
    }
    assert_eq!(state.timeline.composer.accepted_submission_ids.len(), 128);
    assert!(
        !state
            .timeline
            .composer
            .accepted_submission_ids
            .contains(&SubmissionId::new("submission-0"))
    );
    assert!(
        state
            .timeline
            .composer
            .accepted_submission_ids
            .contains(&SubmissionId::new("submission-128"))
    );
}

#[test]
fn composer_snapshot_serializes_bounded_accepted_submission_tombstones() {
    let mut composer = ComposerState::default();
    composer
        .accepted_submission_ids
        .push_back(SubmissionId::new("accepted-opaque"));
    let value = serde_json::to_value(composer).expect("composer serializes");
    assert_eq!(
        value["accepted_submission_ids"],
        serde_json::json!(["accepted-opaque"])
    );
}

#[test]
fn global_submission_registry_tracks_offscreen_acceptance_and_settlement() {
    let mut state = selected_room_state("room-b");
    let id = SubmissionId::new("room-a-unknown");
    assert!(
        reduce(
            &mut state,
            AppAction::ComposerSubmissionAccepted {
                submission_id: id.clone(),
                room_id: "room-a".to_owned(),
                transaction_id: "txn-a".to_owned(),
                body: "body".to_owned(),
            }
        )
        .is_empty()
    );
    assert!(
        state
            .timeline
            .submission_registry
            .accepted_submission_ids
            .contains(&id)
    );
    assert_eq!(state.timeline.composer.pending_submission_id, None);
    assert!(
        reduce(
            &mut state,
            AppAction::ComposerSubmissionSettled {
                submission_id: id.clone(),
                transaction_id: "txn-a".to_owned(),
                target: ComposerSubmissionTarget::Main {
                    room_id: "room-a".to_owned()
                },
                outcome: ComposerSubmissionTerminalOutcome::Succeeded,
            }
        )
        .is_empty()
    );
    assert!(
        state
            .timeline
            .submission_registry
            .settled_submission_ids
            .contains(&id)
    );
}

#[test]
fn active_main_enqueue_clears_only_after_durable_acceptance() {
    let mut state = selected_room_state("room-a");
    let submission_id = SubmissionId::new("room-a-visible-accepted");
    reduce(
        &mut state,
        AppAction::ComposerDraftChangedAtRevision {
            room_id: "room-a".to_owned(),
            document: "sent from room a".into(),
            revision: 1.into(),
        },
    );

    reduce(
        &mut state,
        AppAction::ComposerSubmissionAcceptedAtRevision {
            submission_id: submission_id.clone(),
            room_id: "room-a".to_owned(),
            transaction_id: "txn-a-visible".to_owned(),
            body: "sent from room a".to_owned(),
            draft_revision: 1.into(),
        },
    );

    assert_eq!(state.timeline.composer.draft, "sent from room a");
    assert_eq!(state.composer_drafts.room_revision("room-a"), 1.into());
    reduce(
        &mut state,
        AppAction::ComposerSubmissionQueued {
            submission_id,
            transaction_id: "txn-a-visible".to_owned(),
            target: ComposerSubmissionTarget::Main {
                room_id: "room-a".to_owned(),
            },
            draft_revision: 1.into(),
        },
    );
    assert_eq!(state.timeline.composer.draft, "");
    assert_eq!(state.timeline.composer.draft_revision, 2.into());
    assert_eq!(
        state.timeline.composer.last_accepted_clear_revision,
        2.into()
    );
}

#[test]
fn failed_pre_enqueue_submission_keeps_the_persisted_draft() {
    let mut state = selected_room_state("room-a");
    let submission_id = SubmissionId::new("not-queued");
    reduce(
        &mut state,
        AppAction::ComposerDraftChangedAtRevision {
            room_id: "room-a".to_owned(),
            document: "keep this draft".into(),
            revision: 1.into(),
        },
    );
    reduce(
        &mut state,
        AppAction::ComposerSubmissionAcceptedAtRevision {
            submission_id: submission_id.clone(),
            room_id: "room-a".to_owned(),
            transaction_id: "txn-not-queued".to_owned(),
            body: "keep this draft".to_owned(),
            draft_revision: 1.into(),
        },
    );
    reduce(
        &mut state,
        AppAction::ComposerSubmissionSettled {
            submission_id,
            transaction_id: "txn-not-queued".to_owned(),
            target: ComposerSubmissionTarget::Main {
                room_id: "room-a".to_owned(),
            },
            outcome: ComposerSubmissionTerminalOutcome::Failed {
                message: "enqueue failed".to_owned(),
            },
        },
    );
    assert_eq!(state.timeline.composer.draft, "keep this draft");
    assert_eq!(state.composer_drafts.room_revision("room-a"), 1.into());
    assert!(state.composer_drafts.rooms.contains_key("room-a"));
}

#[test]
fn offscreen_main_enqueue_advances_the_captured_room_draft_fence() {
    let mut state = selected_room_state("room-b");
    let submission_id = SubmissionId::new("room-a-accepted");
    reduce(
        &mut state,
        AppAction::ComposerDraftChangedAtRevision {
            room_id: "room-a".to_owned(),
            document: "sent from room a".into(),
            revision: 1.into(),
        },
    );

    reduce(
        &mut state,
        AppAction::ComposerSubmissionAcceptedAtRevision {
            submission_id: submission_id.clone(),
            room_id: "room-a".to_owned(),
            transaction_id: "txn-a".to_owned(),
            body: "sent from room a".to_owned(),
            draft_revision: 1.into(),
        },
    );

    assert_eq!(state.composer_drafts.room_revision("room-a"), 1.into());
    reduce(
        &mut state,
        AppAction::ComposerSubmissionQueued {
            submission_id,
            transaction_id: "txn-a".to_owned(),
            target: ComposerSubmissionTarget::Main {
                room_id: "room-a".to_owned(),
            },
            draft_revision: 1.into(),
        },
    );
    assert_eq!(state.timeline.room_id.as_deref(), Some("room-b"));
    assert!(state.timeline.composer.draft.is_empty());
    assert_eq!(state.composer_drafts.room_revision("room-a"), 2.into());
    assert!(!state.composer_drafts.rooms.contains_key("room-a"));
}

#[test]
fn active_thread_enqueue_clears_only_after_durable_acceptance() {
    let mut state = open_thread_state("room-a", "$root-a");
    let submission_id = SubmissionId::new("root-a-visible-accepted");
    reduce(
        &mut state,
        AppAction::ThreadComposerDraftChangedAtRevision {
            room_id: "room-a".to_owned(),
            root_event_id: "$root-a".to_owned(),
            document: "sent reply".into(),
            revision: 1.into(),
        },
    );

    reduce(
        &mut state,
        AppAction::ThreadSubmissionAcceptedAtRevision {
            submission_id: submission_id.clone(),
            room_id: "room-a".to_owned(),
            root_event_id: "$root-a".to_owned(),
            transaction_id: "txn-root-a-visible".to_owned(),
            body: "sent reply".to_owned(),
            draft_revision: 1.into(),
        },
    );

    assert_eq!(open_thread_composer(&state).draft, "sent reply");
    reduce(
        &mut state,
        AppAction::ComposerSubmissionQueued {
            submission_id,
            transaction_id: "txn-root-a-visible".to_owned(),
            target: ComposerSubmissionTarget::Thread {
                room_id: "room-a".to_owned(),
                root_event_id: "$root-a".to_owned(),
            },
            draft_revision: 1.into(),
        },
    );
    let composer = open_thread_composer(&state);
    assert_eq!(composer.draft, "");
    assert_eq!(composer.draft_revision, 2.into());
    assert_eq!(composer.last_accepted_clear_revision, 2.into());
}

#[test]
fn offscreen_thread_enqueue_advances_fence_and_global_registry() {
    let mut state = open_thread_state("room-a", "$root-b");
    reduce(
        &mut state,
        AppAction::ThreadComposerDraftChangedAtRevision {
            room_id: "room-a".to_owned(),
            root_event_id: "$root-a".to_owned(),
            document: "sent reply".into(),
            revision: 1.into(),
        },
    );
    let submission_id = SubmissionId::new("root-a-accepted");

    reduce(
        &mut state,
        AppAction::ThreadSubmissionAcceptedAtRevision {
            submission_id: submission_id.clone(),
            room_id: "room-a".to_owned(),
            root_event_id: "$root-a".to_owned(),
            transaction_id: "txn-root-a".to_owned(),
            body: "sent reply".to_owned(),
            draft_revision: 1.into(),
        },
    );

    assert_eq!(
        state.composer_drafts.thread_revision("room-a", "$root-a"),
        1.into()
    );
    reduce(
        &mut state,
        AppAction::ComposerSubmissionQueued {
            submission_id: submission_id.clone(),
            transaction_id: "txn-root-a".to_owned(),
            target: ComposerSubmissionTarget::Thread {
                room_id: "room-a".to_owned(),
                root_event_id: "$root-a".to_owned(),
            },
            draft_revision: 1.into(),
        },
    );
    assert_eq!(
        state.composer_drafts.thread_revision("room-a", "$root-a"),
        2.into()
    );
    assert!(
        state
            .composer_drafts
            .threads
            .get("room-a")
            .and_then(|threads| threads.get("$root-a"))
            .is_none()
    );
    assert!(
        state
            .timeline
            .submission_registry
            .accepted_submission_ids
            .contains(&submission_id)
    );
    assert_eq!(open_thread_composer(&state).draft_revision, 0.into());
}

#[test]
fn global_submission_registry_never_evicts_active_and_bounds_only_settled() {
    let mut state = selected_room_state("room-b");
    let first = SubmissionId::new("global-0");
    for index in 0..129 {
        let id = SubmissionId::new(format!("global-{index}"));
        reduce(
            &mut state,
            AppAction::ComposerSubmissionAccepted {
                submission_id: id.clone(),
                room_id: "room-a".to_owned(),
                transaction_id: format!("txn-{index}"),
                body: "body".to_owned(),
            },
        );
    }
    assert_eq!(
        state
            .timeline
            .submission_registry
            .accepted_submission_ids
            .len(),
        129
    );
    assert!(
        state
            .timeline
            .submission_registry
            .accepted_submission_ids
            .contains(&first)
    );
    for index in 0..129 {
        reduce(
            &mut state,
            AppAction::ComposerSubmissionSettled {
                submission_id: SubmissionId::new(format!("global-{index}")),
                transaction_id: format!("txn-{index}"),
                target: ComposerSubmissionTarget::Main {
                    room_id: "room-a".to_owned(),
                },
                outcome: ComposerSubmissionTerminalOutcome::Succeeded,
            },
        );
    }
    assert!(
        state
            .timeline
            .submission_registry
            .accepted_submission_ids
            .is_empty()
    );
    assert_eq!(
        state
            .timeline
            .submission_registry
            .settled_submission_ids
            .len(),
        128
    );
    assert!(
        !state
            .timeline
            .submission_registry
            .settled_submission_ids
            .contains(&first)
    );
}

#[test]
fn thread_terminal_submission_requires_matching_id_and_transaction() {
    let mut state = open_thread_state("room-a", "$root");
    let active = SubmissionId::new("active-thread-submission");
    reduce(
        &mut state,
        AppAction::ThreadSubmissionAccepted {
            submission_id: active.clone(),
            room_id: "room-a".to_owned(),
            root_event_id: "$root".to_owned(),
            transaction_id: "txn-thread".to_owned(),
            body: "reply".to_owned(),
        },
    );
    assert!(
        reduce(
            &mut state,
            AppAction::ComposerSubmissionSettled {
                submission_id: SubmissionId::new("other"),
                transaction_id: "txn-thread".to_owned(),
                target: ComposerSubmissionTarget::Thread {
                    room_id: "room-a".to_owned(),
                    root_event_id: "$root".to_owned(),
                },
                outcome: ComposerSubmissionTerminalOutcome::Cancelled,
            },
        )
        .is_empty()
    );
    assert_eq!(
        open_thread_composer(&state).pending_submission_id,
        Some(active)
    );
}

#[test]
fn legacy_main_terminals_are_noop_during_submission_owned_pending() {
    let mut state = selected_room_state("room-a");
    let submission_id = SubmissionId::new("submission-main");
    reduce(
        &mut state,
        AppAction::ComposerSubmissionAccepted {
            submission_id: submission_id.clone(),
            room_id: "room-a".to_owned(),
            transaction_id: "txn-main".to_owned(),
            body: "body".to_owned(),
        },
    );
    for action in [
        AppAction::SendTextFinished {
            room_id: "room-a".to_owned(),
            transaction_id: "txn-main".to_owned(),
        },
        AppAction::SendTextFailed {
            room_id: "room-a".to_owned(),
            transaction_id: "txn-main".to_owned(),
            message: "legacy failure".to_owned(),
        },
    ] {
        let before = state.clone();
        assert!(reduce(&mut state, action).is_empty());
        assert_eq!(state, before);
    }
    assert!(
        !reduce(
            &mut state,
            AppAction::ComposerSubmissionSettled {
                submission_id,
                transaction_id: "txn-main".to_owned(),
                target: ComposerSubmissionTarget::Main {
                    room_id: "room-a".to_owned(),
                },
                outcome: ComposerSubmissionTerminalOutcome::Succeeded,
            },
        )
        .is_empty()
    );
    assert!(state.timeline.composer.pending_submission_id.is_none());
}

#[test]
fn legacy_thread_terminals_are_noop_during_submission_owned_pending() {
    let mut state = open_thread_state("room-a", "$root");
    let submission_id = SubmissionId::new("submission-thread");
    reduce(
        &mut state,
        AppAction::ThreadSubmissionAccepted {
            submission_id: submission_id.clone(),
            room_id: "room-a".to_owned(),
            root_event_id: "$root".to_owned(),
            transaction_id: "txn-thread".to_owned(),
            body: "body".to_owned(),
        },
    );
    for action in [
        AppAction::ThreadReplyFinished {
            room_id: "room-a".to_owned(),
            root_event_id: "$root".to_owned(),
            transaction_id: "txn-thread".to_owned(),
        },
        AppAction::ThreadReplyFailed {
            room_id: "room-a".to_owned(),
            root_event_id: "$root".to_owned(),
            transaction_id: "txn-thread".to_owned(),
            message: "legacy failure".to_owned(),
        },
    ] {
        let before = state.clone();
        assert!(reduce(&mut state, action).is_empty());
        assert_eq!(state, before);
    }
    assert!(
        !reduce(
            &mut state,
            AppAction::ComposerSubmissionSettled {
                submission_id,
                transaction_id: "txn-thread".to_owned(),
                target: ComposerSubmissionTarget::Thread {
                    room_id: "room-a".to_owned(),
                    root_event_id: "$root".to_owned(),
                },
                outcome: ComposerSubmissionTerminalOutcome::Succeeded,
            },
        )
        .is_empty()
    );
    assert!(open_thread_composer(&state).pending_submission_id.is_none());
}

#[test]
fn send_text_submission_for_stale_room_is_ignored() {
    let mut state = selected_room_state("room-a");
    state.timeline.composer.draft = "hello".to_owned();
    let previous_state = state.clone();

    let effects = reduce(
        &mut state,
        AppAction::SendTextSubmitted {
            room_id: "room-b".to_owned(),
            transaction_id: "txn1".to_owned(),
            body: "hello".to_owned(),
        },
    );

    assert_eq!(effects, Vec::new());
    assert_eq!(state, previous_state);
}

#[test]
fn send_text_finished_clears_matching_active_transaction() {
    let mut state = selected_room_state("room-a");
    reduce(
        &mut state,
        AppAction::SendTextSubmitted {
            room_id: "room-a".to_owned(),
            transaction_id: "txn1".to_owned(),
            body: "hello".to_owned(),
        },
    );

    let effects = reduce(
        &mut state,
        AppAction::SendTextFinished {
            room_id: "room-b".to_owned(),
            transaction_id: "txn1".to_owned(),
        },
    );
    assert_eq!(effects, Vec::new());
    assert_eq!(
        state.timeline.composer.pending_transaction_id.as_deref(),
        Some("txn1")
    );

    let effects = reduce(
        &mut state,
        AppAction::SendTextFinished {
            room_id: "room-a".to_owned(),
            transaction_id: "txn2".to_owned(),
        },
    );
    assert_eq!(effects, Vec::new());
    assert_eq!(
        state.timeline.composer.pending_transaction_id.as_deref(),
        Some("txn1")
    );

    let effects = reduce(
        &mut state,
        AppAction::SendTextFinished {
            room_id: "room-a".to_owned(),
            transaction_id: "txn1".to_owned(),
        },
    );

    assert_eq!(state.timeline.composer.pending_transaction_id, None);
    assert_eq!(
        effects,
        vec![AppEffect::EmitUiEvent(UiEvent::TimelineChanged {
            room_id: "room-a".to_owned(),
        })]
    );
}

#[test]
fn timeline_backward_pagination_sets_pending_and_clears_on_completion() {
    let mut state = selected_room_state("room-a");

    let effects = reduce(
        &mut state,
        AppAction::TimelineBackPaginationRequested {
            room_id: "room-a".to_owned(),
        },
    );

    assert!(state.timeline.is_paginating_backwards);
    assert_eq!(
        effects,
        vec![
            AppEffect::PaginateTimelineBackwards {
                room_id: "room-a".to_owned(),
            },
            AppEffect::EmitUiEvent(UiEvent::TimelineChanged {
                room_id: "room-a".to_owned(),
            }),
        ]
    );

    assert_eq!(
        reduce(
            &mut state,
            AppAction::TimelineBackPaginationRequested {
                room_id: "room-a".to_owned(),
            },
        ),
        Vec::new()
    );

    let effects = reduce(
        &mut state,
        AppAction::TimelineBackPaginationFinished {
            room_id: "room-a".to_owned(),
        },
    );

    assert!(!state.timeline.is_paginating_backwards);
    assert_eq!(
        effects,
        vec![AppEffect::EmitUiEvent(UiEvent::TimelineChanged {
            room_id: "room-a".to_owned(),
        })]
    );
}

#[test]
fn stale_timeline_backward_pagination_signals_are_ignored() {
    let mut state = selected_room_state("room-a");
    let previous_state = state.clone();

    assert_eq!(
        reduce(
            &mut state,
            AppAction::TimelineBackPaginationRequested {
                room_id: "room-b".to_owned(),
            },
        ),
        Vec::new()
    );
    assert_eq!(
        reduce(
            &mut state,
            AppAction::TimelineBackPaginationFinished {
                room_id: "room-b".to_owned(),
            },
        ),
        Vec::new()
    );
    assert_eq!(state, previous_state);
}

#[test]
fn opening_thread_requests_thread_timeline_and_subscription_success_opens_pane() {
    let mut state = selected_room_state("room-a");

    let effects = reduce(
        &mut state,
        AppAction::OpenThread {
            room_id: "room-a".to_owned(),
            root_event_id: "$root".to_owned(),
            intent: ThreadOpenIntent::ExistingThread,
        },
    );

    assert_eq!(
        state.thread,
        ThreadPaneState::Opening {
            room_id: "room-a".to_owned(),
            root_event_id: "$root".to_owned(),
            intent: ThreadOpenIntent::ExistingThread,
        }
    );
    assert_eq!(
        effects,
        vec![
            AppEffect::OpenThreadTimeline {
                room_id: "room-a".to_owned(),
                root_event_id: "$root".to_owned(),
                intent: ThreadOpenIntent::ExistingThread,
            },
            AppEffect::EmitUiEvent(UiEvent::ThreadChanged),
        ]
    );

    let effects = reduce(
        &mut state,
        AppAction::ThreadSubscribed {
            room_id: "room-a".to_owned(),
            root_event_id: "$root".to_owned(),
        },
    );

    assert_eq!(
        state.thread,
        ThreadPaneState::Open {
            room_id: "room-a".to_owned(),
            root_event_id: "$root".to_owned(),
            intent: ThreadOpenIntent::ExistingThread,
            is_subscribed: true,
            composer: ComposerState::default(),
            staged_uploads: Vec::new(),
        }
    );
    assert_eq!(
        effects,
        vec![AppEffect::EmitUiEvent(UiEvent::ThreadChanged)]
    );
}

#[test]
fn new_thread_draft_intent_is_retained_and_promoted_by_matching_submission() {
    let mut state = selected_room_state("room-a");
    let open_effects = reduce(
        &mut state,
        AppAction::OpenThread {
            room_id: "room-a".to_owned(),
            root_event_id: "$root".to_owned(),
            intent: ThreadOpenIntent::NewThreadDraft,
        },
    );
    assert_eq!(
        open_effects,
        vec![
            AppEffect::OpenThreadTimeline {
                room_id: "room-a".to_owned(),
                root_event_id: "$root".to_owned(),
                intent: ThreadOpenIntent::NewThreadDraft,
            },
            AppEffect::EmitUiEvent(UiEvent::ThreadChanged),
        ]
    );
    assert_eq!(
        state.thread,
        ThreadPaneState::Open {
            room_id: "room-a".to_owned(),
            root_event_id: "$root".to_owned(),
            intent: ThreadOpenIntent::NewThreadDraft,
            is_subscribed: false,
            composer: ComposerState::default(),
            staged_uploads: Vec::new(),
        }
    );

    reduce(
        &mut state,
        AppAction::ThreadSubscribed {
            room_id: "room-a".to_owned(),
            root_event_id: "$root".to_owned(),
        },
    );
    assert_eq!(
        state.thread,
        ThreadPaneState::Open {
            room_id: "room-a".to_owned(),
            root_event_id: "$root".to_owned(),
            intent: ThreadOpenIntent::NewThreadDraft,
            is_subscribed: true,
            composer: ComposerState::default(),
            staged_uploads: Vec::new(),
        }
    );

    let effects = reduce(
        &mut state,
        AppAction::ThreadSubmissionAccepted {
            submission_id: SubmissionId::new("first-thread-reply"),
            room_id: "room-a".to_owned(),
            root_event_id: "$root".to_owned(),
            transaction_id: "txn-first-thread-reply".to_owned(),
            body: "first reply".to_owned(),
        },
    );

    assert_eq!(
        thread_intent(&state),
        Some(ThreadOpenIntent::ExistingThread)
    );
    assert_eq!(
        effects,
        vec![AppEffect::EmitUiEvent(UiEvent::ThreadChanged)]
    );
}

#[test]
fn matching_event_backed_activity_promotes_only_the_current_draft() {
    let mut state =
        open_thread_state_with_intent("room-a", "$root", ThreadOpenIntent::NewThreadDraft);
    let previous = state.clone();

    assert!(
        reduce(
            &mut state,
            AppAction::ThreadActivityObserved {
                room_id: "room-a".to_owned(),
                root_event_id: "$other-root".to_owned(),
            },
        )
        .is_empty()
    );
    assert_eq!(state, previous);

    assert_eq!(
        reduce(
            &mut state,
            AppAction::ThreadActivityObserved {
                room_id: "room-a".to_owned(),
                root_event_id: "$root".to_owned(),
            },
        ),
        vec![AppEffect::EmitUiEvent(UiEvent::ThreadChanged)]
    );
    assert_eq!(
        thread_intent(&state),
        Some(ThreadOpenIntent::ExistingThread)
    );

    let promoted = state.clone();
    assert!(
        reduce(
            &mut state,
            AppAction::ThreadActivityObserved {
                room_id: "room-a".to_owned(),
                root_event_id: "$root".to_owned(),
            },
        )
        .is_empty()
    );
    assert_eq!(state, promoted);
}

#[test]
fn thread_attention_updates_matching_open_thread_only() {
    let mut state = open_thread_state("room-a", "$root");

    assert_eq!(
        state.thread_attention,
        ThreadAttentionState::Tracking {
            room_id: "room-a".to_owned(),
            root_event_id: "$root".to_owned(),
            notification_count: 0,
            highlight_count: 0,
            live_event_marker_count: 0,
        }
    );

    let effects = reduce(
        &mut state,
        AppAction::ThreadAttentionUpdated {
            room_id: "room-a".to_owned(),
            root_event_id: "$root".to_owned(),
            notification_count: 4,
            highlight_count: 1,
            live_event_marker_count: 2,
        },
    );

    assert_eq!(
        state.thread_attention,
        ThreadAttentionState::Tracking {
            room_id: "room-a".to_owned(),
            root_event_id: "$root".to_owned(),
            notification_count: 4,
            highlight_count: 1,
            live_event_marker_count: 2,
        }
    );
    assert_eq!(
        effects,
        vec![AppEffect::EmitUiEvent(UiEvent::ThreadChanged)]
    );

    let previous = state.clone();
    let effects = reduce(
        &mut state,
        AppAction::ThreadAttentionUpdated {
            room_id: "room-a".to_owned(),
            root_event_id: "$other-root".to_owned(),
            notification_count: 9,
            highlight_count: 9,
            live_event_marker_count: 9,
        },
    );

    assert_eq!(state, previous);
    assert!(effects.is_empty());
}

fn open_thread_state(room_id: &str, root_event_id: &str) -> AppState {
    open_thread_state_with_intent(room_id, root_event_id, ThreadOpenIntent::ExistingThread)
}

fn open_thread_state_with_intent(
    room_id: &str,
    root_event_id: &str,
    intent: ThreadOpenIntent,
) -> AppState {
    let mut state = selected_room_state(room_id);
    reduce(
        &mut state,
        AppAction::OpenThread {
            room_id: room_id.to_owned(),
            root_event_id: root_event_id.to_owned(),
            intent,
        },
    );
    reduce(
        &mut state,
        AppAction::ThreadSubscribed {
            room_id: room_id.to_owned(),
            root_event_id: root_event_id.to_owned(),
        },
    );
    state
}

fn thread_intent(state: &AppState) -> Option<ThreadOpenIntent> {
    match &state.thread {
        ThreadPaneState::Opening { intent, .. }
        | ThreadPaneState::Open { intent, .. }
        | ThreadPaneState::Failed { intent, .. } => Some(intent.clone()),
        ThreadPaneState::Closed => None,
    }
}

fn open_thread_composer(state: &AppState) -> &ComposerState {
    match &state.thread {
        ThreadPaneState::Open { composer, .. } => composer,
        other => panic!("expected open thread, got {other:?}"),
    }
}

fn set_open_thread_draft(state: &mut AppState, draft: &str) {
    match &mut state.thread {
        ThreadPaneState::Open { composer, .. } => {
            composer.draft = draft.to_owned();
            composer.document = draft.into();
        }
        other => panic!("expected open thread, got {other:?}"),
    }
}

#[test]
fn thread_composer_draft_change_only_affects_matching_open_thread() {
    let mut state = open_thread_state("room-a", "$root");
    state.timeline.composer.draft = "main draft".to_owned();
    state.timeline.composer.document = "main draft".into();

    let effects = reduce(
        &mut state,
        AppAction::ThreadComposerDraftChanged {
            room_id: "room-a".to_owned(),
            root_event_id: "$other".to_owned(),
            document: "ignored".into(),
        },
    );
    assert_eq!(effects, Vec::new());
    assert_eq!(open_thread_composer(&state).draft, "");

    let effects = reduce(
        &mut state,
        AppAction::ThreadComposerDraftChanged {
            room_id: "room-a".to_owned(),
            root_event_id: "$root".to_owned(),
            document: "thread draft".into(),
        },
    );

    assert_eq!(open_thread_composer(&state).draft, "thread draft");
    assert_eq!(state.timeline.composer.draft, "main draft");
    assert_eq!(
        effects,
        vec![AppEffect::EmitUiEvent(UiEvent::ThreadChanged)]
    );
}

#[test]
fn thread_composer_draft_is_restored_when_thread_reopens() {
    let mut state = open_thread_state("room-a", "$root");

    reduce(
        &mut state,
        AppAction::ThreadComposerDraftChanged {
            room_id: "room-a".to_owned(),
            root_event_id: "$root".to_owned(),
            document: "thread draft".into(),
        },
    );
    reduce(&mut state, AppAction::CloseThread);
    assert_eq!(state.thread, ThreadPaneState::Closed);

    reduce(
        &mut state,
        AppAction::OpenThread {
            room_id: "room-a".to_owned(),
            root_event_id: "$root".to_owned(),
            intent: ThreadOpenIntent::ExistingThread,
        },
    );
    reduce(
        &mut state,
        AppAction::ThreadSubscribed {
            room_id: "room-a".to_owned(),
            root_event_id: "$root".to_owned(),
        },
    );

    assert_eq!(open_thread_composer(&state).draft, "thread draft");
}

#[test]
fn thread_composer_draft_store_is_cleared_on_reply_and_room_removal() {
    let mut state = open_thread_state("room-a", "$root");
    reduce(
        &mut state,
        AppAction::ThreadComposerDraftChanged {
            room_id: "room-a".to_owned(),
            root_event_id: "$root".to_owned(),
            document: "reply me".into(),
        },
    );
    reduce(
        &mut state,
        AppAction::ThreadReplySubmitted {
            room_id: "room-a".to_owned(),
            root_event_id: "$root".to_owned(),
            transaction_id: "txn-thread".to_owned(),
            body: "reply me".to_owned(),
        },
    );
    reduce(&mut state, AppAction::CloseThread);
    reduce(
        &mut state,
        AppAction::OpenThread {
            room_id: "room-a".to_owned(),
            root_event_id: "$root".to_owned(),
            intent: ThreadOpenIntent::ExistingThread,
        },
    );
    reduce(
        &mut state,
        AppAction::ThreadSubscribed {
            room_id: "room-a".to_owned(),
            root_event_id: "$root".to_owned(),
        },
    );
    assert_eq!(open_thread_composer(&state).draft, "");

    reduce(
        &mut state,
        AppAction::ThreadComposerDraftChanged {
            room_id: "room-a".to_owned(),
            root_event_id: "$root".to_owned(),
            document: "prune me".into(),
        },
    );
    reduce(
        &mut state,
        AppAction::RoomListUpdated {
            spaces: Vec::new(),
            rooms: vec![room("room-b")],
        },
    );

    assert!(state.composer_drafts.threads.is_empty());
}

#[test]
fn thread_composer_draft_revision_fences_late_persist_and_isolates_roots() {
    let mut state = open_thread_state("room-a", "$root-a");
    reduce(
        &mut state,
        AppAction::ThreadComposerDraftChangedAtRevision {
            room_id: "room-a".to_owned(),
            root_event_id: "$root-a".to_owned(),
            document: "sent reply".into(),
            revision: 1.into(),
        },
    );
    reduce(
        &mut state,
        AppAction::ThreadReplySubmittedAtRevision {
            room_id: "room-a".to_owned(),
            root_event_id: "$root-a".to_owned(),
            transaction_id: "txn-thread".to_owned(),
            body: "sent reply".to_owned(),
            draft_revision: 1.into(),
        },
    );
    reduce(
        &mut state,
        AppAction::ThreadComposerDraftChangedAtRevision {
            room_id: "room-a".to_owned(),
            root_event_id: "$root-a".to_owned(),
            document: "next reply".into(),
            revision: 3.into(),
        },
    );
    reduce(
        &mut state,
        AppAction::ThreadComposerDraftChangedAtRevision {
            room_id: "room-a".to_owned(),
            root_event_id: "$root-a".to_owned(),
            document: "sent reply".into(),
            revision: 1.into(),
        },
    );
    reduce(
        &mut state,
        AppAction::ThreadComposerDraftChangedAtRevision {
            room_id: "room-a".to_owned(),
            root_event_id: "$root-b".to_owned(),
            document: "other root".into(),
            revision: 1.into(),
        },
    );

    assert_eq!(open_thread_composer(&state).draft, "next reply");
    assert_eq!(
        state
            .composer_drafts
            .threads
            .get("room-a")
            .and_then(|threads| threads.get("$root-a"))
            .map(koushi_state::ComposerDocument::plain_body),
        Some("next reply".to_owned())
    );
    assert_eq!(
        state
            .composer_drafts
            .threads
            .get("room-a")
            .and_then(|threads| threads.get("$root-b"))
            .map(koushi_state::ComposerDocument::plain_body),
        Some("other root".to_owned())
    );
    assert_eq!(open_thread_composer(&state).draft, "next reply");
}

#[test]
fn thread_composer_draft_revision_keeps_next_input_persisted_before_acceptance() {
    let mut state = open_thread_state("room-a", "$root-a");
    reduce(
        &mut state,
        AppAction::ThreadComposerDraftChangedAtRevision {
            room_id: "room-a".to_owned(),
            root_event_id: "$root-a".to_owned(),
            document: "sent reply".into(),
            revision: 1.into(),
        },
    );
    reduce(
        &mut state,
        AppAction::ThreadComposerDraftChangedAtRevision {
            room_id: "room-a".to_owned(),
            root_event_id: "$root-a".to_owned(),
            document: "next reply".into(),
            revision: 2.into(),
        },
    );

    reduce(
        &mut state,
        AppAction::ThreadReplySubmittedAtRevision {
            room_id: "room-a".to_owned(),
            root_event_id: "$root-a".to_owned(),
            transaction_id: "txn-thread".to_owned(),
            body: "sent reply".to_owned(),
            draft_revision: 1.into(),
        },
    );

    assert_eq!(open_thread_composer(&state).draft, "next reply");
    assert_eq!(open_thread_composer(&state).draft_revision, 3.into());
    assert_eq!(
        state
            .composer_drafts
            .threads
            .get("room-a")
            .and_then(|threads| threads.get("$root-a"))
            .map(koushi_state::ComposerDocument::plain_body),
        Some("next reply".to_owned())
    );
}

#[test]
fn thread_reply_submit_sets_thread_pending_reply_and_leaves_main_composer_alone() {
    let mut state = open_thread_state("room-a", "$root");
    state.timeline.composer.draft = "main draft".to_owned();
    set_open_thread_draft(&mut state, "thread reply");

    let effects = reduce(
        &mut state,
        AppAction::ThreadReplySubmitted {
            room_id: "room-a".to_owned(),
            root_event_id: "$root".to_owned(),
            transaction_id: "txn-thread".to_owned(),
            body: "thread reply".to_owned(),
        },
    );

    let composer = open_thread_composer(&state);
    assert_eq!(
        composer.pending_transaction_id.as_deref(),
        Some("txn-thread")
    );
    // #1643: a composer send without a reply target is a plain thread
    // message, not a reply to the root.
    assert_eq!(
        composer.pending_send_kind,
        Some(PendingComposerSendKind::Plain)
    );
    assert_eq!(composer.draft, "");
    assert_eq!(state.timeline.composer.pending_transaction_id, None);
    assert_eq!(state.timeline.composer.draft, "main draft");
    assert_eq!(
        effects,
        vec![AppEffect::EmitUiEvent(UiEvent::ThreadChanged)]
    );
}

#[test]
fn duplicate_thread_submission_id_is_accepted_once() {
    let mut state = open_thread_state("room-a", "$root");
    let submission_id = SubmissionId::new("thread-submission");
    let action = || AppAction::ThreadSubmissionAccepted {
        submission_id: submission_id.clone(),
        room_id: "room-a".to_owned(),
        root_event_id: "$root".to_owned(),
        transaction_id: "txn-thread".to_owned(),
        body: "reply".to_owned(),
    };

    assert_eq!(reduce(&mut state, action()).len(), 1);
    assert!(reduce(&mut state, action()).is_empty());
    assert_eq!(
        open_thread_composer(&state).pending_submission_id,
        Some(submission_id)
    );
}

#[test]
fn thread_reply_submit_is_ignored_unless_ready_matching_open_and_idle() {
    let mut state = open_thread_state("room-a", "$root");
    reduce(
        &mut state,
        AppAction::ThreadReplySubmitted {
            room_id: "room-a".to_owned(),
            root_event_id: "$root".to_owned(),
            transaction_id: "txn-one".to_owned(),
            body: "first".to_owned(),
        },
    );
    set_open_thread_draft(&mut state, "second draft");
    let pending_state = state.clone();

    assert_eq!(
        reduce(
            &mut state,
            AppAction::ThreadReplySubmitted {
                room_id: "room-a".to_owned(),
                root_event_id: "$root".to_owned(),
                transaction_id: "txn-two".to_owned(),
                body: "second".to_owned(),
            },
        ),
        Vec::new()
    );
    assert_eq!(state, pending_state);

    let mut signed_out = AppState {
        session: SessionState::SignedOut,
        thread: ThreadPaneState::Open {
            room_id: "room-a".to_owned(),
            root_event_id: "$root".to_owned(),
            intent: ThreadOpenIntent::ExistingThread,
            is_subscribed: true,
            composer: ComposerState::default(),
            staged_uploads: Vec::new(),
        },
        ..AppState::default()
    };
    let signed_out_before = signed_out.clone();
    assert_eq!(
        reduce(
            &mut signed_out,
            AppAction::ThreadReplySubmitted {
                room_id: "room-a".to_owned(),
                root_event_id: "$root".to_owned(),
                transaction_id: "txn".to_owned(),
                body: "ignored".to_owned(),
            },
        ),
        Vec::new()
    );
    assert_eq!(signed_out, signed_out_before);
}

#[test]
fn thread_reply_finished_clears_only_matching_thread_transaction() {
    let mut state = open_thread_state("room-a", "$root");
    reduce(
        &mut state,
        AppAction::ThreadReplySubmitted {
            room_id: "room-a".to_owned(),
            root_event_id: "$root".to_owned(),
            transaction_id: "txn-thread".to_owned(),
            body: "thread reply".to_owned(),
        },
    );

    for action in [
        AppAction::ThreadReplyFinished {
            room_id: "room-b".to_owned(),
            root_event_id: "$root".to_owned(),
            transaction_id: "txn-thread".to_owned(),
        },
        AppAction::ThreadReplyFinished {
            room_id: "room-a".to_owned(),
            root_event_id: "$other".to_owned(),
            transaction_id: "txn-thread".to_owned(),
        },
        AppAction::ThreadReplyFinished {
            room_id: "room-a".to_owned(),
            root_event_id: "$root".to_owned(),
            transaction_id: "txn-other".to_owned(),
        },
    ] {
        assert_eq!(reduce(&mut state, action), Vec::new());
        assert_eq!(
            open_thread_composer(&state)
                .pending_transaction_id
                .as_deref(),
            Some("txn-thread")
        );
    }

    let effects = reduce(
        &mut state,
        AppAction::ThreadReplyFinished {
            room_id: "room-a".to_owned(),
            root_event_id: "$root".to_owned(),
            transaction_id: "txn-thread".to_owned(),
        },
    );

    let composer = open_thread_composer(&state);
    assert_eq!(composer.pending_transaction_id, None);
    assert_eq!(composer.pending_send_kind, None);
    assert_eq!(
        effects,
        vec![AppEffect::EmitUiEvent(UiEvent::ThreadChanged)]
    );
}

#[test]
fn thread_reply_failed_clears_matching_pending_and_records_recoverable_error() {
    let mut state = open_thread_state("room-a", "$root");
    reduce(
        &mut state,
        AppAction::ThreadReplySubmitted {
            room_id: "room-a".to_owned(),
            root_event_id: "$root".to_owned(),
            transaction_id: "txn-thread".to_owned(),
            body: "thread reply".to_owned(),
        },
    );

    assert_eq!(
        reduce(
            &mut state,
            AppAction::ThreadReplyFailed {
                room_id: "room-a".to_owned(),
                root_event_id: "$root".to_owned(),
                transaction_id: "txn-other".to_owned(),
                message: "send failed".to_owned(),
            },
        ),
        Vec::new()
    );
    assert_eq!(
        open_thread_composer(&state)
            .pending_transaction_id
            .as_deref(),
        Some("txn-thread")
    );

    let effects = reduce(
        &mut state,
        AppAction::ThreadReplyFailed {
            room_id: "room-a".to_owned(),
            root_event_id: "$root".to_owned(),
            transaction_id: "txn-thread".to_owned(),
            message: "send failed".to_owned(),
        },
    );

    let composer = open_thread_composer(&state);
    assert_eq!(composer.pending_transaction_id, None);
    assert_eq!(composer.pending_send_kind, None);
    assert_eq!(state.errors.len(), 1);
    assert_eq!(state.errors[0].code, "send_text_failed");
    assert_eq!(state.errors[0].message, "send failed");
    assert!(state.errors[0].recoverable);
    assert_eq!(
        effects,
        vec![
            AppEffect::EmitUiEvent(UiEvent::ThreadChanged),
            AppEffect::EmitUiEvent(UiEvent::ErrorChanged),
        ]
    );
}

#[test]
fn send_text_failed_clears_matching_active_transaction_and_records_error() {
    let mut state = selected_room_state("room-a");
    reduce(
        &mut state,
        AppAction::SendTextSubmitted {
            room_id: "room-a".to_owned(),
            transaction_id: "txn1".to_owned(),
            body: "hello".to_owned(),
        },
    );

    let effects = reduce(
        &mut state,
        AppAction::SendTextFailed {
            room_id: "room-b".to_owned(),
            transaction_id: "txn1".to_owned(),
            message: "Matrix send failed".to_owned(),
        },
    );
    assert_eq!(effects, Vec::new());
    assert_eq!(
        state.timeline.composer.pending_transaction_id.as_deref(),
        Some("txn1")
    );

    let effects = reduce(
        &mut state,
        AppAction::SendTextFailed {
            room_id: "room-a".to_owned(),
            transaction_id: "txn2".to_owned(),
            message: "Matrix send failed".to_owned(),
        },
    );
    assert_eq!(effects, Vec::new());
    assert_eq!(
        state.timeline.composer.pending_transaction_id.as_deref(),
        Some("txn1")
    );

    let effects = reduce(
        &mut state,
        AppAction::SendTextFailed {
            room_id: "room-a".to_owned(),
            transaction_id: "txn1".to_owned(),
            message: "Matrix send failed".to_owned(),
        },
    );

    assert_eq!(state.timeline.composer.pending_transaction_id, None);
    assert_eq!(state.errors.len(), 1);
    assert_eq!(state.errors[0].code, "send_text_failed");
    assert_eq!(state.errors[0].message, "Matrix send failed");
    assert_eq!(
        effects,
        vec![
            AppEffect::EmitUiEvent(UiEvent::TimelineChanged {
                room_id: "room-a".to_owned(),
            }),
            AppEffect::EmitUiEvent(UiEvent::ErrorChanged),
        ]
    );
}

#[test]
fn open_thread_only_affects_active_timeline_room() {
    let mut state = selected_room_state("room-a");
    let previous_state = state.clone();

    let effects = reduce(
        &mut state,
        AppAction::OpenThread {
            room_id: "room-b".to_owned(),
            root_event_id: "$root".to_owned(),
            intent: ThreadOpenIntent::ExistingThread,
        },
    );

    assert_eq!(effects, Vec::new());
    assert_eq!(state, previous_state);
}

#[test]
fn thread_subscription_success_must_match_current_opening_thread() {
    let mut state = selected_room_state("room-a");
    reduce(
        &mut state,
        AppAction::OpenThread {
            room_id: "room-a".to_owned(),
            root_event_id: "$root".to_owned(),
            intent: ThreadOpenIntent::ExistingThread,
        },
    );

    let opening_state = state.clone();
    assert_eq!(
        reduce(
            &mut state,
            AppAction::ThreadSubscribed {
                room_id: "room-a".to_owned(),
                root_event_id: "$other".to_owned(),
            },
        ),
        Vec::new()
    );
    assert_eq!(
        reduce(
            &mut state,
            AppAction::ThreadSubscribed {
                room_id: "room-b".to_owned(),
                root_event_id: "$root".to_owned(),
            },
        ),
        Vec::new()
    );
    assert_eq!(state, opening_state);
}

#[test]
fn thread_subscription_failure_moves_matching_opening_thread_to_failed() {
    let mut state = selected_room_state("room-a");
    reduce(
        &mut state,
        AppAction::OpenThread {
            room_id: "room-a".to_owned(),
            root_event_id: "$root".to_owned(),
            intent: ThreadOpenIntent::ExistingThread,
        },
    );

    let effects = reduce(
        &mut state,
        AppAction::ThreadSubscriptionFailed {
            room_id: "room-a".to_owned(),
            root_event_id: "$root".to_owned(),
            message: "fixture-access-token rejected synthetic-thread".to_owned(),
            failure_kind: OperationFailureKind::Forbidden,
        },
    );

    // #1473: the pane stays visible in a terminal Failed state instead of
    // silently closing, so the renderer can explain the failure.
    assert_eq!(
        state.thread,
        ThreadPaneState::Failed {
            room_id: "room-a".to_owned(),
            root_event_id: "$root".to_owned(),
            intent: ThreadOpenIntent::ExistingThread,
            failure_kind: OperationFailureKind::Forbidden,
        }
    );
    assert_eq!(state.thread_attention, ThreadAttentionState::Closed);
    assert_eq!(state.errors.len(), 1);
    assert_eq!(state.errors[0].code, "thread_subscription_failed");
    assert_eq!(state.errors[0].message, "Matrix thread subscription failed");
    let formatted_errors = format!("{:?}", state.errors);
    assert!(!formatted_errors.contains("fixture-access-token"));
    assert!(!formatted_errors.contains("synthetic-thread"));
    assert_eq!(
        effects,
        vec![
            AppEffect::EmitUiEvent(UiEvent::ThreadChanged),
            AppEffect::EmitUiEvent(UiEvent::ErrorChanged),
        ]
    );
}

#[test]
fn stale_thread_subscription_failure_is_ignored() {
    let mut state = selected_room_state("room-a");
    reduce(
        &mut state,
        AppAction::OpenThread {
            room_id: "room-a".to_owned(),
            root_event_id: "$root".to_owned(),
            intent: ThreadOpenIntent::ExistingThread,
        },
    );
    let opening_state = state.clone();

    assert_eq!(
        reduce(
            &mut state,
            AppAction::ThreadSubscriptionFailed {
                room_id: "room-a".to_owned(),
                root_event_id: "$other".to_owned(),
                message: "late failure".to_owned(),
                failure_kind: OperationFailureKind::Network,
            },
        ),
        Vec::new()
    );
    assert_eq!(state, opening_state);
}

fn failed_thread_state(failure_kind: OperationFailureKind) -> AppState {
    let mut state = selected_room_state("room-a");
    reduce(
        &mut state,
        AppAction::OpenThread {
            room_id: "room-a".to_owned(),
            root_event_id: "$root".to_owned(),
            intent: ThreadOpenIntent::ExistingThread,
        },
    );
    reduce(
        &mut state,
        AppAction::ThreadSubscriptionFailed {
            room_id: "room-a".to_owned(),
            root_event_id: "$root".to_owned(),
            message: "failed".to_owned(),
            failure_kind,
        },
    );
    assert!(matches!(state.thread, ThreadPaneState::Failed { .. }));
    state
}

#[test]
fn failed_thread_ignores_late_subscription_outcomes() {
    let mut state = failed_thread_state(OperationFailureKind::NotFound);
    let failed = state.clone();

    for action in [
        AppAction::ThreadSubscribed {
            room_id: "room-a".to_owned(),
            root_event_id: "$root".to_owned(),
        },
        AppAction::ThreadSubscriptionFailed {
            room_id: "room-a".to_owned(),
            root_event_id: "$root".to_owned(),
            message: "failed again".to_owned(),
            failure_kind: OperationFailureKind::Network,
        },
        AppAction::ThreadActivityObserved {
            room_id: "room-a".to_owned(),
            root_event_id: "$root".to_owned(),
        },
    ] {
        assert_eq!(reduce(&mut state, action), Vec::new());
        assert_eq!(state, failed);
    }
}

#[test]
fn failed_thread_retry_reopens_with_the_same_intent() {
    let mut state = failed_thread_state(OperationFailureKind::Network);

    let effects = reduce(
        &mut state,
        AppAction::OpenThread {
            room_id: "room-a".to_owned(),
            root_event_id: "$root".to_owned(),
            intent: ThreadOpenIntent::ExistingThread,
        },
    );

    assert_eq!(
        state.thread,
        ThreadPaneState::Opening {
            room_id: "room-a".to_owned(),
            root_event_id: "$root".to_owned(),
            intent: ThreadOpenIntent::ExistingThread,
        }
    );
    assert!(effects.contains(&AppEffect::OpenThreadTimeline {
        room_id: "room-a".to_owned(),
        root_event_id: "$root".to_owned(),
        intent: ThreadOpenIntent::ExistingThread,
    }));
}

#[test]
fn failed_thread_closes_on_close_thread() {
    let mut state = failed_thread_state(OperationFailureKind::Forbidden);

    let effects = reduce(&mut state, AppAction::CloseThread);

    assert_eq!(state.thread, ThreadPaneState::Closed);
    assert_eq!(
        effects,
        vec![AppEffect::EmitUiEvent(UiEvent::ThreadChanged)]
    );
}

#[test]
fn close_thread_only_notifies_when_thread_was_active() {
    let mut state = selected_room_state("room-a");

    assert_eq!(reduce(&mut state, AppAction::CloseThread), Vec::new());
    assert_eq!(state.thread, ThreadPaneState::Closed);

    reduce(
        &mut state,
        AppAction::OpenThread {
            room_id: "room-a".to_owned(),
            root_event_id: "$root".to_owned(),
            intent: ThreadOpenIntent::ExistingThread,
        },
    );

    let effects = reduce(&mut state, AppAction::CloseThread);

    assert_eq!(state.thread, ThreadPaneState::Closed);
    assert_eq!(
        effects,
        vec![AppEffect::EmitUiEvent(UiEvent::ThreadChanged)]
    );
}

#[test]
fn timeline_and_thread_actions_are_ignored_without_ready_session() {
    let state = AppState {
        session: SessionState::SignedOut,
        navigation: NavigationState {
            active_space_id: None,
            active_room_id: Some("room-a".to_owned()),
            ..Default::default()
        },
        rooms: vec![room("room-a")].into(),
        timeline: TimelinePaneState {
            room_id: Some("room-a".to_owned()),
            is_subscribed: false,
            is_paginating_backwards: false,
            composer: ComposerState {
                accepted_submission_ids: Default::default(),
                pending_submission_id: None,
                pending_transaction_id: Some("txn1".to_owned()),
                pending_send_kind: None,
                draft_revision: 0.into(),
                last_accepted_clear_revision: 0.into(),
                draft: "draft".to_owned(),
                document: "draft".into(),
                mode: Default::default(),
                assistant_draft: None,
            },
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
        thread: ThreadPaneState::Opening {
            room_id: "room-a".to_owned(),
            root_event_id: "$root".to_owned(),
            intent: ThreadOpenIntent::ExistingThread,
        },
        ..AppState::default()
    };

    let actions = vec![
        AppAction::TimelineSubscribed {
            room_id: "room-a".to_owned(),
        },
        AppAction::TimelineSubscriptionFailed {
            room_id: "room-a".to_owned(),
            message: "failed".to_owned(),
        },
        AppAction::ComposerDraftChanged {
            room_id: "room-a".to_owned(),
            document: "changed".into(),
        },
        AppAction::SendTextSubmitted {
            room_id: "room-a".to_owned(),
            transaction_id: "txn2".to_owned(),
            body: "changed".to_owned(),
        },
        AppAction::SendTextFinished {
            room_id: "room-a".to_owned(),
            transaction_id: "txn1".to_owned(),
        },
        AppAction::SendTextFailed {
            room_id: "room-a".to_owned(),
            transaction_id: "txn1".to_owned(),
            message: "Matrix send failed".to_owned(),
        },
        AppAction::OpenThread {
            room_id: "room-a".to_owned(),
            root_event_id: "$other".to_owned(),
            intent: ThreadOpenIntent::ExistingThread,
        },
        AppAction::ThreadSubscribed {
            room_id: "room-a".to_owned(),
            root_event_id: "$root".to_owned(),
        },
        AppAction::ThreadSubscriptionFailed {
            room_id: "room-a".to_owned(),
            root_event_id: "$root".to_owned(),
            message: "failed".to_owned(),
            failure_kind: OperationFailureKind::Network,
        },
        AppAction::CloseThread,
    ];

    for action in actions {
        let mut state_for_action = state.clone();

        assert_eq!(reduce(&mut state_for_action, action), Vec::new());
        assert_eq!(state_for_action, state);
    }
}

#[test]
fn send_text_finished_clears_reply_mode_for_matching_reply_send() {
    let mut state = selected_room_state("room-a");
    state.timeline.composer.mode = ComposerMode::Reply {
        in_reply_to_event_id: "$root:example.invalid".to_owned(),
    };

    reduce(
        &mut state,
        AppAction::SendTextSubmitted {
            room_id: "room-a".to_owned(),
            transaction_id: "txn-reply".to_owned(),
            body: "reply body".to_owned(),
        },
    );

    reduce(
        &mut state,
        AppAction::SendTextFinished {
            room_id: "room-a".to_owned(),
            transaction_id: "txn-reply".to_owned(),
        },
    );

    assert_eq!(state.timeline.composer.pending_transaction_id, None);
    assert_eq!(state.timeline.composer.mode, ComposerMode::Plain);
}

#[test]
fn plain_send_completion_preserves_reply_selected_after_submission() {
    let mut state = selected_room_state("room-a");

    reduce(
        &mut state,
        AppAction::SendTextSubmitted {
            room_id: "room-a".to_owned(),
            transaction_id: "txn-plain".to_owned(),
            body: "plain body".to_owned(),
        },
    );

    reduce(
        &mut state,
        AppAction::ComposerReplyTargetSelected {
            room_id: "room-a".to_owned(),
            event_id: "$new-reply:example.invalid".to_owned(),
        },
    );

    reduce(
        &mut state,
        AppAction::SendTextFinished {
            room_id: "room-a".to_owned(),
            transaction_id: "txn-plain".to_owned(),
        },
    );

    assert_eq!(state.timeline.composer.pending_transaction_id, None);
    assert_eq!(
        state.timeline.composer.mode,
        ComposerMode::Reply {
            in_reply_to_event_id: "$new-reply:example.invalid".to_owned()
        }
    );
}

#[test]
fn reply_send_completion_preserves_newer_reply_target() {
    let mut state = selected_room_state("room-a");
    state.timeline.composer.mode = ComposerMode::Reply {
        in_reply_to_event_id: "$old-root:example.invalid".to_owned(),
    };

    reduce(
        &mut state,
        AppAction::SendTextSubmitted {
            room_id: "room-a".to_owned(),
            transaction_id: "txn-reply".to_owned(),
            body: "reply body".to_owned(),
        },
    );

    reduce(
        &mut state,
        AppAction::ComposerReplyTargetSelected {
            room_id: "room-a".to_owned(),
            event_id: "$new-root:example.invalid".to_owned(),
        },
    );

    reduce(
        &mut state,
        AppAction::SendTextFinished {
            room_id: "room-a".to_owned(),
            transaction_id: "txn-reply".to_owned(),
        },
    );

    assert_eq!(state.timeline.composer.pending_transaction_id, None);
    assert_eq!(
        state.timeline.composer.mode,
        ComposerMode::Reply {
            in_reply_to_event_id: "$new-root:example.invalid".to_owned()
        }
    );
}

#[test]
fn send_text_failed_preserves_reply_mode_for_retry() {
    let mut state = selected_room_state("room-a");
    state.timeline.composer.mode = ComposerMode::Reply {
        in_reply_to_event_id: "$root:example.invalid".to_owned(),
    };

    reduce(
        &mut state,
        AppAction::SendTextSubmitted {
            room_id: "room-a".to_owned(),
            transaction_id: "txn-reply".to_owned(),
            body: "reply body".to_owned(),
        },
    );

    reduce(
        &mut state,
        AppAction::SendTextFailed {
            room_id: "room-a".to_owned(),
            transaction_id: "txn-reply".to_owned(),
            message: "send failed".to_owned(),
        },
    );

    assert_eq!(state.timeline.composer.pending_transaction_id, None);
    assert_eq!(
        state.timeline.composer.mode,
        ComposerMode::Reply {
            in_reply_to_event_id: "$root:example.invalid".to_owned()
        }
    );
}

fn thread_item(root_event_id: &str, root_ts: u64, latest_ts: Option<u64>) -> ThreadsListItem {
    ThreadsListItem {
        root_preview_formulas: Vec::new(),
        latest_preview_formulas: Vec::new(),
        room_id: "room-a".to_owned(),
        root_event_id: root_event_id.to_owned(),
        root_sender: "@sender:example.invalid".to_owned(),
        root_sender_label: None,
        root_body_preview: None,
        root_timestamp_ms: Some(root_ts),
        latest_event_id: latest_ts.map(|_| "$latest".to_owned()),
        latest_sender: None,
        latest_sender_label: None,
        latest_body_preview: None,
        latest_timestamp_ms: latest_ts,
        reply_count: 0,
        unread_count: 0,
    }
}

#[test]
fn threads_list_display_order_follows_setting() {
    let mut state = AppState {
        session: SessionState::Ready(session_info()),
        rooms: vec![room("room-a")].into(),
        ..AppState::default()
    };
    reduce(
        &mut state,
        AppAction::SelectRoom {
            room_id: "room-a".to_owned(),
        },
    );
    reduce(
        &mut state,
        AppAction::OpenThreadsList {
            request_id: 1,
            room_id: "room-a".to_owned(),
        },
    );

    reduce(
        &mut state,
        AppAction::ThreadsListOpened {
            request_id: 1,
            room_id: "room-a".to_owned(),
            items: vec![
                thread_item("$root-old", 1000, Some(1500)),
                thread_item("$root-new", 2000, Some(2500)),
            ],
            end_reached: true,
        },
    );

    let ids = |state: &AppState| {
        state
            .threads_list
            .items()
            .iter()
            .map(|item| item.root_event_id.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        ids(&state),
        vec!["$root-new".to_owned(), "$root-old".to_owned()]
    );

    reduce(
        &mut state,
        AppAction::SettingsUpdateRequested {
            request_id: 2,
            patch: koushi_state::SettingsPatch {
                thread_list_order: Some(ThreadListOrder::RootChronology),
                ..koushi_state::SettingsPatch::default()
            },
        },
    );
    reduce(
        &mut state,
        AppAction::ThreadsListUpdated {
            request_id: 1,
            room_id: "room-a".to_owned(),
            items: vec![
                thread_item("$root-old", 1000, Some(1500)),
                thread_item("$root-new", 2000, Some(2500)),
            ],
            is_paginating: false,
            end_reached: true,
        },
    );
    assert_eq!(
        ids(&state),
        vec!["$root-old".to_owned(), "$root-new".to_owned()]
    );
}

fn thread_target(room_id: &str, root_event_id: &str) -> ComposerSubmissionTarget {
    ComposerSubmissionTarget::Thread {
        room_id: room_id.to_owned(),
        root_event_id: root_event_id.to_owned(),
    }
}

fn select_thread_reply_target(state: &mut AppState, root_event_id: &str, event_id: &str) {
    reduce(
        state,
        AppAction::ThreadComposerReplyTargetSelected {
            room_id: "room-a".to_owned(),
            root_event_id: root_event_id.to_owned(),
            event_id: event_id.to_owned(),
        },
    );
}

fn accept_thread_submission(state: &mut AppState, submission_id: &str, transaction_id: &str) {
    reduce(
        state,
        AppAction::ThreadComposerDraftChangedAtRevision {
            room_id: "room-a".to_owned(),
            root_event_id: "$root".to_owned(),
            document: "answer".into(),
            revision: 1.into(),
        },
    );
    reduce(
        state,
        AppAction::ThreadSubmissionAcceptedAtRevision {
            submission_id: SubmissionId::new(submission_id),
            room_id: "room-a".to_owned(),
            root_event_id: "$root".to_owned(),
            transaction_id: transaction_id.to_owned(),
            body: "answer".to_owned(),
            draft_revision: 1.into(),
        },
    );
}

fn reply_mode(event_id: &str) -> ComposerMode {
    ComposerMode::Reply {
        in_reply_to_event_id: event_id.to_owned(),
    }
}

#[test]
fn thread_reply_target_applies_only_to_the_matching_open_thread() {
    let mut state = open_thread_state("room-a", "$root");

    let effects = reduce(
        &mut state,
        AppAction::ThreadComposerReplyTargetSelected {
            room_id: "room-a".to_owned(),
            root_event_id: "$root".to_owned(),
            event_id: "$earlier".to_owned(),
        },
    );
    assert_eq!(
        effects,
        vec![AppEffect::EmitUiEvent(UiEvent::ThreadChanged)]
    );
    assert_eq!(open_thread_composer(&state).mode, reply_mode("$earlier"));
    assert_eq!(state.timeline.composer.mode, ComposerMode::Plain);

    // Re-selecting retargets.
    select_thread_reply_target(&mut state, "$root", "$later");
    assert_eq!(open_thread_composer(&state).mode, reply_mode("$later"));

    // Stale room/root signals are ignored.
    for (room_id, root_event_id) in [("room-b", "$root"), ("room-a", "$other-root")] {
        let effects = reduce(
            &mut state,
            AppAction::ThreadComposerReplyTargetSelected {
                room_id: room_id.to_owned(),
                root_event_id: root_event_id.to_owned(),
                event_id: "$stale".to_owned(),
            },
        );
        assert!(effects.is_empty());
        let effects = reduce(
            &mut state,
            AppAction::ThreadComposerReplyCancelled {
                room_id: room_id.to_owned(),
                root_event_id: root_event_id.to_owned(),
            },
        );
        assert!(effects.is_empty());
    }
    assert_eq!(open_thread_composer(&state).mode, reply_mode("$later"));

    let effects = reduce(
        &mut state,
        AppAction::ThreadComposerReplyCancelled {
            room_id: "room-a".to_owned(),
            root_event_id: "$root".to_owned(),
        },
    );
    assert_eq!(
        effects,
        vec![AppEffect::EmitUiEvent(UiEvent::ThreadChanged)]
    );
    assert_eq!(open_thread_composer(&state).mode, ComposerMode::Plain);
    // Cancelling while already Plain is a no-op.
    let effects = reduce(
        &mut state,
        AppAction::ThreadComposerReplyCancelled {
            room_id: "room-a".to_owned(),
            root_event_id: "$root".to_owned(),
        },
    );
    assert!(effects.is_empty());
}

#[test]
fn thread_reply_target_is_ignored_without_an_open_thread() {
    let mut state = selected_room_state("room-a");
    let effects = reduce(
        &mut state,
        AppAction::ThreadComposerReplyTargetSelected {
            room_id: "room-a".to_owned(),
            root_event_id: "$root".to_owned(),
            event_id: "$earlier".to_owned(),
        },
    );
    assert!(effects.is_empty());
    assert_eq!(state.thread, ThreadPaneState::Closed);
    assert_eq!(state.timeline.composer.mode, ComposerMode::Plain);
}

#[test]
fn thread_reply_mode_clears_on_thread_switch_and_close() {
    let mut state = open_thread_state("room-a", "$root");
    select_thread_reply_target(&mut state, "$root", "$earlier");

    reduce(
        &mut state,
        AppAction::OpenThread {
            room_id: "room-a".to_owned(),
            root_event_id: "$other-root".to_owned(),
            intent: ThreadOpenIntent::ExistingThread,
        },
    );
    reduce(
        &mut state,
        AppAction::ThreadSubscribed {
            room_id: "room-a".to_owned(),
            root_event_id: "$other-root".to_owned(),
        },
    );
    assert_eq!(open_thread_composer(&state).mode, ComposerMode::Plain);

    // Returning to the first thread does not resurrect its reply target.
    reduce(
        &mut state,
        AppAction::OpenThread {
            room_id: "room-a".to_owned(),
            root_event_id: "$root".to_owned(),
            intent: ThreadOpenIntent::ExistingThread,
        },
    );
    reduce(
        &mut state,
        AppAction::ThreadSubscribed {
            room_id: "room-a".to_owned(),
            root_event_id: "$root".to_owned(),
        },
    );
    assert_eq!(open_thread_composer(&state).mode, ComposerMode::Plain);

    select_thread_reply_target(&mut state, "$root", "$earlier");
    reduce(&mut state, AppAction::CloseThread);
    assert_eq!(state.thread, ThreadPaneState::Closed);
}

#[test]
fn thread_reply_submission_captures_target_and_durable_enqueue_returns_to_plain() {
    let mut state = open_thread_state("room-a", "$root");
    select_thread_reply_target(&mut state, "$root", "$earlier");
    accept_thread_submission(&mut state, "sub-reply", "txn-reply");

    let composer = open_thread_composer(&state);
    assert_eq!(
        composer.pending_send_kind,
        Some(PendingComposerSendKind::Reply {
            in_reply_to_event_id: "$earlier".to_owned(),
        })
    );
    // Acceptance alone keeps reply mode; the durable enqueue settles it.
    assert_eq!(composer.mode, reply_mode("$earlier"));

    reduce(
        &mut state,
        AppAction::ComposerSubmissionQueued {
            submission_id: SubmissionId::new("sub-reply"),
            transaction_id: "txn-reply".to_owned(),
            target: thread_target("room-a", "$root"),
            draft_revision: 1.into(),
        },
    );
    let composer = open_thread_composer(&state);
    assert_eq!(composer.mode, ComposerMode::Plain);
    assert_eq!(composer.pending_send_kind, None);
    assert_eq!(state.timeline.composer.mode, ComposerMode::Plain);
}

#[test]
fn plain_thread_submission_records_plain_kind_and_keeps_a_later_reply_target() {
    let mut state = open_thread_state("room-a", "$root");
    accept_thread_submission(&mut state, "sub-plain", "txn-plain");
    assert_eq!(
        open_thread_composer(&state).pending_send_kind,
        Some(PendingComposerSendKind::Plain)
    );

    // A reply target chosen while the plain send is pending survives it, even
    // when the target is the root itself.
    select_thread_reply_target(&mut state, "$root", "$root");
    reduce(
        &mut state,
        AppAction::ComposerSubmissionQueued {
            submission_id: SubmissionId::new("sub-plain"),
            transaction_id: "txn-plain".to_owned(),
            target: thread_target("room-a", "$root"),
            draft_revision: 1.into(),
        },
    );
    assert_eq!(open_thread_composer(&state).mode, reply_mode("$root"));
}

#[test]
fn thread_reply_completion_keeps_a_newer_target_and_failure_keeps_reply_mode() {
    let mut state = open_thread_state("room-a", "$root");
    select_thread_reply_target(&mut state, "$root", "$earlier");
    accept_thread_submission(&mut state, "sub-reply", "txn-reply");
    select_thread_reply_target(&mut state, "$root", "$newer");
    reduce(
        &mut state,
        AppAction::ComposerSubmissionQueued {
            submission_id: SubmissionId::new("sub-reply"),
            transaction_id: "txn-reply".to_owned(),
            target: thread_target("room-a", "$root"),
            draft_revision: 1.into(),
        },
    );
    assert_eq!(open_thread_composer(&state).mode, reply_mode("$newer"));

    let mut failed = open_thread_state("room-a", "$root");
    select_thread_reply_target(&mut failed, "$root", "$earlier");
    accept_thread_submission(&mut failed, "sub-fail", "txn-fail");
    let effects = reduce(
        &mut failed,
        AppAction::ComposerSubmissionSettled {
            submission_id: SubmissionId::new("sub-fail"),
            transaction_id: "txn-fail".to_owned(),
            target: thread_target("room-a", "$root"),
            outcome: ComposerSubmissionTerminalOutcome::Failed {
                message: "send failed".to_owned(),
            },
        },
    );
    assert!(effects.contains(&AppEffect::EmitUiEvent(UiEvent::ErrorChanged)));
    let composer = open_thread_composer(&failed);
    assert_eq!(composer.mode, reply_mode("$earlier"));
    assert_eq!(composer.pending_transaction_id, None);
}

#[test]
fn legacy_thread_reply_submitted_captures_the_reply_target() {
    let mut state = open_thread_state("room-a", "$root");
    select_thread_reply_target(&mut state, "$root", "$earlier");
    set_open_thread_draft(&mut state, "answer");
    reduce(
        &mut state,
        AppAction::ThreadReplySubmitted {
            room_id: "room-a".to_owned(),
            root_event_id: "$root".to_owned(),
            transaction_id: "txn-legacy".to_owned(),
            body: "answer".to_owned(),
        },
    );
    assert_eq!(
        open_thread_composer(&state).pending_send_kind,
        Some(PendingComposerSendKind::Reply {
            in_reply_to_event_id: "$earlier".to_owned(),
        })
    );
}

#[test]
fn thread_reply_target_is_ignored_while_the_thread_is_opening() {
    let mut state = selected_room_state("room-a");
    reduce(
        &mut state,
        AppAction::OpenThread {
            room_id: "room-a".to_owned(),
            root_event_id: "$root".to_owned(),
            intent: ThreadOpenIntent::ExistingThread,
        },
    );
    assert!(matches!(state.thread, ThreadPaneState::Opening { .. }));
    let effects = reduce(
        &mut state,
        AppAction::ThreadComposerReplyTargetSelected {
            room_id: "room-a".to_owned(),
            root_event_id: "$root".to_owned(),
            event_id: "$earlier".to_owned(),
        },
    );
    assert!(effects.is_empty());
    reduce(
        &mut state,
        AppAction::ThreadSubscribed {
            room_id: "room-a".to_owned(),
            root_event_id: "$root".to_owned(),
        },
    );
    assert_eq!(open_thread_composer(&state).mode, ComposerMode::Plain);
}

#[test]
fn display_release_is_room_guarded_and_preserves_explicit_downloads() {
    use koushi_state::TimelineMediaDownloadState as Download;
    let mut state = AppState {
        session: SessionState::Ready(session_info()),
        ..Default::default()
    };
    let room = "!display:example.invalid";
    state.timeline.room_id = Some(room.into());
    let ready = Download::Ready {
        source_ref: "synthetic-ref".into(),
        width: None,
        height: None,
        mime_type: None,
    };
    state
        .timeline
        .media_downloads
        .insert("$file".into(), ready.clone());
    let replace = |room_id: &str, entries| AppAction::DisplayMediaReplaced {
        room_id: room_id.into(),
        entries,
    };
    reduce(
        &mut state,
        replace(room, [("$file:1".into(), ready)].into()),
    );
    assert_eq!(state.timeline.display_media.len(), 1);
    reduce(
        &mut state,
        replace("!other:example.invalid", Default::default()),
    );
    assert_eq!(state.timeline.display_media.len(), 1);
    reduce(&mut state, replace(room, Default::default()));
    assert!(state.timeline.display_media.is_empty());
    assert_eq!(state.timeline.media_downloads.len(), 1);
}
