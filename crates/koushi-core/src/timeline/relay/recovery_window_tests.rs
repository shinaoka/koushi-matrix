use super::*;
use crate::timeline::test_support::{room_key, send_row, timeline_item};

#[tokio::test]
async fn authoritative_recovery_preserves_historical_window_anchor() {
    let key = room_key();
    let gate = Arc::new(TimelineActorGenerationGate::default());
    let actor_generation = gate.activate_after_quiescence(&key).await.generation;
    let (events, mut receiver) = tokio::sync::broadcast::channel(16);
    let service = Arc::new(Mutex::new(ThreadRootProjectionService::default()));
    let mut canonical = (0..1000)
        .map(|index| {
            timeline_item(
                &format!("$recovery{index}:example.invalid"),
                Some("synthetic"),
                "@member:example.invalid",
                false,
            )
        })
        .collect::<Vec<_>>();
    let mut display = DisplayProjectionState::from_canonical_window(&canonical, 100..340);
    let expected = canonical[300].id.clone();
    let snapshot = canonical.clone();
    assert!(commit_authoritative_recovery_window(
        &mut canonical,
        &mut display,
        &HashMap::new(),
        (None, None),
        &events,
        &service,
        &TimelineViewportObservation {
            first_visible_event_id: Some("$recovery300:example.invalid".into()),
            last_visible_event_id: Some("$recovery310:example.invalid".into()),
            ..Default::default()
        },
        &gate,
        &key,
        actor_generation,
        TimelineGeneration(2),
        TimelineResyncReason::QueueOverflow,
        snapshot,
        || {},
    ));
    assert!(
        display
            .display_items()
            .iter()
            .any(|item| item.id == expected),
        "recovery must retain the historical reader anchor when its identity survives"
    );
    assert!(display.display_items().len() <= 240);
    assert_eq!(
        display.display_items().first().unwrap().id,
        canonical[100].id
    );
    assert_eq!(
        display.display_items().last().unwrap().id,
        canonical[339].id
    );
    let mut initial_seen = false;
    while let Ok(event) = receiver.try_recv() {
        if let CoreEvent::Timeline(TimelineEvent::InitialItems { items, .. }) = event {
            assert!(items.iter().any(|item| item.id == expected));
            initial_seen = true;
        }
    }
    assert!(initial_seen);
}

/// #1846: a replacement snapshot (overflow recovery, SDK or Core reset) rebuilds
/// the window from rows that carry only the SDK's report. The rendered send
/// state is derived from the room's table at publish time, so the resolved
/// `not_sent` head survives and its successor joins as blocked.
#[tokio::test]
async fn reset_recovery_rederives_not_sent_instead_of_copying_the_snapshot() {
    use koushi_protocol::event::TimelineSendFailureReason;
    let recoverable = koushi_protocol::event::TimelineSendState::NotSent {
        reason: TimelineSendFailureReason::Recoverable,
    };
    let key = room_key();
    let gate = Arc::new(TimelineActorGenerationGate::default());
    let actor_generation = gate.activate_after_quiescence(&key).await.generation;
    let (events, mut receiver) = tokio::sync::broadcast::channel(16);
    let service = Arc::new(Mutex::new(ThreadRootProjectionService::default()));
    let snapshot = vec![
        send_row("t1", Some(recoverable.clone())),
        send_row(
            "t2",
            Some(koushi_protocol::event::TimelineSendState::Sending),
        ),
    ];
    let send_statuses = HashMap::from([
        ("t1".to_owned(), recoverable.clone()),
        (
            "t2".to_owned(),
            koushi_protocol::event::TimelineSendState::Sending,
        ),
    ]);
    let mut canonical = Vec::new();
    let mut display = DisplayProjectionState::default();

    assert!(commit_authoritative_recovery_window(
        &mut canonical,
        &mut display,
        &send_statuses,
        (None, None),
        &events,
        &service,
        &TimelineViewportObservation {
            at_bottom: true,
            ..Default::default()
        },
        &gate,
        &key,
        actor_generation,
        TimelineGeneration(2),
        TimelineResyncReason::QueueOverflow,
        snapshot,
        || {},
    ));

    use koushi_protocol::event::TimelineItemId;
    let send_state = |items: &[TimelineItem], transaction_id: &str| {
        items
            .iter()
            .find(|item| {
                matches!(
                    &item.id,
                    TimelineItemId::Transaction { transaction_id: id } if id == transaction_id
                )
            })
            .and_then(|item| item.send_state.clone())
    };
    assert_eq!(
        send_state(display.display_items(), "t1"),
        Some(recoverable.clone())
    );
    assert_eq!(
        send_state(display.display_items(), "t2"),
        Some(recoverable.clone())
    );

    let mut initial_items = None;
    while let Ok(event) = receiver.try_recv() {
        if let CoreEvent::Timeline(TimelineEvent::InitialItems { items, .. }) = event {
            initial_items = Some(items);
        }
    }
    let initial_items = initial_items.expect("recovery publishes InitialItems");
    assert_eq!(send_state(&initial_items, "t1"), Some(recoverable.clone()));
    assert_eq!(
        send_state(&initial_items, "t2"),
        Some(recoverable),
        "the published window carries the derived state, not the snapshot copy"
    );
}

/// Regression for #1637 (tuwunel run 48749848724) and #1516 (synapse run 48674985421):
/// `relay.rs::report_history_decryption` must not emit `unresolved=false` on a gapped
/// live edge (or before gap inspection proves `Complete`), because doing so prematurely
/// closes the recovery window (`p.unresolved = false`) and lets a subsequent UTD arrival
/// re-open it and fire an automatic admin-only `recovery_window` request.
#[tokio::test]
async fn gapped_live_edge_does_not_emit_unresolved_false_before_gap_inspection_proves_completeness()
{
    use crate::link_preview::LinkPreviewContext;
    use crate::room::RoomMessage;
    use crate::timeline::actor::TimelineActorMessage;
    use crate::timeline::test_support::{fake_rid, live_tail_test_manager};
    use koushi_protocol::ids::{AccountKey, TimelineKey};
    use koushi_state::{AppAction, SessionInfo, TimelineContinuityInspection};
    use matrix_sdk::{
        ruma::{event_id, room_id, user_id},
        test_utils::mocks::MatrixMockServer,
    };
    use matrix_sdk_test::{JoinedRoomBuilder, event_factory::EventFactory};

    let server = MatrixMockServer::new().await;
    let client = server.client_builder().build().await;
    let room_id = room_id!("!history-live-edge:example.invalid");
    let alice = user_id!("@alice:example.invalid");
    let factory = EventFactory::new().room(room_id);
    let live_edge = factory
        .text_msg("Synthetic live-edge event after join")
        .sender(alice)
        .event_id(event_id!("$live-edge:example.invalid"));
    let room = server.sync_joined_room(&client, room_id).await;
    // Live-edge slice with a prev_batch gap hiding older encrypted history behind it.
    server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(room_id)
                .set_timeline_prev_batch("synthetic-gap-token")
                .add_timeline_event(live_edge),
        )
        .await;
    let timeline = Arc::new(
        koushi_timeline_builder(
            &room,
            TimelineFocus::Live {
                hide_threaded_events: true,
            },
        )
        .build()
        .await
        .unwrap(),
    );
    let session = Arc::new(MatrixClientSession::from_client_for_testing(
        client.clone(),
        SessionInfo {
            homeserver: "https://example.invalid".into(),
            user_id: alice.to_string(),
            device_id: "SYNTHETIC".into(),
            authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
        },
    ));
    let key = TimelineKey::room(AccountKey(alice.to_string()), room_id.to_string());
    let mut manager = live_tail_test_manager(Default::default());
    let (action_tx, mut action_rx) = mpsc::channel(64);
    manager.action_tx = action_tx;
    manager.event_tx = broadcast::channel(64).0;
    let generation = manager
        .timeline_actor_generations
        .activate_after_quiescence(&key)
        .await
        .generation;
    let actor = TimelineActor::spawn_unclaimed(
        key,
        timeline,
        session,
        fake_rid(1),
        true,
        manager.action_tx.clone(),
        manager.event_tx.clone(),
        None,
        Default::default(),
        None,
        LinkPreviewContext::default(),
        manager.account_work.clone(),
        manager.thread_root_projection_service.clone(),
        false,
        true,
        manager.timeline_actor_generations.clone(),
        generation,
        None,
        Default::default(),
        manager.terminal_ingress.clone(),
        manager.msg_tx.clone(),
        None,
        Default::default(),
    )
    .await;

    let (room_tx, mut room_rx) = mpsc::channel(16);
    actor
        .send(TimelineActorMessage::BindHistoryRecovery(room_tx))
        .await;
    // Before gap inspection completes, no premature unresolved=false may be emitted.
    let (ack_tx, ack_rx) = tokio::sync::oneshot::channel();
    actor
        .send(TimelineActorMessage::TestInjectDiff {
            diffs: Vec::new(),
            projections: BTreeSet::new(),
            acknowledged: ack_tx,
        })
        .await;
    ack_rx.await.expect("actor barrier before inspection");
    assert!(
        room_rx.try_recv().is_err(),
        "complete room must not emit unresolved=false before gap inspection proves completeness"
    );
    actor
        .send(TimelineActorMessage::InspectTimelineGaps {
            trigger: TimelineGapRepairTrigger::LiveTailSnapshot,
        })
        .await;

    // Wait for initial gap inspection to report the live-edge gap (Gapped or Unknown, never Complete).
    let inspected = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let actions = action_rx.recv().await.expect("actor action stream");
            for action in actions {
                if let AppAction::TimelineContinuityInspected { inspection, .. } = action {
                    return inspection;
                }
            }
        }
    })
    .await
    .expect("initial gap inspection must complete");
    assert_ne!(
        inspected,
        TimelineContinuityInspection::Complete,
        "room with prev_batch gap must not inspect as Complete"
    );

    // Barrier: round-trip an empty diff injection so any pending BindHistoryRecovery or
    // inspection-triggered report has already been delivered to room_rx.
    let (ack_tx, ack_rx) = tokio::sync::oneshot::channel();
    actor
        .send(TimelineActorMessage::TestInjectDiff {
            diffs: Vec::new(),
            projections: BTreeSet::new(),
            acknowledged: ack_tx,
        })
        .await;
    ack_rx.await.expect("actor barrier acknowledged");

    let mut observed = Vec::new();
    while let Ok(message) = room_rx.try_recv() {
        if let RoomMessage::HistoryUndecryptableObserved { unresolved, .. } = message {
            observed.push(unresolved);
        }
    }
    assert!(
        !observed.contains(&false),
        "gapped live edge must not emit unresolved=false before continuity is Complete; observed={observed:?}"
    );
    actor.stop().await;
}

/// Companion check: once gap inspection proves `Complete` with no UTD events,
/// `report_history_decryption` emits `unresolved=false` so the recovery window closes.
#[tokio::test]
async fn complete_room_without_utds_emits_unresolved_false_after_gap_inspection() {
    use crate::link_preview::LinkPreviewContext;
    use crate::room::RoomMessage;
    use crate::timeline::actor::TimelineActorMessage;
    use crate::timeline::test_support::{fake_rid, live_tail_test_manager};
    use koushi_protocol::ids::{AccountKey, TimelineKey};
    use koushi_state::{AppAction, SessionInfo, TimelineContinuityInspection};
    use matrix_sdk::{
        ruma::{event_id, room_id, user_id},
        test_utils::mocks::MatrixMockServer,
    };
    use matrix_sdk_test::{JoinedRoomBuilder, event_factory::EventFactory};

    let server = MatrixMockServer::new().await;
    let client = server.client_builder().build().await;
    let room_id = room_id!("!history-complete:example.invalid");
    let alice = user_id!("@alice:example.invalid");
    let factory = EventFactory::new().room(room_id);
    let only_event = factory
        .text_msg("Synthetic complete event")
        .sender(alice)
        .event_id(event_id!("$complete:example.invalid"));
    let room = server.sync_joined_room(&client, room_id).await;
    // Complete room: no prev_batch gap.
    server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(room_id).add_timeline_event(only_event),
        )
        .await;
    let timeline = Arc::new(
        koushi_timeline_builder(
            &room,
            TimelineFocus::Live {
                hide_threaded_events: true,
            },
        )
        .build()
        .await
        .unwrap(),
    );
    let session = Arc::new(MatrixClientSession::from_client_for_testing(
        client.clone(),
        SessionInfo {
            homeserver: "https://example.invalid".into(),
            user_id: alice.to_string(),
            device_id: "SYNTHETIC".into(),
            authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
        },
    ));
    let key = TimelineKey::room(AccountKey(alice.to_string()), room_id.to_string());
    let mut manager = live_tail_test_manager(Default::default());
    let (action_tx, mut action_rx) = mpsc::channel(64);
    manager.action_tx = action_tx;
    manager.event_tx = broadcast::channel(64).0;
    let generation = manager
        .timeline_actor_generations
        .activate_after_quiescence(&key)
        .await
        .generation;
    let actor = TimelineActor::spawn_unclaimed(
        key,
        timeline,
        session,
        fake_rid(1),
        true,
        manager.action_tx.clone(),
        manager.event_tx.clone(),
        None,
        Default::default(),
        None,
        LinkPreviewContext::default(),
        manager.account_work.clone(),
        manager.thread_root_projection_service.clone(),
        false,
        true,
        manager.timeline_actor_generations.clone(),
        generation,
        None,
        Default::default(),
        manager.terminal_ingress.clone(),
        manager.msg_tx.clone(),
        None,
        Default::default(),
    )
    .await;

    let (room_tx, mut room_rx) = mpsc::channel(16);
    actor
        .send(TimelineActorMessage::BindHistoryRecovery(room_tx))
        .await;
    // Before gap inspection completes, no premature unresolved=false may be emitted.
    let (ack_tx, ack_rx) = tokio::sync::oneshot::channel();
    actor
        .send(TimelineActorMessage::TestInjectDiff {
            diffs: Vec::new(),
            projections: BTreeSet::new(),
            acknowledged: ack_tx,
        })
        .await;
    ack_rx.await.expect("actor barrier before inspection");
    assert!(
        room_rx.try_recv().is_err(),
        "complete room must not emit unresolved=false before gap inspection proves completeness"
    );
    actor
        .send(TimelineActorMessage::InspectTimelineGaps {
            trigger: TimelineGapRepairTrigger::LiveTailSnapshot,
        })
        .await;

    let inspected = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let actions = action_rx.recv().await.expect("actor action stream");
            for action in actions {
                if let AppAction::TimelineContinuityInspected { inspection, .. } = action {
                    return inspection;
                }
            }
        }
    })
    .await
    .expect("complete room gap inspection must complete");
    assert_eq!(inspected, TimelineContinuityInspection::Complete);

    let observed = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let message = room_rx.recv().await.expect("room history recovery stream");
            if let RoomMessage::HistoryUndecryptableObserved { unresolved, .. } = message {
                return unresolved;
            }
        }
    })
    .await
    .expect("complete room must emit HistoryUndecryptableObserved");
    assert!(
        !observed,
        "complete room without UTDs must emit unresolved=false"
    );
    actor.stop().await;
}

/// Companion check: a visible UTD event emits `unresolved=true` immediately even while gapped.
#[tokio::test]
async fn gapped_live_edge_with_utd_emits_unresolved_true_immediately() {
    use crate::link_preview::LinkPreviewContext;
    use crate::room::RoomMessage;
    use crate::timeline::actor::TimelineActorMessage;
    use crate::timeline::test_support::{fake_rid, live_tail_test_manager};
    use koushi_protocol::ids::{AccountKey, TimelineKey};
    use koushi_state::SessionInfo;
    use matrix_sdk::{
        ruma::{event_id, owned_device_id, room_id, user_id},
        test_utils::mocks::MatrixMockServer,
    };
    use matrix_sdk_test::{JoinedRoomBuilder, event_factory::EventFactory};

    let server = MatrixMockServer::new().await;
    let client = server.client_builder().build().await;
    let room_id = room_id!("!history-utd:example.invalid");
    let alice = user_id!("@alice:example.invalid");
    let factory = EventFactory::new().room(room_id);
    let utd_event = factory
        .encrypted(
            "synthetic-ciphertext",
            "synthetic-sender-key",
            owned_device_id!("SENDERDEV"),
            "synthetic-session-id",
        )
        .sender(alice)
        .event_id(event_id!("$utd-event:example.invalid"));
    let room = server.sync_joined_room(&client, room_id).await;
    server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(room_id)
                .set_timeline_prev_batch("synthetic-gap-token")
                .add_timeline_event(utd_event),
        )
        .await;
    let timeline = Arc::new(
        koushi_timeline_builder(
            &room,
            TimelineFocus::Live {
                hide_threaded_events: true,
            },
        )
        .build()
        .await
        .unwrap(),
    );
    let session = Arc::new(MatrixClientSession::from_client_for_testing(
        client.clone(),
        SessionInfo {
            homeserver: "https://example.invalid".into(),
            user_id: alice.to_string(),
            device_id: "SYNTHETIC".into(),
            authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
        },
    ));
    let key = TimelineKey::room(AccountKey(alice.to_string()), room_id.to_string());
    let mut manager = live_tail_test_manager(Default::default());
    let (action_tx, mut action_rx) = mpsc::channel(64);
    manager.action_tx = action_tx;
    let drain = executor::spawn(async move { while action_rx.recv().await.is_some() {} });
    manager.event_tx = broadcast::channel(64).0;
    let generation = manager
        .timeline_actor_generations
        .activate_after_quiescence(&key)
        .await
        .generation;
    let actor = TimelineActor::spawn_unclaimed(
        key,
        timeline,
        session,
        fake_rid(1),
        true,
        manager.action_tx.clone(),
        manager.event_tx.clone(),
        None,
        Default::default(),
        None,
        LinkPreviewContext::default(),
        manager.account_work.clone(),
        manager.thread_root_projection_service.clone(),
        false,
        true,
        manager.timeline_actor_generations.clone(),
        generation,
        None,
        Default::default(),
        manager.terminal_ingress.clone(),
        manager.msg_tx.clone(),
        None,
        Default::default(),
    )
    .await;

    let (room_tx, mut room_rx) = mpsc::channel(16);
    actor
        .send(TimelineActorMessage::BindHistoryRecovery(room_tx))
        .await;

    let observed = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let message = room_rx.recv().await.expect("room history recovery stream");
            if let RoomMessage::HistoryUndecryptableObserved { unresolved, .. } = message {
                return unresolved;
            }
        }
    })
    .await
    .expect("visible UTD must immediately emit HistoryUndecryptableObserved");
    assert!(
        observed,
        "visible UTD event on gapped live edge must immediately emit unresolved=true"
    );
    actor.stop().await;
    drain.abort();
}

#[test]
fn history_decryption_observation_closes_only_when_complete_and_idle() {
    use koushi_sdk::MatrixTimelineContinuity as C;
    // Visible UTD always opens/maintains the window regardless of continuity or gap work.
    for continuity in [C::Unknown, C::Gapped, C::Complete] {
        for pending in [false, true] {
            assert_eq!(
                history_decryption_observation(true, continuity, pending),
                Some(true)
            );
        }
    }
    // No UTDs: only proven Complete with no pending live-edge gap work may close the window.
    assert_eq!(
        history_decryption_observation(false, C::Unknown, false),
        None
    );
    assert_eq!(
        history_decryption_observation(false, C::Gapped, false),
        None
    );
    assert_eq!(
        history_decryption_observation(false, C::Complete, true),
        None
    );
    assert_eq!(
        history_decryption_observation(false, C::Complete, false),
        Some(false)
    );
}

/// Regression for review finding #2:
/// When a previously `Complete` room receives a non-`Clear`/`Reset` diff batch
/// (`PushBack`) after a gap has been inserted into the event cache (before any
/// `RoomSubscriptionCheckpoint` arrives), `handle_diff_batch` must invalidate
/// stale `Complete` continuity and MUST NOT emit a premature `unresolved=false`.
#[tokio::test]
async fn complete_room_non_reset_diff_invalidates_continuity_before_checkpoint() {
    use crate::link_preview::LinkPreviewContext;
    use crate::room::RoomMessage;
    use crate::timeline::actor::TimelineActorMessage;
    use crate::timeline::test_support::{fake_rid, live_tail_test_manager};
    use koushi_protocol::ids::{AccountKey, TimelineKey};
    use koushi_state::{AppAction, SessionInfo, TimelineContinuityInspection};
    use matrix_sdk::{
        ruma::{event_id, room_id, user_id},
        test_utils::mocks::MatrixMockServer,
    };
    use matrix_sdk_base::event_cache::Gap;
    use matrix_sdk_base::linked_chunk::{ChunkIdentifier, LinkedChunkId, Position, Update};
    use matrix_sdk_test::{JoinedRoomBuilder, event_factory::EventFactory};

    let server = MatrixMockServer::new().await;
    let client = server.client_builder().build().await;
    let room_id = room_id!("!history-non-reset-gap:example.invalid");
    let alice = user_id!("@alice:example.invalid");
    let factory = EventFactory::new().room(room_id).sender(alice);
    let initial_id = event_id!("$initial:example.invalid");
    let newer_id = event_id!("$newer-live-edge:example.invalid");

    let room = server.sync_joined_room(&client, room_id).await;
    server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(room_id).add_timeline_event(
                factory
                    .text_msg("Initial complete event")
                    .event_id(initial_id),
            ),
        )
        .await;
    let timeline = Arc::new(
        koushi_timeline_builder(
            &room,
            TimelineFocus::Live {
                hide_threaded_events: true,
            },
        )
        .build()
        .await
        .unwrap(),
    );
    let session = Arc::new(MatrixClientSession::from_client_for_testing(
        client.clone(),
        SessionInfo {
            homeserver: "https://example.invalid".into(),
            user_id: alice.to_string(),
            device_id: "SYNTHETIC".into(),
            authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
        },
    ));
    let key = TimelineKey::room(AccountKey(alice.to_string()), room_id.to_string());
    let mut manager = live_tail_test_manager(Default::default());
    let (action_tx, mut action_rx) = mpsc::channel(128);
    let (event_tx, _event_rx) = broadcast::channel(128);
    manager.action_tx = action_tx;
    manager.event_tx = event_tx;
    let generation = manager
        .timeline_actor_generations
        .activate_after_quiescence(&key)
        .await
        .generation;
    let actor = TimelineActor::spawn_unclaimed(
        key,
        timeline.clone(),
        session,
        fake_rid(1),
        true,
        manager.action_tx.clone(),
        manager.event_tx.clone(),
        None,
        Default::default(),
        None,
        LinkPreviewContext::default(),
        manager.account_work.clone(),
        manager.thread_root_projection_service.clone(),
        false,
        true,
        manager.timeline_actor_generations.clone(),
        generation,
        None,
        Default::default(),
        manager.terminal_ingress.clone(),
        manager.msg_tx.clone(),
        None,
        Default::default(),
    )
    .await;

    let (room_tx, mut room_rx) = mpsc::channel(16);
    actor
        .send(TimelineActorMessage::BindHistoryRecovery(room_tx))
        .await;

    // Step 1: Establish `Complete` continuity and observe the initial `unresolved=false`.
    // Send a barrier first so any startup relay diff settles, then run a LiveTailSnapshot
    // inspection and wait for it to finish so the actor is idle in `Complete` state.
    let (ack_tx, ack_rx) = tokio::sync::oneshot::channel();
    actor
        .send(TimelineActorMessage::TestInjectDiff {
            diffs: Vec::new(),
            projections: BTreeSet::new(),
            acknowledged: ack_tx,
        })
        .await;
    ack_rx.await.expect("startup barrier");
    actor
        .send(TimelineActorMessage::InspectTimelineGaps {
            trigger: TimelineGapRepairTrigger::LiveTailSnapshot,
        })
        .await;
    let (complete_gen, first_inspection) = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let actions = action_rx.recv().await.expect("actor action stream");
            for action in actions {
                if let AppAction::TimelineContinuityInspected {
                    generation,
                    inspection,
                    ..
                } = action
                {
                    return (generation, inspection);
                }
            }
        }
    })
    .await
    .expect("initial complete inspection");
    assert_eq!(first_inspection, TimelineContinuityInspection::Complete);
    let first_observation = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let RoomMessage::HistoryUndecryptableObserved { unresolved, .. } =
                room_rx.recv().await.expect("room recovery stream")
            {
                return unresolved;
            }
        }
    })
    .await
    .expect("initial complete observation");
    assert!(!first_observation);

    // Run one more LiveTailSnapshot inspection after draining startup work so no
    // queued startup `cache_gap` inspection remains in flight before we insert the gap.
    let (ack_tx, ack_rx) = tokio::sync::oneshot::channel();
    actor
        .send(TimelineActorMessage::TestInjectDiff {
            diffs: Vec::new(),
            projections: BTreeSet::new(),
            acknowledged: ack_tx,
        })
        .await;
    ack_rx.await.expect("quiesce barrier");
    actor
        .send(TimelineActorMessage::InspectTimelineGaps {
            trigger: TimelineGapRepairTrigger::LiveTailSnapshot,
        })
        .await;
    let pre_gap_gen = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let actions = action_rx.recv().await.expect("actor action stream");
            for action in actions {
                if let AppAction::TimelineContinuityInspected {
                    generation,
                    inspection,
                    ..
                } = action
                    && generation > complete_gen
                {
                    assert_eq!(inspection, TimelineContinuityInspection::Complete);
                    return generation;
                }
            }
        }
    })
    .await
    .expect("pre-gap complete inspection");
    let (ack_tx, ack_rx) = tokio::sync::oneshot::channel();
    actor
        .send(TimelineActorMessage::TestInjectDiff {
            diffs: Vec::new(),
            projections: BTreeSet::new(),
            acknowledged: ack_tx,
        })
        .await;
    ack_rx.await.expect("post-complete barrier");
    while room_rx.try_recv().is_ok() {}
    while action_rx.try_recv().is_ok() {}

    // Step 2: Insert a gap + live-edge event into the persisted event cache store, then
    // deliver a non-Clear/Reset `PushBack` diff batch to `handle_diff_batch` WITHOUT
    // sending `RoomSubscriptionCheckpoint`.
    {
        let store = client
            .event_cache_store()
            .lock()
            .await
            .expect("cache store");
        let persisted = store
            .as_clean()
            .expect("clean cache store")
            .load_all_chunks(LinkedChunkId::Room(room_id))
            .await
            .expect("load persisted chunks");
        let last_chunk_id = persisted
            .iter()
            .find(|chunk| chunk.next.is_none())
            .expect("last chunk")
            .identifier;
        let gap_chunk_id = ChunkIdentifier::new(last_chunk_id.index() + 1);
        let newer_chunk_id = ChunkIdentifier::new(last_chunk_id.index() + 2);
        store
            .as_clean()
            .expect("clean cache store")
            .handle_linked_chunk_updates(
                LinkedChunkId::Room(room_id),
                vec![
                    Update::NewGapChunk {
                        previous: Some(last_chunk_id),
                        new: gap_chunk_id,
                        next: None,
                        gap: Gap {
                            token: "live-edge-gap-token".to_owned(),
                        },
                    },
                    Update::NewItemsChunk {
                        previous: Some(gap_chunk_id),
                        new: newer_chunk_id,
                        next: None,
                    },
                    Update::PushItems {
                        at: Position::new(newer_chunk_id, 0),
                        items: vec![
                            factory
                                .text_msg("Newer live-edge event")
                                .event_id(newer_id)
                                .into_event(),
                        ],
                    },
                ],
            )
            .await
            .expect("persist inserted gap and live-edge event");
    }

    let synthetic_push_item = timeline
        .items()
        .await
        .into_iter()
        .find(|item| item.as_event().is_some())
        .expect("timeline has initial event item");
    let (ack_tx, ack_rx) = tokio::sync::oneshot::channel();
    actor
        .send(TimelineActorMessage::TestInjectDiff {
            diffs: vec![eyeball_im::VectorDiff::PushBack {
                value: synthetic_push_item,
            }],
            projections: BTreeSet::new(),
            acknowledged: ack_tx,
        })
        .await;
    ack_rx.await.expect("gapped diff batch acknowledged");

    // Wait for the post-diff inspection triggered by the PushBack batch.
    let gapped_inspection = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let actions = action_rx.recv().await.expect("actor action stream");
            for action in actions {
                if let AppAction::TimelineContinuityInspected {
                    generation,
                    inspection,
                    ..
                } = action
                    && generation > pre_gap_gen
                {
                    return inspection;
                }
            }
        }
    })
    .await
    .expect("post-diff inspection must observe Gapped");
    assert_eq!(
        gapped_inspection,
        TimelineContinuityInspection::Gapped { gap_count: 1 }
    );

    let mut observed = Vec::new();
    while let Ok(message) = room_rx.try_recv() {
        if let RoomMessage::HistoryUndecryptableObserved { unresolved, .. } = message {
            observed.push(unresolved);
        }
    }
    assert!(
        !observed.contains(&false),
        "non-Clear/Reset diff batch on gapped timeline must NOT emit premature unresolved=false; observed={observed:?}"
    );
    actor.stop().await;
}

/// Regression for review finding #3:
/// Verifies the full `Gapped -> repair -> Complete -> unresolved=false` lifecycle:
/// while gapped, no `unresolved=false` is emitted; once `/messages` repairs the gap
/// and post-repair inspection proves `Complete` with no UTDs, `unresolved=false` is emitted.
#[tokio::test]
async fn gapped_room_repair_to_complete_emits_unresolved_false() {
    use crate::link_preview::LinkPreviewContext;
    use crate::room::RoomMessage;
    use crate::timeline::actor::TimelineActorMessage;
    use crate::timeline::test_support::{fake_rid, live_tail_test_manager};
    use koushi_protocol::ids::{AccountKey, TimelineKey};
    use koushi_state::{AppAction, SessionInfo, TimelineContinuityInspection};
    use matrix_sdk::{
        ruma::{event_id, room_id, user_id},
        test_utils::mocks::{MatrixMockServer, RoomMessagesResponseTemplate},
    };
    use matrix_sdk_base::event_cache::Gap;
    use matrix_sdk_base::linked_chunk::{ChunkIdentifier, LinkedChunkId, Position, Update};
    use matrix_sdk_test::event_factory::EventFactory;

    let server = MatrixMockServer::new().await;
    let client = server.client_builder().build().await;
    let room_id = room_id!("!history-repair-close:example.invalid");
    let alice = user_id!("@alice:example.invalid");
    let factory = EventFactory::new().room(room_id).sender(alice);
    let older_id = event_id!("$repair-older:example.invalid");
    let missing_id = event_id!("$repair-missing:example.invalid");
    let newer_id = event_id!("$repair-newer:example.invalid");

    // Seed a persisted gap BEFORE opening the room event cache / timeline, so the
    // in-memory linked chunk and persistent store share the exact same gap descriptor.
    {
        let store = client
            .event_cache_store()
            .lock()
            .await
            .expect("cache store");
        store
            .as_clean()
            .expect("clean cache store")
            .handle_linked_chunk_updates(
                LinkedChunkId::Room(room_id),
                vec![
                    Update::NewItemsChunk {
                        previous: None,
                        new: ChunkIdentifier::new(0),
                        next: None,
                    },
                    Update::PushItems {
                        at: Position::new(ChunkIdentifier::new(0), 0),
                        items: vec![
                            factory
                                .text_msg("Older event")
                                .event_id(older_id)
                                .into_event(),
                        ],
                    },
                    Update::NewGapChunk {
                        previous: Some(ChunkIdentifier::new(0)),
                        new: ChunkIdentifier::new(1),
                        next: None,
                        gap: Gap {
                            token: "repair-gap-token".to_owned(),
                        },
                    },
                    Update::NewItemsChunk {
                        previous: Some(ChunkIdentifier::new(1)),
                        new: ChunkIdentifier::new(2),
                        next: None,
                    },
                    Update::PushItems {
                        at: Position::new(ChunkIdentifier::new(2), 0),
                        items: vec![
                            factory
                                .text_msg("Newer event")
                                .event_id(newer_id)
                                .into_event(),
                        ],
                    },
                ],
            )
            .await
            .expect("seed persisted gap");
    }
    let room = server.sync_joined_room(&client, room_id).await;
    let timeline = Arc::new(
        koushi_timeline_builder(
            &room,
            TimelineFocus::Live {
                hide_threaded_events: true,
            },
        )
        .build()
        .await
        .unwrap(),
    );
    let session = Arc::new(MatrixClientSession::from_client_for_testing(
        client.clone(),
        SessionInfo {
            homeserver: "https://example.invalid".into(),
            user_id: alice.to_string(),
            device_id: "SYNTHETIC".into(),
            authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
        },
    ));
    let key = TimelineKey::room(AccountKey(alice.to_string()), room_id.to_string());
    let mut manager = live_tail_test_manager(Default::default());
    let (action_tx, mut action_rx) = mpsc::channel(128);
    let (event_tx, _event_rx) = broadcast::channel(128);
    manager.action_tx = action_tx;
    manager.event_tx = event_tx;
    let generation = manager
        .timeline_actor_generations
        .activate_after_quiescence(&key)
        .await
        .generation;
    let actor = TimelineActor::spawn_unclaimed(
        key,
        timeline,
        session,
        fake_rid(1),
        true,
        manager.action_tx.clone(),
        manager.event_tx.clone(),
        None,
        Default::default(),
        None,
        LinkPreviewContext::default(),
        manager.account_work.clone(),
        manager.thread_root_projection_service.clone(),
        false,
        true,
        manager.timeline_actor_generations.clone(),
        generation,
        None,
        Default::default(),
        manager.terminal_ingress.clone(),
        manager.msg_tx.clone(),
        None,
        Default::default(),
    )
    .await;

    let (room_tx, mut room_rx) = mpsc::channel(16);
    actor
        .send(TimelineActorMessage::BindHistoryRecovery(room_tx))
        .await;

    // Observe-only inspection sees Gapped and emits no unresolved=false.
    actor
        .send(TimelineActorMessage::InspectTimelineGaps {
            trigger: TimelineGapRepairTrigger::LiveTailSnapshot,
        })
        .await;
    let initial_inspection = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let actions = action_rx.recv().await.expect("actor action stream");
            for action in actions {
                if let AppAction::TimelineContinuityInspected { inspection, .. } = action {
                    return inspection;
                }
            }
        }
    })
    .await
    .expect("initial gapped inspection");
    assert_eq!(
        initial_inspection,
        TimelineContinuityInspection::Gapped { gap_count: 1 }
    );
    assert!(
        room_rx.try_recv().is_err(),
        "gapped room must not emit unresolved=false before gap repair completes"
    );

    // Mount `/messages` to bridge the gap back to `older_id`, then trigger manual repair.
    server
        .mock_room_messages()
        .match_from("repair-gap-token")
        .match_limit(64)
        .ok(RoomMessagesResponseTemplate::default().events(vec![
            factory
                .text_msg("Recovered missing history event")
                .event_id(missing_id),
            factory.text_msg("Older event").event_id(older_id),
        ]))
        .expect(1)
        .named("repair-gap-to-complete")
        .mount()
        .await;

    actor
        .send(TimelineActorMessage::InspectTimelineGaps {
            trigger: TimelineGapRepairTrigger::Manual,
        })
        .await;

    let repaired_inspection = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let actions = action_rx.recv().await.expect("actor action stream");
            for action in actions {
                if let AppAction::TimelineContinuityInspected {
                    inspection: TimelineContinuityInspection::Complete,
                    ..
                } = action
                {
                    return TimelineContinuityInspection::Complete;
                }
            }
        }
    })
    .await
    .expect("gap repair must converge to Complete");
    assert_eq!(repaired_inspection, TimelineContinuityInspection::Complete);

    let closed_after_repair = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let RoomMessage::HistoryUndecryptableObserved { unresolved, .. } =
                room_rx.recv().await.expect("room recovery stream")
            {
                return unresolved;
            }
        }
    })
    .await
    .expect("repaired complete timeline must emit HistoryUndecryptableObserved");
    assert!(
        !closed_after_repair,
        "Gapped -> repair -> Complete without UTDs must emit unresolved=false"
    );

    actor.stop().await;
}

/// Regression for PR #2402 review finding (b):
/// In a busy live room without UTDs, repeated non-empty room diff batches
/// invalidate cached continuity and overlapping `LiveEdge` gap work defers
/// closing the recovery window, but once live-edge traffic settles and an
/// inspection returns `Complete` with no pending live-edge work, the actor
/// emits `unresolved=false` and closes the window.
#[tokio::test]
async fn busy_live_room_eventually_closes_recovery_window_when_complete_and_idle() {
    use crate::link_preview::LinkPreviewContext;
    use crate::room::RoomMessage;
    use crate::timeline::actor::TimelineActorMessage;
    use crate::timeline::test_support::{fake_rid, live_tail_test_manager};
    use koushi_protocol::event::{CoreEvent, TimelineEvent};
    use koushi_protocol::ids::{AccountKey, TimelineKey};
    use koushi_state::{AppAction, SessionInfo, TimelineContinuityInspection};
    use matrix_sdk::{
        ruma::{event_id, room_id, user_id},
        test_utils::mocks::MatrixMockServer,
    };
    use matrix_sdk_test::{JoinedRoomBuilder, event_factory::EventFactory};

    let server = MatrixMockServer::new().await;
    let client = server.client_builder().build().await;
    let room_id = room_id!("!history-busy-room:example.invalid");
    let alice = user_id!("@alice:example.invalid");
    let factory = EventFactory::new().room(room_id).sender(alice);

    let room = server.sync_joined_room(&client, room_id).await;
    server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(room_id).add_timeline_event(
                factory
                    .text_msg("Busy room initial event")
                    .event_id(event_id!("$busy-0:example.invalid")),
            ),
        )
        .await;

    let timeline = Arc::new(
        koushi_timeline_builder(
            &room,
            TimelineFocus::Live {
                hide_threaded_events: true,
            },
        )
        .build()
        .await
        .unwrap(),
    );
    let session = Arc::new(MatrixClientSession::from_client_for_testing(
        client.clone(),
        SessionInfo {
            homeserver: "https://example.invalid".into(),
            user_id: alice.to_string(),
            device_id: "SYNTHETIC".into(),
            authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
        },
    ));
    let key = TimelineKey::room(AccountKey(alice.to_string()), room_id.to_string());
    let mut manager = live_tail_test_manager(Default::default());
    let (action_tx, mut action_rx) = mpsc::channel(128);
    let (event_tx, mut event_rx) = broadcast::channel(128);
    manager.action_tx = action_tx;
    manager.event_tx = event_tx;
    let generation = manager
        .timeline_actor_generations
        .activate_after_quiescence(&key)
        .await
        .generation;
    let actor = TimelineActor::spawn_unclaimed(
        key,
        timeline,
        session,
        fake_rid(1),
        true,
        manager.action_tx.clone(),
        manager.event_tx.clone(),
        None,
        Default::default(),
        None,
        LinkPreviewContext::default(),
        manager.account_work.clone(),
        manager.thread_root_projection_service.clone(),
        false,
        true,
        manager.timeline_actor_generations.clone(),
        generation,
        None,
        Default::default(),
        manager.terminal_ingress.clone(),
        manager.msg_tx.clone(),
        None,
        Default::default(),
    )
    .await;

    let (room_tx, mut room_rx) = mpsc::channel(32);
    actor
        .send(TimelineActorMessage::BindHistoryRecovery(room_tx))
        .await;

    // Wait for the initial bind/startup relay to settle, then deliver a burst
    // of live-edge messages (each non-empty diff batch invalidates continuity).
    let (ack_tx, ack_rx) = tokio::sync::oneshot::channel();
    actor
        .send(TimelineActorMessage::TestInjectDiff {
            diffs: Vec::new(),
            projections: BTreeSet::new(),
            acknowledged: ack_tx,
        })
        .await;
    ack_rx.await.expect("startup barrier");
    while room_rx.try_recv().is_ok() {}
    while action_rx.try_recv().is_ok() {}

    let burst_ids = [
        event_id!("$busy-1:example.invalid"),
        event_id!("$busy-2:example.invalid"),
        event_id!("$busy-3:example.invalid"),
    ];
    for (idx, event_id) in burst_ids.iter().enumerate() {
        server
            .sync_room(
                &client,
                JoinedRoomBuilder::new(room_id).add_timeline_event(
                    factory
                        .text_msg(format!("Busy room burst message {idx}"))
                        .event_id(*event_id),
                ),
            )
            .await;
    }

    // Wait until the actor's diff relay has projected the last burst event.
    let is_last_burst = |item: &TimelineItem| {
        matches!(
            &item.id,
            koushi_protocol::event::TimelineItemId::Event { event_id }
                if event_id == "$busy-3:example.invalid"
        )
    };
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            match event_rx.recv().await {
                Ok(CoreEvent::Timeline(TimelineEvent::ItemsUpdated { diffs, .. })) => {
                    let saw_last = diffs.iter().any(|op| match op {
                        koushi_protocol::event::TimelineDiff::PushBack { item }
                        | koushi_protocol::event::TimelineDiff::PushFront { item }
                        | koushi_protocol::event::TimelineDiff::Insert { item, .. }
                        | koushi_protocol::event::TimelineDiff::Set { item, .. } => {
                            is_last_burst(item)
                        }
                        koushi_protocol::event::TimelineDiff::Reset { items } => {
                            items.iter().any(is_last_burst)
                        }
                        _ => false,
                    });
                    if saw_last {
                        return;
                    }
                }
                Ok(_) => {}
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                    panic!("event stream closed before burst settled");
                }
            }
        }
    })
    .await
    .expect("busy burst diff batches must reach TimelineActor");

    // Enqueue a `LiveTailSnapshot` inspection alongside a gated `LiveEdge`
    // trigger (no `GlobalResponseCommitted` yet): the first `Complete` verdict
    // sees `has_pending_live_edge_gap_work() == true`, discards `Complete`, and
    // must NOT emit `unresolved=false` yet.
    while room_rx.try_recv().is_ok() {}
    while action_rx.try_recv().is_ok() {}
    actor
        .send(TimelineActorMessage::InspectTimelineGaps {
            trigger: TimelineGapRepairTrigger::LiveTailSnapshot,
        })
        .await;
    actor
        .send(TimelineActorMessage::InspectTimelineGaps {
            trigger: TimelineGapRepairTrigger::LiveEdge,
        })
        .await;

    let first_complete_gen = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let actions = action_rx.recv().await.expect("actor action stream");
            for action in actions {
                if let AppAction::TimelineContinuityInspected {
                    generation,
                    inspection: TimelineContinuityInspection::Complete,
                    ..
                } = action
                {
                    return generation;
                }
            }
        }
    })
    .await
    .expect("first Complete inspection must finish");

    let (ack_tx, ack_rx) = tokio::sync::oneshot::channel();
    actor
        .send(TimelineActorMessage::TestInjectDiff {
            diffs: Vec::new(),
            projections: BTreeSet::new(),
            acknowledged: ack_tx,
        })
        .await;
    ack_rx.await.expect("post-first-inspection barrier");
    assert!(
        room_rx.try_recv().is_err(),
        "Complete verdict must be deferred while LiveEdge work is still pending"
    );

    // Once the live-edge commit arrives and the pending `LiveEdge` inspection
    // finishes `Complete` with no remaining live-edge work, `unresolved=false`
    // is emitted and closes the recovery window.
    actor
        .send(TimelineActorMessage::GlobalResponseCommitted(
            crate::timeline::gap_repair::GlobalResponseCommit::new(1, 1),
        ))
        .await;

    let second_complete_gen = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let actions = action_rx.recv().await.expect("actor action stream");
            for action in actions {
                if let AppAction::TimelineContinuityInspected {
                    generation,
                    inspection: TimelineContinuityInspection::Complete,
                    ..
                } = action
                    && generation > first_complete_gen
                {
                    return generation;
                }
            }
        }
    })
    .await
    .expect("follow-up LiveEdge Complete inspection must finish");
    assert!(second_complete_gen > first_complete_gen);

    let closed = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let RoomMessage::HistoryUndecryptableObserved { unresolved, .. } =
                room_rx.recv().await.expect("room recovery stream")
            {
                return unresolved;
            }
        }
    })
    .await
    .expect("busy healthy room must eventually emit HistoryUndecryptableObserved");
    assert!(
        !closed,
        "busy healthy room must emit unresolved=false once Complete inspection finishes idle"
    );

    actor.stop().await;
}
