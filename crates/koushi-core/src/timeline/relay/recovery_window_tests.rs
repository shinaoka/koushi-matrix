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
fn history_decryption_observation_requires_complete_continuity_without_pending_live_edge_work_to_close()
 {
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
