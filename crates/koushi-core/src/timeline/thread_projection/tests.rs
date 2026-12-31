use std::collections::{HashMap, HashSet};

use std::sync::{Arc, Mutex};
use std::time::Duration;

use koushi_state::{AppAction, OperationFailureKind};

use matrix_sdk::test_utils::mocks::MatrixMockServer;
use matrix_sdk_ui::timeline::{
    EventItemOrigin, TimelineDetails, TimelineEventItemId, TimelineItemContent,
};
use tokio::sync::{broadcast, mpsc};

use crate::executor;
use koushi_protocol::event::{
    CoreEvent, ThreadSummaryDto, TimelineDiff, TimelineEvent, TimelineItem, TimelineItemId,
    TimelineMediaKind, TimelineMessageActions,
};

use crate::threads_list::{
    AggregateRefreshCause, ThreadRootProjectionActivity, ThreadRootProjectionDecision,
    ThreadRootProjectionService,
};
use koushi_protocol::ids::{TimelineBatchId, TimelineGeneration, TimelineKey, TimelineKind};

use matrix_sdk::ruma::{OwnedUserId, uint};

use super::super::actor::{
    ThreadSummaryProjectionIngress, TimelineActorHandle, TimelineActorMessage,
    emit_app_action_reliable,
};
use super::super::display_projection::apply_timeline_diffs_to_items;
use super::super::item_projection::{
    megolm_session_fingerprint, thread_root_from_original_json, thread_summary_from_sdk,
    timeline_item_event_id, timeline_item_should_be_hidden_for_key,
};
use super::super::navigation::{TimelineActorGenerationGate, emit_timeline_events_for_generation};
use super::super::outbound_send::{
    newest_provable_receipt_event_id, thread_activity_observed_action,
    thread_activity_observed_action_for_batch,
};
use super::super::test_support::{
    focused_key, live_tail_test_manager, room_key, test_timeline_actor_handle, thread_key,
    timeline_item,
};
use crate::threads_list::AuthoritativeThreadAggregate;

use super::super::preview_projection::PreviewProjectionCache;
use super::{
    RoomThreadActivityIndex, ThreadAttentionBatchProvenance, ThreadAttentionCounters,
    ThreadAttentionObservation, ThreadAttentionTracker, ThreadRootProjectionFetchRegistry,
    overlay_thread_summary_diff, reaction_groups_from_cached_relation_events,
    targeted_thread_root_activities, thread_attention_observation_from_event_origin,
    thread_root_item_with_authoritative_aggregate, thread_root_projection_activity_from_item,
    thread_root_projection_item_from_raw, thread_summary_affected_root_event_ids,
};

#[test]
fn thread_activity_promotion_requires_a_matching_event_backed_reply() {
    let key = thread_key();
    let matching = thread_reply_item("$reply:test", "@b:test", "$root:test");
    assert_eq!(
        thread_activity_observed_action(&key, std::slice::from_ref(&matching)),
        Some(AppAction::ThreadActivityObserved {
            room_id: "!r:test".to_owned(),
            root_event_id: "$root:test".to_owned(),
        })
    );
    let live_batch = ThreadAttentionBatchProvenance::from_timeline_items(
        std::slice::from_ref(&matching),
        ThreadAttentionObservation::Live,
    );
    assert_eq!(
        thread_activity_observed_action_for_batch(
            &key,
            std::slice::from_ref(&matching),
            &live_batch,
        ),
        Some(AppAction::ThreadActivityObserved {
            room_id: "!r:test".to_owned(),
            root_event_id: "$root:test".to_owned(),
        })
    );
    assert_eq!(
        thread_activity_observed_action_for_batch(
            &key,
            std::slice::from_ref(&matching),
            &ThreadAttentionBatchProvenance::default(),
        ),
        None
    );

    let mut local_echo = matching;
    local_echo.id = TimelineItemId::Transaction {
        transaction_id: "txn".to_owned(),
    };
    assert_eq!(thread_activity_observed_action(&key, &[local_echo]), None);
    assert_eq!(
        thread_activity_observed_action(
            &key,
            &[thread_reply_item(
                "$other:test",
                "@b:test",
                "$other-root:test",
            )],
        ),
        None
    );
    assert_eq!(
        thread_activity_observed_action(
            &room_key(),
            &[thread_reply_item("$reply:test", "@b:test", "$root:test",)]
        ),
        None
    );
}

#[test]
fn thread_and_focused_items_do_not_claim_room_canonical_summary_ownership() {
    let service = Arc::new(Mutex::new(ThreadRootProjectionService::default()));
    let mut root = timeline_item("$root:test", Some("root"), "@root:test", false);
    root.thread_summary = Some(ThreadSummaryDto {
        latest_preview_formulas: Vec::new(),
        reply_count: 1,
        unread_count: 0,
        latest_event_id: Some("$reply:test".to_owned()),
        latest_sender: None,
        latest_sender_label: None,
        latest_body_preview: Some("reply".to_owned()),
        latest_timestamp_ms: Some(100),
    });
    super::seed_thread_summary_item(&service, &thread_key(), &root);
    assert!(
        service
            .lock()
            .expect("service lock")
            .current_aggregate("!r:test", "$root:test")
            .is_none()
    );
}

#[test]
fn newer_sdk_summary_is_detected_before_overlay_and_repaired_by_exact_aggregate() {
    let key = room_key();
    let service = Arc::new(Mutex::new(ThreadRootProjectionService::default()));
    let mut root_a = timeline_item("$root:test", Some("root"), "@root:test", false);
    root_a.thread_summary = Some(ThreadSummaryDto {
        latest_preview_formulas: Vec::new(),
        reply_count: 1,
        unread_count: 0,
        latest_event_id: Some("$reply-a:test".to_owned()),
        latest_sender: Some("@a:test".to_owned()),
        latest_sender_label: Some("A".to_owned()),
        latest_body_preview: Some("A".to_owned()),
        latest_timestamp_ms: Some(100),
    });
    super::seed_thread_summary_item(&service, &key, &root_a);

    let mut root_b = root_a.clone();
    root_b.thread_summary = Some(ThreadSummaryDto {
        latest_preview_formulas: Vec::new(),
        reply_count: 2,
        unread_count: 0,
        latest_event_id: Some("$reply-b:test".to_owned()),
        latest_sender: Some("@b:test".to_owned()),
        latest_sender_label: Some("B".to_owned()),
        latest_body_preview: Some("B".to_owned()),
        latest_timestamp_ms: Some(200),
    });
    let raw_diff = TimelineDiff::Set {
        index: 0,
        item: root_b.clone(),
    };
    let mut raw_after = vec![root_a.clone()];
    apply_timeline_diffs_to_items(&mut raw_after, std::slice::from_ref(&raw_diff));
    assert_eq!(
        thread_summary_affected_root_event_ids(&key, &[root_a.clone()], &raw_after),
        HashSet::from(["$root:test".to_owned()])
    );

    // The bundled identity is provisional (it may be an edit event), so
    // overlay retains A until the exact event-cache aggregate validates B.
    super::seed_thread_summary_diff(&service, &key, &raw_diff);
    let mut overlaid_diff = raw_diff;
    overlay_thread_summary_diff(&service, &key, &mut overlaid_diff);
    let TimelineDiff::Set { item, .. } = &overlaid_diff else {
        panic!("expected root Set")
    };
    assert_eq!(
        item.thread_summary
            .as_ref()
            .and_then(|summary| summary.latest_event_id.as_deref()),
        Some("$reply-a:test")
    );

    let activity = service
        .lock()
        .expect("service lock")
        .activity_for_root(key.room_id(), "$root:test")
        .expect("tracked root");
    let refresh = service
        .lock()
        .expect("service lock")
        .schedule_aggregate_refresh_with_canonical_root(
            &activity,
            AggregateRefreshCause::CanonicalBatch,
            true,
            true,
            false,
        )
        .expect("aggregate refresh");
    assert!(matches!(
        service.lock().expect("service lock").complete_refresh(
            &refresh,
            Ok(
                crate::threads_list::ThreadRootProjectionRefreshResult::Aggregate(
                    AuthoritativeThreadAggregate {
                        latest_preview_formulas: Vec::new(),
                        reply_count: 2,
                        latest_event_id: Some("$reply-b:test".to_owned()),
                        latest_sender: Some("@b:test".to_owned()),
                        latest_sender_label: Some("B".to_owned()),
                        latest_body_preview: Some("B".to_owned()),
                        latest_timestamp_ms: Some(200),
                    },
                )
            ),
        ),
        crate::threads_list::ThreadRootProjectionCompletion::Updated(_)
    ));
    let mut validated_diff = TimelineDiff::Set {
        index: 0,
        item: root_b,
    };
    overlay_thread_summary_diff(&service, &key, &mut validated_diff);
    let TimelineDiff::Set { item, .. } = validated_diff else {
        panic!("expected validated root Set")
    };
    assert_eq!(
        item.thread_summary
            .as_ref()
            .and_then(|summary| summary.latest_event_id.as_deref()),
        Some("$reply-b:test")
    );
    assert_eq!(
        item.thread_summary
            .as_ref()
            .map(|summary| summary.reply_count),
        Some(2)
    );
}

#[tokio::test]
async fn canonical_completion_bypasses_a_full_room_mailbox_via_projection_watch() {
    let key = room_key();
    let (actor_tx, _actor_rx) = mpsc::channel(1);
    actor_tx
        .try_send(TimelineActorMessage::OwnReadReceiptChanged)
        .expect("fill ordinary Room actor mailbox");
    let (projection, projection_rx) = ThreadSummaryProjectionIngress::channel();
    let mut manager = live_tail_test_manager(HashMap::from([(
        key.clone(),
        TimelineActorHandle {
            tx: actor_tx,
            control_tx: None,
            thread_summary_projection: projection,
            position_rx: None,
            task: None,
            auxiliary_tasks: Vec::new(),
            subscription_generation: None,
            enqueue_context: None,
        },
    )]));
    let actor_generation = manager
        .timeline_actor_generations
        .activate_after_quiescence(&key)
        .await
        .generation;
    let activity = ThreadRootProjectionActivity {
        activity_preview_formulas: Vec::new(),
        room_id: key.room_id().to_owned(),
        root_event_id: "$root:test".to_owned(),
        activity_event_id: "$reply-b:test".to_owned(),
        activity_timestamp_ms: Some(200),
        activity_sender: Some("@b:test".to_owned()),
        activity_sender_label: Some("B".to_owned()),
        activity_body_preview: Some("B".to_owned()),
    };
    let refresh = {
        let mut service = manager
            .thread_root_projection_service
            .lock()
            .expect("service lock");
        assert!(matches!(
            service.observe(activity.clone()),
            ThreadRootProjectionDecision::StartFetch(_)
        ));
        service.set_canonical_root_event_ids(
            key.room_id(),
            &HashSet::from([activity.root_event_id.clone()]),
        );
        service
            .schedule_aggregate_refresh_with_canonical_root(
                &activity,
                AggregateRefreshCause::SelectedActivity,
                true,
                true,
                false,
            )
            .expect("canonical refresh")
    };
    manager.thread_root_projection_fetches.insert(
        activity.room_id.clone(),
        activity.root_event_id.clone(),
        actor_generation,
        Some(refresh.summary_revision),
        executor::spawn(async { std::future::pending::<()>().await }),
    );

    executor::timeout(
        Duration::from_millis(100),
        manager.handle_aggregate_refresh_finished(
            key,
            actor_generation,
            refresh,
            Ok(
                crate::threads_list::ThreadRootProjectionRefreshResult::Aggregate(
                    AuthoritativeThreadAggregate {
                        latest_preview_formulas: Vec::new(),
                        reply_count: 2,
                        latest_event_id: Some(activity.activity_event_id.clone()),
                        latest_sender: activity.activity_sender.clone(),
                        latest_sender_label: activity.activity_sender_label.clone(),
                        latest_body_preview: activity.activity_body_preview.clone(),
                        latest_timestamp_ms: activity.activity_timestamp_ms,
                    },
                ),
            ),
        ),
    )
    .await
    .expect("manager must not wait for ordinary Room actor capacity");
    let pending = projection_rx.borrow();
    let wake = pending
        .get(&activity.root_event_id)
        .expect("accepted canonical completion wake");
    assert!(matches!(
        wake,
        super::ThreadSummaryProjectionWake::Updated {
            activity_revision: 1,
            summary_revision: 1,
            ..
        }
    ));
}

#[tokio::test]
async fn actor_owner_generation_remains_monotonic_across_manager_gate_recreation() {
    let key = focused_key();
    let first_gate = TimelineActorGenerationGate::default();
    let first = first_gate.activate_after_quiescence(&key).await.generation;
    drop(first_gate);

    let replacement_gate = TimelineActorGenerationGate::default();
    let replacement = replacement_gate
        .activate_after_quiescence(&key)
        .await
        .generation;
    assert!(replacement > first);
}

#[tokio::test]
async fn stale_actor_generation_cannot_emit_any_timeline_event_after_replacement() {
    let key = room_key();
    let actor_generations = Arc::new(TimelineActorGenerationGate::default());
    let old_generation = actor_generations
        .activate_after_quiescence(&key)
        .await
        .generation;
    let old_lease = actor_generations
        .try_acquire(&key, old_generation)
        .expect("old actor lease");
    let replacement_gate = actor_generations.clone();
    let replacement_key = key.clone();
    let replacement = tokio::spawn(async move {
        replacement_gate
            .activate_after_quiescence(&replacement_key)
            .await
    });
    for _ in 0..10 {
        if actor_generations
            .try_acquire(&key, old_generation)
            .is_none()
        {
            break;
        }
        tokio::task::yield_now().await;
    }
    assert!(
        actor_generations
            .try_acquire(&key, old_generation)
            .is_none()
    );
    drop(old_lease);
    let new_generation = replacement.await.expect("replacement task").generation;

    let (event_tx, mut event_rx) = broadcast::channel(8);
    assert!(!emit_timeline_events_for_generation(
        &event_tx,
        &actor_generations,
        &key,
        old_generation,
        vec![TimelineEvent::ItemsUpdated {
            key: key.clone(),
            generation: TimelineGeneration(0),
            batch_id: TimelineBatchId(1),
            diffs: vec![TimelineDiff::PushBack {
                item: timeline_item("$old-diff:test", Some("old"), "@a:test", false),
            }],
        }],
    ));
    assert!(!emit_timeline_events_for_generation(
        &event_tx,
        &actor_generations,
        &key,
        old_generation,
        vec![TimelineEvent::InitialItems {
            request_id: None,
            cause_request_id: None,
            key: key.clone(),
            actor_generation: old_generation,
            generation: TimelineGeneration(0),
            items: vec![timeline_item(
                "$old-initial:test",
                Some("old"),
                "@a:test",
                false
            )],
        }],
    ));
    assert!(matches!(
        event_rx.try_recv(),
        Err(broadcast::error::TryRecvError::Empty)
    ));

    assert!(emit_timeline_events_for_generation(
        &event_tx,
        &actor_generations,
        &key,
        new_generation,
        vec![TimelineEvent::InitialItems {
            request_id: None,
            cause_request_id: None,
            key: key.clone(),
            actor_generation: new_generation,
            generation: TimelineGeneration(0),
            items: vec![timeline_item(
                "$new-initial:test",
                Some("new"),
                "@a:test",
                false
            )],
        }],
    ));
    assert!(matches!(
        event_rx.try_recv(),
        Ok(CoreEvent::Timeline(TimelineEvent::InitialItems { items, .. }))
            if items.iter().any(|item| timeline_item_event_id(item) == Some("$new-initial:test"))
    ));
    assert!(matches!(
        event_rx.try_recv(),
        Err(broadcast::error::TryRecvError::Empty)
    ));
}

fn timeline_message_item(event_id: &str, sender: &str) -> TimelineItem {
    TimelineItem {
        request_state: None,
        id: TimelineItemId::Event {
            event_id: event_id.to_owned(),
        },
        sender: Some(sender.to_owned()),
        sender_label: None,
        sender_avatar: None,
        body: Some("body".to_owned()),
        notice_i18n: None,
        notice_category: None,
        message_kind: Default::default(),
        spoiler_spans: Vec::new(),
        timestamp_ms: Some(1),
        in_reply_to_event_id: None,
        formatted: None,
        reply_quote: None,
        thread_root: None,
        thread_summary: None,
        media: None,
        poll: None,
        link_previews: None,
        remote_gifs: Vec::new(),
        link_ranges: Vec::new(),
        mentioned_user_ids: Vec::new(),
        mentions_room: false,
        reactions: Vec::new(),
        can_react: true,
        is_redacted: false,
        is_hidden: false,
        can_redact: false,
        is_edited: false,
        can_edit: false,
        actions: TimelineMessageActions::default(),
        send_state: None,
        unable_to_decrypt: None,
        display_metadata: None,
    }
}

fn thread_reply_item(event_id: &str, sender: &str, root_event_id: &str) -> TimelineItem {
    TimelineItem {
        thread_root: Some(root_event_id.to_owned()),
        ..timeline_message_item(event_id, sender)
    }
}

#[test]
fn old_root_reply_reaches_bounded_room_projection_hydration_without_pagination() {
    let mut reply = timeline_item(
        "$latest-reply:test",
        Some("new reply"),
        "@alice:test",
        false,
    );
    reply.timestamp_ms = Some(1_700_000_100_000);
    reply.thread_root = Some("$old-root:test".to_owned());

    let activity = thread_root_projection_activity_from_item("!room:test", &reply)
        .expect("a canonical Room reply must be observable for root hydration");
    assert_eq!(activity.root_event_id, "$old-root:test");
    assert_eq!(activity.activity_event_id, "$latest-reply:test");
    assert_eq!(activity.activity_timestamp_ms, Some(1_700_000_100_000));
}

#[tokio::test]
async fn root_projection_actions_wait_for_reducer_capacity_instead_of_dropping() {
    let (action_tx, mut action_rx) = mpsc::channel(1);
    action_tx
        .try_send(vec![AppAction::ThreadRootProjectionsCleared {
            room_id: "!already-buffered:test".to_owned(),
        }])
        .expect("fill the reducer channel");

    let reliable_tx = action_tx.clone();
    let delivery = tokio::spawn(async move {
        emit_app_action_reliable(
            &reliable_tx,
            AppAction::ThreadRootProjectionsCleared {
                room_id: "!must-arrive:test".to_owned(),
            },
        )
        .await
    });
    tokio::task::yield_now().await;
    assert!(
        !delivery.is_finished(),
        "the reliable sender must wait behind a full channel, not discard the projection transition"
    );
    let _ = action_rx.recv().await.expect("drain buffered action");
    assert!(delivery.await.expect("delivery task"));
    assert!(matches!(
        action_rx.recv().await,
        Some(actions) if matches!(
            actions.as_slice(),
            [AppAction::ThreadRootProjectionsCleared { room_id }]
                if room_id == "!must-arrive:test"
        )
    ));
}

#[tokio::test]
async fn root_projection_fetch_registry_aborts_room_workers_and_rejects_late_completion() {
    struct CancellationProbe(Option<tokio::sync::oneshot::Sender<()>>);

    impl Drop for CancellationProbe {
        fn drop(&mut self) {
            if let Some(tx) = self.0.take() {
                let _ = tx.send(());
            }
        }
    }

    let (cancelled_tx, cancelled_rx) = tokio::sync::oneshot::channel();
    let (started_tx, started_rx) = tokio::sync::oneshot::channel();
    let task = executor::spawn(async move {
        let _probe = CancellationProbe(Some(cancelled_tx));
        let _ = started_tx.send(());
        std::future::pending::<()>().await;
    });
    let mut registry = ThreadRootProjectionFetchRegistry::default();
    registry.insert(
        "!room:test".to_owned(),
        "$root:test".to_owned(),
        7,
        None,
        task,
    );
    started_rx
        .await
        .expect("worker must be in flight before cancellation");

    assert_eq!(registry.abort_room("!room:test").await, 1);
    tokio::time::timeout(Duration::from_secs(1), cancelled_rx)
        .await
        .expect("abort must end the in-flight hydration worker")
        .expect("worker cancellation probe should be delivered");
    assert!(
        !registry.take_completion("!room:test", "$root:test", 7, None),
        "a completion queued before unsubscribe must not publish a stale terminal state"
    );
}

#[tokio::test]
async fn aggregate_start_preserves_fetch_finished_worker_and_failed_hydration_terminal() {
    let server = MatrixMockServer::new().await;
    let client = server.client_builder().build().await;
    let session = Arc::new(koushi_sdk::MatrixClientSession::from_client_for_testing(
        client.clone(),
        koushi_state::SessionInfo {
            homeserver: server.server().uri(),
            user_id: client.user_id().expect("synthetic user id").to_string(),
            device_id: client.device_id().expect("synthetic device id").to_string(),
            authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
        },
    ));
    let key = room_key();
    let mut manager =
        live_tail_test_manager(HashMap::from([(key.clone(), test_timeline_actor_handle())]));
    manager.session = Some(session);
    let actor_generation = manager
        .timeline_actor_generations
        .activate_after_quiescence(&key)
        .await
        .generation;
    let activity = ThreadRootProjectionActivity {
        activity_preview_formulas: Vec::new(),
        room_id: key.room_id().to_owned(),
        root_event_id: "$failed-root:test".to_owned(),
        activity_event_id: "$reply:test".to_owned(),
        activity_timestamp_ms: Some(100),
        activity_sender: None,
        activity_sender_label: None,
        activity_body_preview: None,
    };
    let refresh = {
        let mut service = manager
            .thread_root_projection_service
            .lock()
            .expect("service lock");
        assert!(matches!(
            service.observe(activity.clone()),
            ThreadRootProjectionDecision::StartFetch(_)
        ));
        let refresh = service
            .schedule_aggregate_refresh(
                &activity,
                AggregateRefreshCause::InitialHydration,
                true,
                false,
            )
            .expect("initial aggregate refresh");
        service.mark_failed(&activity, OperationFailureKind::NotFound);
        refresh
    };

    // FetchFinished has removed hydration and started this exact aggregate
    // worker before the original StartAggregateRefresh reaches the FIFO.
    manager.thread_root_projection_fetches.insert(
        activity.room_id.clone(),
        activity.root_event_id.clone(),
        actor_generation,
        None,
        executor::spawn(async { std::future::pending::<()>().await }),
    );
    assert!(manager.thread_root_projection_fetches.take_completion(
        &activity.room_id,
        &activity.root_event_id,
        actor_generation,
        None,
    ));
    manager.thread_root_projection_fetches.insert(
        activity.room_id.clone(),
        activity.root_event_id.clone(),
        actor_generation,
        Some(refresh.summary_revision),
        executor::spawn(async { std::future::pending::<()>().await }),
    );
    assert!(manager.thread_root_projection_fetches.contains_aggregate(
        &activity.room_id,
        &activity.root_event_id,
        actor_generation,
        refresh.summary_revision,
    ));

    manager
        .handle_aggregate_refresh_start(key.clone(), actor_generation, None, vec![refresh.clone()])
        .await;
    assert!(manager.thread_root_projection_fetches.contains_aggregate(
        &activity.room_id,
        &activity.root_event_id,
        actor_generation,
        refresh.summary_revision,
    ));
    assert!(!manager.thread_root_projection_fetches.contains_hydration(
        &activity.room_id,
        &activity.root_event_id,
        actor_generation,
    ));

    assert!(manager.thread_root_projection_fetches.take_completion(
        &activity.room_id,
        &activity.root_event_id,
        actor_generation,
        Some(refresh.summary_revision),
    ));
    assert!(matches!(
        manager
            .thread_root_projection_service
            .lock()
            .expect("service lock")
            .complete_refresh(&refresh, Err(OperationFailureKind::Network)),
        crate::threads_list::ThreadRootProjectionCompletion::Updated(record)
            if record.failure_kind() == Some(OperationFailureKind::Network)
    ));
    assert!(
        !manager
            .thread_root_projection_service
            .lock()
            .expect("service lock")
            .has_pending_attempt(&activity)
    );
    manager
        .handle_aggregate_refresh_start(key, actor_generation, None, vec![refresh])
        .await;
    assert!(!manager.thread_root_projection_fetches.contains_hydration(
        &activity.room_id,
        &activity.root_event_id,
        actor_generation,
    ));
}

#[test]
fn loaded_old_root_raw_event_projects_renderable_snapshot_with_latest_activity_identity() {
    let activity = ThreadRootProjectionActivity {
        activity_preview_formulas: Vec::new(),
        room_id: "!room:test".to_owned(),
        root_event_id: "$old-root:test".to_owned(),
        activity_event_id: "$latest-reply:test".to_owned(),
        activity_timestamp_ms: Some(1_700_000_100_000),
        activity_sender: Some("@latest:test".to_owned()),
        activity_sender_label: Some("Latest".to_owned()),
        activity_body_preview: Some("live reply preview".to_owned()),
    };
    let raw = serde_json::json!({
            "type": "m.room.message",
            "event_id": "$old-root:test",
            "sender": "@alice:test",
            "origin_server_ts": 1_700_000_000_000_u64,
            "content": { "msgtype": "m.text", "body": "old root body" },
            "unsigned": {
                "m.relations": {
                    "m.thread": {
                        "count": 3,
                        "latest_event": {
                            "event_id": "$stale-latest:test",
                            "sender": "@bob:test",
                            "origin_server_ts": 1_700_000_050_000_u64,
                            "content": {
                                "body": "stale secret",
                                "format": "org.matrix.custom.html",
                                "formatted_body": "stale <span data-mx-spoiler>secret</span>"
                            }
                    }
                }
            }
        }
    });

    let item = thread_root_projection_item_from_raw(&room_key(), None, &activity, raw)
        .expect("valid loaded root must yield a renderable snapshot");
    assert_eq!(timeline_item_event_id(&item), Some("$old-root:test"));
    assert_eq!(item.body.as_deref(), Some("old root body"));
    assert_eq!(item.timestamp_ms, Some(1_700_000_000_000));
    assert_eq!(item.thread_root, None);
    assert_eq!(
        item.thread_summary
            .as_ref()
            .and_then(|summary| summary.latest_event_id.as_deref()),
        Some("$stale-latest:test"),
        "raw bundled relation data is only provisional before Task A resolution"
    );
    assert_eq!(
        item.thread_summary
            .as_ref()
            .map(|summary| summary.reply_count),
        Some(3)
    );

    assert_eq!(
        item.thread_summary
            .as_ref()
            .unwrap()
            .latest_body_preview
            .as_deref(),
        Some("stale █████")
    );

    let authoritative = thread_root_item_with_authoritative_aggregate(
        &item,
        &AuthoritativeThreadAggregate {
            latest_preview_formulas: Vec::new(),
            reply_count: 4,
            latest_event_id: Some(activity.activity_event_id.clone()),
            latest_sender: activity.activity_sender.clone(),
            latest_sender_label: activity.activity_sender_label.clone(),
            latest_body_preview: activity.activity_body_preview.clone(),
            latest_timestamp_ms: activity.activity_timestamp_ms,
        },
    );
    assert_eq!(
        authoritative
            .thread_summary
            .as_ref()
            .and_then(|summary| summary.latest_event_id.as_deref()),
        Some("$latest-reply:test")
    );
    assert_eq!(
        authoritative
            .thread_summary
            .as_ref()
            .map(|summary| summary.reply_count),
        Some(4)
    );
}

#[test]
fn loaded_old_root_raw_latest_preview_hides_plain_spoiler() {
    let activity = ThreadRootProjectionActivity {
        activity_preview_formulas: Vec::new(),
        room_id: "!room:test".to_owned(),
        root_event_id: "$old-root:test".to_owned(),
        activity_event_id: "$latest-reply:test".to_owned(),
        activity_timestamp_ms: Some(1_700_000_100_000),
        activity_sender: Some("@latest:test".to_owned()),
        activity_sender_label: Some("Latest".to_owned()),
        activity_body_preview: Some("live reply preview".to_owned()),
    };
    let raw = serde_json::json!({
            "type": "m.room.message",
            "event_id": "$old-root:test",
            "sender": "@alice:test",
            "origin_server_ts": 1_700_000_000_000_u64,
            "content": { "msgtype": "m.text", "body": "Winner: ||Team Blue||." },
            "unsigned": {
                "m.relations": {
                    "m.thread": {
                        "count": 1,
                        "latest_event": {
                            "event_id": "$stale-latest:test",
                            "sender": "@bob:test",
                            "origin_server_ts": 1_700_000_050_000_u64,
                            "content": { "msgtype": "m.text", "body": "Winner: ||Team Blue||." }
                        }
                    }
                }
            }
        }
    );

    let item = thread_root_projection_item_from_raw(&room_key(), None, &activity, raw)
        .expect("valid loaded root must yield a renderable snapshot");
    assert_eq!(
        item.thread_summary
            .as_ref()
            .and_then(|summary| summary.latest_body_preview.as_deref()),
        Some("Winner: █████.")
    );
}

#[test]
fn loaded_old_root_reuses_message_projection_for_formatted_spoiler_and_media_content() {
    let activity = ThreadRootProjectionActivity {
        activity_preview_formulas: Vec::new(),
        room_id: "!room:test".to_owned(),
        root_event_id: "$old-root:test".to_owned(),
        activity_event_id: "$latest-reply:test".to_owned(),
        activity_timestamp_ms: Some(1_700_000_100_000),
        activity_sender: Some("@latest:test".to_owned()),
        activity_sender_label: Some("Latest".to_owned()),
        activity_body_preview: Some("live reply preview".to_owned()),
    };
    let raw = serde_json::json!({
            "event_id": "$old-root:test",
            "sender": "@alice:test",
            "origin_server_ts": 1_700_000_000_000u64,
            "type": "m.room.message",
            "content": {
                "msgtype": "m.image",
                "body": "caption ||secret||",
                "filename": "image.png",
                "format": "org.matrix.custom.html",
                "formatted_body": "<strong>caption</strong> <span data-mx-spoiler=\"reason\">secret</span>",
                "url": "mxc://test/media",
                "info": {
                    "mimetype": "image/png",
                    "size": 42,
                    "w": 640,
                    "h": 480
            }
        }
    });

    let item = thread_root_projection_item_from_raw(&room_key(), None, &activity, raw)
        .expect("loaded image root must keep normal render fields");

    assert_eq!(
        item.formatted
            .as_ref()
            .map(|formatted| formatted.plain_text.as_str()),
        Some("caption secret")
    );
    assert!(
        item.spoiler_spans
            .iter()
            .any(|span| span.reason.as_deref() == Some("reason"))
    );
    let media = item
        .media
        .expect("image root must retain media renderer data");
    assert_eq!(media.kind, TimelineMediaKind::Image);
    assert_eq!(media.source.mxc_uri, "mxc://test/media");
    assert_eq!(media.width, Some(640));
    assert_eq!(media.height, Some(480));
}

#[test]
fn loaded_old_root_reuses_message_projection_for_file_audio_and_sticker_content() {
    let activity = ThreadRootProjectionActivity {
        activity_preview_formulas: Vec::new(),
        room_id: "!room:test".to_owned(),
        root_event_id: "$old-root:test".to_owned(),
        activity_event_id: "$latest-reply:test".to_owned(),
        activity_timestamp_ms: Some(1_700_000_100_000),
        activity_sender: Some("@latest:test".to_owned()),
        activity_sender_label: Some("Latest".to_owned()),
        activity_body_preview: Some("live reply preview".to_owned()),
    };

    let file = thread_root_projection_item_from_raw(
        &room_key(),
        None,
        &activity,
        serde_json::json!({
                "event_id": "$old-root:test",
                "sender": "@alice:test",
                "origin_server_ts": 1_700_000_000_000u64,
                "type": "m.room.message",
                "content": {
                    "msgtype": "m.file", "body": "report.pdf", "url": "mxc://test/file",
                    "filename": "report.pdf", "info": { "mimetype": "application/pdf", "size": 4 }
            }
        }),
    )
    .expect("loaded file root should use the standard file projection");
    assert_eq!(
        file.media.as_ref().map(|media| media.kind),
        Some(TimelineMediaKind::File)
    );
    assert_eq!(
        file.media.as_ref().map(|media| media.filename.as_str()),
        Some("report.pdf")
    );

    let audio = thread_root_projection_item_from_raw(
        &room_key(),
        None,
        &activity,
        serde_json::json!({
                "event_id": "$old-root:test",
                "sender": "@alice:test",
                "origin_server_ts": 1_700_000_000_000u64,
                "type": "m.room.message",
                "content": {
                    "msgtype": "m.audio", "body": "voice.ogg", "url": "mxc://test/audio",
                    "info": { "mimetype": "audio/ogg", "size": 4 }
            }
        }),
    )
    .expect("loaded audio root should use the standard audio projection");
    assert_eq!(
        audio.media.as_ref().map(|media| media.kind),
        Some(TimelineMediaKind::Audio)
    );

    let sticker = thread_root_projection_item_from_raw(
        &room_key(),
        None,
        &activity,
        serde_json::json!({
                "event_id": "$old-root:test",
                "sender": "@alice:test",
                "origin_server_ts": 1_700_000_000_000u64,
                "type": "m.sticker",
                "content": {
                    "body": "party", "url": "mxc://test/sticker",
                    "info": { "mimetype": "image/png" }
            }
        }),
    )
    .expect("loaded sticker root should use the standard sticker projection");
    assert_eq!(sticker.body.as_deref(), Some("party"));
}

#[test]
fn loaded_old_root_captionless_media_is_editable_only_for_own_unredacted_items() {
    use matrix_sdk::ruma::user_id;

    let own = user_id!("@alice:test");
    let other = user_id!("@bob:test");
    let activity = ThreadRootProjectionActivity {
        activity_preview_formulas: Vec::new(),
        room_id: "!room:test".to_owned(),
        root_event_id: "$captionless-root:test".to_owned(),
        activity_event_id: "$latest-reply:test".to_owned(),
        activity_timestamp_ms: Some(1_700_000_100_000),
        activity_sender: Some("@latest:test".to_owned()),
        activity_sender_label: Some("Latest".to_owned()),
        activity_body_preview: Some("live reply preview".to_owned()),
    };

    for msgtype in ["m.image", "m.video", "m.audio", "m.file"] {
        for encrypted in [false, true] {
            let source = if encrypted {
                serde_json::json!({
                    "file": {
                        "url": format!("mxc://test/{msgtype}-encrypted"),
                        "key": {
                            "kty": "oct", "key_ops": ["decrypt", "encrypt"], "alg": "A256CTR",
                            "k": "b50ACIv6LMn9AfMCFD1POJI_UAFWIclxAN1kWrEO2X8", "ext": true
                        },
                        "iv": "AK1wyzigZtQAAAABAAAAKA",
                        "hashes": { "sha256": "/NogKqW5bz/m8xHgFiH5haFGjCNVmUIPLzfvOhHdrxY" },
                        "v": "v2"
                    }
                })
            } else {
                serde_json::json!({ "url": format!("mxc://test/{msgtype}-plain") })
            };
            let mut content = serde_json::json!({
                "msgtype": msgtype,
                "body": "attachment.bin",
                "filename": "attachment.bin",
                "info": { "mimetype": "application/octet-stream", "size": 42 }
            });
            content
                .as_object_mut()
                .expect("content object")
                .extend(source.as_object().expect("source object").clone());
            let raw = serde_json::json!({
                "event_id": "$captionless-root:test",
                "sender": own.as_str(),
                "origin_server_ts": 1_700_000_000_000u64,
                "type": "m.room.message",
                "content": content
            });
            let label = format!("{msgtype} encrypted={encrypted}");

            let item = thread_root_projection_item_from_raw(
                &room_key(),
                Some(own),
                &activity,
                raw.clone(),
            )
            .expect("loaded media root");
            assert!(item.can_edit, "{label}: own captionless media is editable");
            assert!(
                item.body.is_none(),
                "{label}: captionless media has no body to prefill"
            );
            assert!(
                item.actions.editable_document.is_none(),
                "{label}: edit box opens empty rather than with the filename"
            );
            assert!(item.media.is_some(), "{label}: media projection is present");

            let other_item = thread_root_projection_item_from_raw(
                &room_key(),
                Some(other),
                &activity,
                raw.clone(),
            )
            .expect("other loaded media root");
            assert!(
                !other_item.can_edit,
                "{label}: other people's media stays non-editable"
            );

            let mut redacted = raw;
            redacted["unsigned"] = serde_json::json!({ "redacted_because": {} });
            let redacted_item =
                thread_root_projection_item_from_raw(&room_key(), Some(own), &activity, redacted)
                    .expect("redacted loaded media root");
            assert!(
                !redacted_item.can_edit,
                "{label}: redacted media stays non-editable"
            );
        }
    }

    let state_root = thread_root_projection_item_from_raw(
        &room_key(),
        Some(own),
        &activity,
        serde_json::json!({
            "event_id": "$captionless-root:test",
            "sender": own.as_str(),
            "origin_server_ts": 1_700_000_000_000u64,
            "type": "m.room.name",
            "content": { "name": "Room" }
        }),
    )
    .expect("loaded state root");
    assert!(
        !state_root.can_edit,
        "a non-media root without an editable body stays non-editable"
    );
}

#[test]
fn cached_root_relations_project_reactions_without_network_or_unrelated_targets() {
    let relations = vec![
        serde_json::json!({
                "event_id": "$reaction-a:test", "sender": "@alice:test", "type": "m.reaction",
                "content": { "m.relates_to": { "rel_type": "m.annotation", "event_id": "$old-root:test", "key": "👍" } }
        }),
        serde_json::json!({
                "event_id": "$reaction-b:test", "sender": "@me:test", "type": "m.reaction",
                "content": { "m.relates_to": { "rel_type": "m.annotation", "event_id": "$old-root:test", "key": "👍" } }
        }),
        serde_json::json!({
                "event_id": "$different-target:test", "sender": "@eve:test", "type": "m.reaction",
                "content": { "m.relates_to": { "rel_type": "m.annotation", "event_id": "$other-root:test", "key": "👍" } }
        }),
    ];
    let own_user_id = matrix_sdk::ruma::UserId::parse("@me:test").expect("valid own user");

    let reactions = reaction_groups_from_cached_relation_events(
        relations,
        "$old-root:test",
        Some(own_user_id.as_ref()),
    );

    assert_eq!(reactions.len(), 1);
    assert_eq!(reactions[0].key, "👍");
    assert_eq!(reactions[0].count, 2);
    assert!(reactions[0].reacted_by_me);
    assert_eq!(
        reactions[0].my_reaction_event_id.as_deref(),
        Some("$reaction-b:test")
    );
}

#[test]
fn thread_summary_projection_preserves_ready_latest_event_id() {
    use matrix_sdk::ruma::{MilliSecondsSinceUnixEpoch, OwnedEventId};
    use matrix_sdk_ui::timeline::{EmbeddedEvent, MsgLikeContent, ThreadSummary};

    let latest_event_id = OwnedEventId::try_from("$latest-thread-reply:test").expect("event id");
    let summary = ThreadSummary {
        latest_event: TimelineDetails::Ready(Box::new(EmbeddedEvent {
            content: TimelineItemContent::MsgLike(MsgLikeContent::redacted()),
            sender: OwnedUserId::try_from("@latest:test").expect("user id"),
            sender_profile: TimelineDetails::Unavailable,
            timestamp: MilliSecondsSinceUnixEpoch(uint!(42)),
            identifier: TimelineEventItemId::EventId(latest_event_id.clone()),
        })),
        num_replies: 1,
    };

    let dto = thread_summary_from_sdk(summary);

    assert_eq!(
        dto.latest_event_id.as_deref(),
        Some(latest_event_id.as_str())
    );
}

#[test]
fn encrypted_thread_reply_relation_is_recovered_from_original_json() {
    let original_json = serde_json::json!({
            "content": {
                "algorithm": "m.megolm.v1.aes-sha2",
                "ciphertext": "ciphertext",
                "m.relates_to": {
                    "rel_type": "m.thread",
                    "event_id": "$thread-root:test",
                    "m.in_reply_to": {
                        "event_id": "$reply-target:test"
                },
                    "is_falling_back": true
            },
                "session_id": "session"
        },
            "event_id": "$thread-reply:test",
            "type": "m.room.encrypted"
    });

    assert_eq!(
        thread_root_from_original_json(&original_json).as_deref(),
        Some("$thread-root:test")
    );
}

#[test]
fn megolm_session_fingerprint_is_stable_compact_and_distinguishes_rotation() {
    let first = megolm_session_fingerprint("AbCdEfGhIjKlMnOpQrStUvWxYz0123456789");
    let same = megolm_session_fingerprint("AbCdEfGhIjKlMnOpQrStUvWxYz0123456789");
    let rotated = megolm_session_fingerprint("ZyXwVuTsRqPoNmLkJiHgFeDcBa9876543210");

    assert_eq!(first, "AbCdEfGhIjKl");
    assert_eq!(first, same);
    assert_ne!(first, rotated);
}

#[test]
fn room_timeline_keeps_renderable_thread_messages_visible() {
    let key = room_key();

    assert!(!timeline_item_should_be_hidden_for_key(
        &key,
        true,
        false,
        Some("$thread-root:test")
    ));
}

#[test]
fn thread_root_activity_requires_shared_attention_eligibility() {
    let mut item = timeline_item("$reply:test", Some("reply"), "@alice:test", false);
    item.thread_root = Some("$root:test".to_owned());
    item.is_redacted = true;
    assert!(thread_root_projection_activity_from_item("!r:test", &item).is_none());

    item.is_redacted = false;
    item.is_hidden = true;
    assert!(thread_root_projection_activity_from_item("!r:test", &item).is_none());
}

#[test]
fn thread_attention_does_not_count_root_or_hydrated_history_pushed_back() {
    let key = thread_key();
    let own_user_id = "@me:test";
    let items = vec![
        timeline_message_item("$root:test", "@alice:test"),
        thread_reply_item("$historical:test", "@bob:test", "$root:test"),
    ];
    let tracker = ThreadAttentionTracker::hydrate(
        &key,
        &items,
        Some(own_user_id),
        Some("$historical:test".to_owned()),
    );

    assert_eq!(tracker.counts, ThreadAttentionCounters::default());
}

#[test]
fn thread_attention_hydration_uses_visible_authoritative_receipt_baseline() {
    let key = thread_key();
    let items = vec![
        thread_reply_item("$read:test", "@alice:test", "$root:test"),
        thread_reply_item("$unread:test", "@bob:test", "$root:test"),
    ];

    let tracker = ThreadAttentionTracker::hydrate(
        &key,
        &items,
        Some("@me:test"),
        Some("$read:test".to_owned()),
    );

    assert_eq!(tracker.counts.notification_count, 1);
    assert_eq!(tracker.counts.live_event_marker_count, 1);
}

#[test]
fn thread_attention_prunes_redacted_reply_before_replay() {
    let key = thread_key();
    let mut tracker = ThreadAttentionTracker::hydrate(&key, &[], Some("@me:test"), None);
    let live = thread_reply_item("$live-redaction:test", "@bob:test", "$root:test");
    assert!(
        tracker
            .reconcile(
                &key,
                std::slice::from_ref(&live),
                Some("@me:test"),
                ThreadAttentionObservation::Live,
            )
            .is_some()
    );
    assert_eq!(tracker.counts.notification_count, 1);

    let mut redacted = live.clone();
    redacted.is_redacted = true;
    let provenance = ThreadAttentionBatchProvenance::from_timeline_items(
        std::slice::from_ref(&redacted),
        ThreadAttentionObservation::Replay,
    );
    assert_eq!(
        tracker.reconcile_batch(
            &key,
            std::slice::from_ref(&redacted),
            Some("@me:test"),
            &provenance,
        ),
        Some(AppAction::ThreadAttentionUpdated {
            room_id: "!r:test".to_owned(),
            root_event_id: "$root:test".to_owned(),
            notification_count: 0,
            highlight_count: 0,
            live_event_marker_count: 0,
        })
    );
    assert_eq!(tracker.counts.notification_count, 0);
    assert_eq!(
        tracker.reconcile(
            &key,
            std::slice::from_ref(&redacted),
            Some("@me:test"),
            ThreadAttentionObservation::Replay,
        ),
        None
    );
}

#[test]
fn thread_attention_acknowledge_prunes_hidden_reply_without_reconcile() {
    let key = thread_key();
    let mut tracker = ThreadAttentionTracker::hydrate(&key, &[], Some("@me:test"), None);
    let live = thread_reply_item("$live-hidden:test", "@bob:test", "$root:test");
    assert!(
        tracker
            .reconcile(
                &key,
                std::slice::from_ref(&live),
                Some("@me:test"),
                ThreadAttentionObservation::Live,
            )
            .is_some()
    );
    let mut hidden = live;
    hidden.is_hidden = true;

    assert_eq!(
        tracker.acknowledge(
            &key,
            std::slice::from_ref(&hidden),
            "$outside:test".to_owned()
        ),
        Some(AppAction::ThreadAttentionUpdated {
            room_id: "!r:test".to_owned(),
            root_event_id: "$root:test".to_owned(),
            notification_count: 0,
            highlight_count: 0,
            live_event_marker_count: 0,
        })
    );
}

#[test]
fn thread_attention_counts_one_live_remote_reply_and_deduplicates_replay() {
    let key = thread_key();
    let own_user_id = "@me:test";
    let mut items = vec![thread_reply_item(
        "$baseline:test",
        "@alice:test",
        "$root:test",
    )];
    let mut tracker = ThreadAttentionTracker::hydrate(
        &key,
        &items,
        Some(own_user_id),
        Some("$baseline:test".to_owned()),
    );

    let mut local_echo = thread_reply_item("$unused:test", own_user_id, "$root:test");
    local_echo.id = TimelineItemId::Transaction {
        transaction_id: "txn-own".to_owned(),
    };
    items.extend([
        local_echo,
        thread_reply_item("$own-remote:test", own_user_id, "$root:test"),
        thread_reply_item("$live:test", "@bob:test", "$root:test"),
    ]);

    assert_eq!(
        tracker.reconcile(
            &key,
            &items,
            Some(own_user_id),
            ThreadAttentionObservation::Live,
        ),
        Some(AppAction::ThreadAttentionUpdated {
            room_id: "!r:test".to_owned(),
            root_event_id: "$root:test".to_owned(),
            notification_count: 1,
            highlight_count: 0,
            live_event_marker_count: 1,
        })
    );
    assert_eq!(
        tracker.reconcile(
            &key,
            &items,
            Some(own_user_id),
            ThreadAttentionObservation::Replay,
        ),
        None,
        "the same stable event must not increment after reconnect/replay"
    );
    assert_eq!(tracker.counts.notification_count, 1);
}

#[test]
fn live_encrypted_reply_counts_when_a_later_set_becomes_renderable() {
    let key = thread_key();
    let own_user_id = "@me:test";
    let mut unavailable = thread_reply_item("$encrypted-live:test", "@bob:test", "$root:test");
    unavailable.body = None;
    unavailable.media = None;
    let mut tracker = ThreadAttentionTracker::hydrate(&key, &[], Some(own_user_id), None);

    let unavailable_provenance = ThreadAttentionBatchProvenance::from_timeline_items(
        std::slice::from_ref(&unavailable),
        ThreadAttentionObservation::Live,
    );
    assert_eq!(
        tracker.reconcile_batch(
            &key,
            std::slice::from_ref(&unavailable),
            Some(own_user_id),
            &unavailable_provenance,
        ),
        None
    );

    let unrelated = thread_reply_item("$unrelated:test", "@alice:test", "$other-root:test");
    let unrelated_provenance = ThreadAttentionBatchProvenance::from_timeline_items(
        std::slice::from_ref(&unrelated),
        ThreadAttentionObservation::Live,
    );
    assert_eq!(
        tracker.reconcile_batch(
            &key,
            &[unavailable, unrelated],
            Some(own_user_id),
            &unrelated_provenance,
        ),
        None,
        "an unrelated batch must not absorb the pending live encrypted event"
    );

    let renderable = thread_reply_item("$encrypted-live:test", "@bob:test", "$root:test");
    let renderable_provenance = ThreadAttentionBatchProvenance::from_timeline_items(
        std::slice::from_ref(&renderable),
        ThreadAttentionObservation::Live,
    );
    assert_eq!(
        tracker.reconcile_batch(
            &key,
            &[renderable],
            Some(own_user_id),
            &renderable_provenance,
        ),
        Some(AppAction::ThreadAttentionUpdated {
            room_id: "!r:test".to_owned(),
            root_event_id: "$root:test".to_owned(),
            notification_count: 1,
            highlight_count: 0,
            live_event_marker_count: 1,
        })
    );
}

#[test]
fn thread_attention_backfill_reset_and_other_roots_do_not_increment() {
    let key = thread_key();
    let own_user_id = "@me:test";
    let mut tracker = ThreadAttentionTracker::hydrate(&key, &[], Some(own_user_id), None);
    let other_root = thread_reply_item("$other:test", "@alice:test", "$other-root:test");
    let historical = thread_reply_item("$old:test", "@bob:test", "$root:test");

    assert_eq!(
        tracker.reconcile(
            &key,
            std::slice::from_ref(&historical),
            Some(own_user_id),
            ThreadAttentionObservation::Backfill,
        ),
        None
    );
    assert_eq!(
        tracker.reconcile(
            &key,
            &[historical, other_root],
            Some(own_user_id),
            ThreadAttentionObservation::Replay,
        ),
        None
    );
    assert_eq!(tracker.counts, ThreadAttentionCounters::default());

    let receipt = thread_reply_item("$visible-read:test", own_user_id, "$root:test");
    let after_receipt = thread_reply_item("$historical-after:test", "@bob:test", "$root:test");
    let mut tracker = ThreadAttentionTracker::hydrate(
        &key,
        std::slice::from_ref(&receipt),
        Some(own_user_id),
        Some("$visible-read:test".to_owned()),
    );
    assert_eq!(
        tracker.reconcile(
            &key,
            &[receipt, after_receipt],
            Some(own_user_id),
            ThreadAttentionObservation::Backfill,
        ),
        None,
        "ordinary pagination never manufactures attention"
    );
    assert_eq!(tracker.counts, ThreadAttentionCounters::default());
}

#[test]
fn delayed_pagination_batch_does_not_become_live_after_task_completion() {
    let key = thread_key();
    let own_user_id = "@me:test";
    let historical = thread_reply_item("$old-delayed:test", "@bob:test", "$root:test");
    let mut tracker = ThreadAttentionTracker::hydrate(&key, &[], Some(own_user_id), None);

    // Reproduce the actor race reported by independent review: the SDK
    // pagination call has completed and cleared ambient task state before
    // its separately relayed PushBack batch reaches the actor.
    let delayed_pagination_provenance = ThreadAttentionBatchProvenance::from_timeline_items(
        std::slice::from_ref(&historical),
        ThreadAttentionObservation::Backfill,
    );

    assert_eq!(
        tracker.reconcile_batch(
            &key,
            std::slice::from_ref(&historical),
            Some(own_user_id),
            &delayed_pagination_provenance,
        ),
        None,
        "pagination provenance must travel with the delayed batch"
    );
    assert_eq!(tracker.counts, ThreadAttentionCounters::default());
}

#[test]
fn sdk_event_origin_is_the_relay_batch_attention_provenance() {
    assert_eq!(
        thread_attention_observation_from_event_origin(Some(EventItemOrigin::Sync)),
        ThreadAttentionObservation::Live
    );
    assert_eq!(
        thread_attention_observation_from_event_origin(Some(EventItemOrigin::Pagination)),
        ThreadAttentionObservation::Backfill
    );
    assert_eq!(
        thread_attention_observation_from_event_origin(Some(EventItemOrigin::Cache)),
        ThreadAttentionObservation::Replay
    );
    assert_eq!(
        thread_attention_observation_from_event_origin(None),
        ThreadAttentionObservation::Replay,
        "unknown and delayed hydration must be conservative"
    );
}

#[test]
fn thread_attention_trackers_do_not_contaminate_different_threads() {
    let first_key = thread_key();
    let second_key = TimelineKey {
        account_key: first_key.account_key.clone(),
        kind: TimelineKind::Thread {
            room_id: "!r:test".to_owned(),
            root_event_id: "$second-root:test".to_owned(),
        },
    };
    let first_live = thread_reply_item("$first-live:test", "@alice:test", "$root:test");
    let mut first = ThreadAttentionTracker::hydrate(&first_key, &[], Some("@me:test"), None);
    let mut second = ThreadAttentionTracker::hydrate(&second_key, &[], Some("@me:test"), None);

    assert!(
        first
            .reconcile(
                &first_key,
                std::slice::from_ref(&first_live),
                Some("@me:test"),
                ThreadAttentionObservation::Live,
            )
            .is_some()
    );
    assert_eq!(
        second.reconcile(
            &second_key,
            &[first_live],
            Some("@me:test"),
            ThreadAttentionObservation::Live,
        ),
        None
    );
    assert_eq!(first.counts.notification_count, 1);
    assert_eq!(second.counts.notification_count, 0);
}

#[test]
fn thread_attention_acknowledgement_clears_without_changing_total_reply_count() {
    let key = thread_key();
    let own_user_id = "@me:test";
    let mut root = timeline_message_item("$root:test", "@alice:test");
    root.thread_summary = Some(ThreadSummaryDto {
        latest_preview_formulas: Vec::new(),
        reply_count: 2,
        unread_count: 0,
        latest_event_id: Some("$live:test".to_owned()),
        latest_sender: Some("@bob:test".to_owned()),
        latest_sender_label: Some("Bob".to_owned()),
        latest_body_preview: Some("preview".to_owned()),
        latest_timestamp_ms: Some(2),
    });
    let items = vec![
        root,
        thread_reply_item("$baseline:test", "@alice:test", "$root:test"),
        thread_reply_item("$live:test", "@bob:test", "$root:test"),
    ];
    let mut tracker = ThreadAttentionTracker::hydrate(
        &key,
        &items[..2],
        Some(own_user_id),
        Some("$baseline:test".to_owned()),
    );
    let _ = tracker.reconcile(
        &key,
        &items,
        Some(own_user_id),
        ThreadAttentionObservation::Live,
    );

    assert_eq!(tracker.counts.notification_count, 1);
    assert_eq!(items[0].thread_summary.as_ref().unwrap().reply_count, 2);
    assert_eq!(
        tracker.acknowledge(&key, &items, "$outside-window:test".to_owned()),
        Some(AppAction::ThreadAttentionUpdated {
            room_id: "!r:test".to_owned(),
            root_event_id: "$root:test".to_owned(),
            notification_count: 1,
            highlight_count: 0,
            live_event_marker_count: 1,
        }),
        "an out-of-window receipt must not guess the relative ordering"
    );
    assert_eq!(
        tracker.acknowledge(&key, &items, "$live:test".to_owned()),
        Some(AppAction::ThreadAttentionUpdated {
            room_id: "!r:test".to_owned(),
            root_event_id: "$root:test".to_owned(),
            notification_count: 0,
            highlight_count: 0,
            live_event_marker_count: 0,
        })
    );
    assert_eq!(items[0].thread_summary.as_ref().unwrap().reply_count, 2);
}

#[test]
fn visible_receipt_prunes_attention_preserved_while_it_was_outside_the_window() {
    let key = thread_key();
    let own_user_id = "@me:test";
    let live = thread_reply_item("$live-before-receipt:test", "@bob:test", "$root:test");
    let mut tracker = ThreadAttentionTracker::hydrate(&key, &[], Some(own_user_id), None);
    let _ = tracker.reconcile(
        &key,
        std::slice::from_ref(&live),
        Some(own_user_id),
        ThreadAttentionObservation::Live,
    );
    assert_eq!(tracker.counts.notification_count, 1);
    let _ = tracker.acknowledge(
        &key,
        std::slice::from_ref(&live),
        "$later-receipt:test".to_owned(),
    );
    assert_eq!(tracker.counts.notification_count, 1);

    let receipt = thread_reply_item("$later-receipt:test", own_user_id, "$root:test");
    let expanded = vec![live, receipt];
    assert_eq!(
        tracker.reconcile(
            &key,
            &expanded,
            Some(own_user_id),
            ThreadAttentionObservation::Backfill,
        ),
        Some(AppAction::ThreadAttentionUpdated {
            room_id: "!r:test".to_owned(),
            root_event_id: "$root:test".to_owned(),
            notification_count: 0,
            highlight_count: 0,
            live_event_marker_count: 0,
        })
    );
}

#[test]
fn recovery_counts_first_seen_unread_reply_after_visible_receipt() {
    let key = thread_key();
    let own_user_id = "@me:test";
    let receipt = thread_reply_item("$read-before-overflow:test", own_user_id, "$root:test");
    let unread = thread_reply_item("$missed-during-overflow:test", "@bob:test", "$root:test");
    let mut tracker = ThreadAttentionTracker::hydrate(
        &key,
        std::slice::from_ref(&receipt),
        Some(own_user_id),
        Some("$read-before-overflow:test".to_owned()),
    );

    assert_eq!(
        tracker.reconcile(
            &key,
            &[receipt, unread],
            Some(own_user_id),
            ThreadAttentionObservation::Replay,
        ),
        Some(AppAction::ThreadAttentionUpdated {
            room_id: "!r:test".to_owned(),
            root_event_id: "$root:test".to_owned(),
            notification_count: 1,
            highlight_count: 0,
            live_event_marker_count: 1,
        })
    );
}

#[test]
fn successful_receipt_uses_newest_provable_canonical_boundary() {
    let items = vec![
        thread_reply_item("$old-read:test", "@me:test", "$root:test"),
        thread_reply_item("$requested-read:test", "@me:test", "$root:test"),
        thread_reply_item("$newer-device-read:test", "@me:test", "$root:test"),
    ];

    let requested = "$requested-read:test";
    let selected = newest_provable_receipt_event_id(
        &items,
        requested,
        Some("$old-read:test".to_owned()),
        Some("$old-read:test"),
    );
    assert_eq!(
        selected, requested,
        "a stale SDK query must not delay the successful newer request"
    );

    assert_eq!(
        newest_provable_receipt_event_id(
            &items,
            "$requested-read:test",
            Some("$old-read:test".to_owned()),
            Some("$newer-device-read:test"),
        ),
        "$newer-device-read:test",
        "a stale request must not regress a newer multi-device boundary"
    );

    assert_eq!(
        newest_provable_receipt_event_id(
            &items[1..2],
            "$requested-read:test",
            Some("$queried-outside-window:test".to_owned()),
            Some("$current-outside-window:test"),
        ),
        "$requested-read:test",
        "unknown out-of-window IDs cannot override a visible successful request"
    );
}

/// A late joiner cannot read a root sent before it joined a room whose history
/// is visible to joined members only; the server rejects `/event` with 404
/// (Synapse) or 403. That is a permanent visibility outcome, not a network
/// failure, and must be classified so the UI can explain it.
#[tokio::test]
async fn thread_root_fetch_classifies_invisible_root_errors() {
    use matrix_sdk::ruma::room_id;
    use wiremock::ResponseTemplate;

    let cases = [
        (
            ResponseTemplate::new(404)
                .set_body_json(serde_json::json!({"errcode": "M_NOT_FOUND", "error": "x"})),
            OperationFailureKind::NotFound,
        ),
        (
            ResponseTemplate::new(403)
                .set_body_json(serde_json::json!({"errcode": "M_FORBIDDEN", "error": "x"})),
            OperationFailureKind::Forbidden,
        ),
        (
            ResponseTemplate::new(400)
                .set_body_json(serde_json::json!({"errcode": "M_UNKNOWN", "error": "x"})),
            OperationFailureKind::Network,
        ),
    ];
    for (response, expected) in cases {
        let server = MatrixMockServer::new().await;
        let client = server.client_builder().build().await;
        let room_id = room_id!("!late-joiner:test");
        let room = server.sync_joined_room(&client, room_id).await;
        server
            .mock_room_event()
            .respond_with(response)
            .mount()
            .await;
        let key = TimelineKey::room(
            koushi_protocol::ids::AccountKey("@a:test".to_owned()),
            room_id.as_str(),
        );
        let activity = ThreadRootProjectionActivity {
            activity_preview_formulas: Vec::new(),
            room_id: room_id.to_string(),
            root_event_id: "$pre-join-root:test".to_owned(),
            activity_event_id: "$reply:test".to_owned(),
            activity_timestamp_ms: Some(100),
            activity_sender: None,
            activity_sender_label: None,
            activity_body_preview: None,
        };
        let result = super::load_thread_root_projection_item_from_room(
            &room,
            &key,
            client.user_id(),
            &activity,
        )
        .await;
        assert_eq!(result.err(), Some(expected));
    }
}

/// #2205: the room timeline draws a thread root outside the loaded window from
/// the projection's stored copy, and hydration builds that copy from a raw
/// event fetch. The `m.replace` that edited the root is only a cached relation
/// event, so hydration has to apply it; otherwise the row keeps the pre-edit
/// body and loses the Edited marker while the thread pane shows the edit.
#[tokio::test]
async fn hydrated_thread_root_outside_the_window_carries_its_cached_edit() {
    use matrix_sdk::ruma::events::AnySyncTimelineEvent;
    use matrix_sdk::ruma::room_id;
    use matrix_sdk::ruma::serde::Raw;
    use matrix_sdk_test::JoinedRoomBuilder;

    let server = MatrixMockServer::new().await;
    let client = server.client_builder().build().await;
    let room_id = room_id!("!edited-root-outside-window:test");
    let room = server.sync_joined_room(&client, room_id).await;
    let raw = |value: serde_json::Value| -> Raw<AnySyncTimelineEvent> {
        Raw::new(&value).expect("raw event").cast_unchecked()
    };
    // The edit and the reply reached this device over sync before the root left
    // the loaded window. The window keeps all three here; the test calls
    // `load_thread_root_projection_item_from_room` itself, which is the one
    // function the off-window hydration path uses.
    let sync = JoinedRoomBuilder::new(room_id)
        .set_timeline_limited()
        .set_timeline_prev_batch("before-edit")
        .add_timeline_event(raw(serde_json::json!({
            "type": "m.room.message",
            "event_id": "$root:test",
            "sender": "@bob:test",
            "origin_server_ts": 1_000_u64,
            "content": {
                "msgtype": "m.text",
                "body": "the first draft",
                // The root is itself a reply, so the edit must not drop the
                // relation it was sent with.
                "m.relates_to": { "m.in_reply_to": { "event_id": "$earlier:test" } }
            }
        })))
        .add_timeline_event(raw(serde_json::json!({
            "type": "m.room.message",
            "event_id": "$edit:test",
            "sender": "@bob:test",
            "origin_server_ts": 2_000_u64,
            "content": {
                "msgtype": "m.text",
                "body": "* the first draft is done",
                "m.new_content": { "msgtype": "m.text", "body": "the first draft is done" },
                "m.relates_to": { "rel_type": "m.replace", "event_id": "$root:test" }
            }
        })))
        .add_timeline_event(raw(serde_json::json!({
            "type": "m.room.message",
            "event_id": "$reply:test",
            "sender": "@bob:test",
            "origin_server_ts": 3_000_u64,
            "content": {
                "msgtype": "m.text",
                "body": "a reply",
                "m.relates_to": {
                    "rel_type": "m.thread",
                    "event_id": "$root:test",
                    "is_falling_back": true,
                    "m.in_reply_to": { "event_id": "$root:test" }
                }
            }
        })));
    server.sync_room(&client, sync).await;

    let item = hydrate_outside_window_root(&room, &client).await;
    assert_eq!(
        item.body.as_deref(),
        Some("the first draft is done"),
        "hydration must fold in the cached edit"
    );
    assert!(item.is_edited, "the edited root carries the Edited marker");
    assert_eq!(
        item.in_reply_to_event_id.as_deref(),
        Some("$earlier:test"),
        "the edit replaces the content, not the root's own relations"
    );
}

/// A replacement only edits the event it names: a cached `m.replace` for some
/// other event must leave the root's row alone (#2205).
#[tokio::test]
async fn hydrated_thread_root_ignores_a_cached_replacement_of_another_event() {
    use matrix_sdk::ruma::events::AnySyncTimelineEvent;
    use matrix_sdk::ruma::room_id;
    use matrix_sdk::ruma::serde::Raw;
    use matrix_sdk_test::JoinedRoomBuilder;

    let server = MatrixMockServer::new().await;
    let client = server.client_builder().build().await;
    let room_id = room_id!("!unrelated-edit:test");
    let room = server.sync_joined_room(&client, room_id).await;
    let raw = |value: serde_json::Value| -> Raw<AnySyncTimelineEvent> {
        Raw::new(&value).expect("raw event").cast_unchecked()
    };
    let sync = JoinedRoomBuilder::new(room_id)
        .set_timeline_limited()
        .add_timeline_event(raw(serde_json::json!({
            "type": "m.room.message",
            "event_id": "$root:test",
            "sender": "@bob:test",
            "origin_server_ts": 1_000_u64,
            "content": { "msgtype": "m.text", "body": "the root" }
        })))
        .add_timeline_event(raw(serde_json::json!({
            "type": "m.room.message",
            "event_id": "$edit:test",
            "sender": "@bob:test",
            "origin_server_ts": 2_000_u64,
            "content": {
                "msgtype": "m.text",
                "body": "* someone else's message",
                "m.new_content": { "msgtype": "m.text", "body": "someone else's message" },
                "m.relates_to": { "rel_type": "m.replace", "event_id": "$other:test" }
            }
        })));
    server.sync_room(&client, sync).await;

    let item = hydrate_outside_window_root(&room, &client).await;
    assert_eq!(item.body.as_deref(), Some("the root"));
    assert!(!item.is_edited);
}

/// #2224: a redacted root takes no edit. The cache can still hold an
/// `m.replace` for a message the server redacted, and folding it in would
/// resurrect content the redaction removed and claim the row was edited.
#[tokio::test]
async fn hydrated_redacted_thread_root_takes_no_edit() {
    use matrix_sdk::ruma::events::AnySyncTimelineEvent;
    use matrix_sdk::ruma::room_id;
    use matrix_sdk::ruma::serde::Raw;
    use matrix_sdk_test::JoinedRoomBuilder;

    let server = MatrixMockServer::new().await;
    let client = server.client_builder().build().await;
    let room_id = room_id!("!redacted-root:test");
    let room = server.sync_joined_room(&client, room_id).await;
    let raw = |value: serde_json::Value| -> Raw<AnySyncTimelineEvent> {
        Raw::new(&value).expect("raw event").cast_unchecked()
    };
    // A redaction strips the content and records why in `unsigned`.
    let sync = JoinedRoomBuilder::new(room_id)
        .set_timeline_limited()
        .add_timeline_event(raw(serde_json::json!({
            "type": "m.room.message",
            "event_id": "$root:test",
            "sender": "@bob:test",
            "origin_server_ts": 1_000_u64,
            "content": {},
            "unsigned": {
                "redacted_because": {
                    "type": "m.room.redaction",
                    "event_id": "$redaction:test",
                    "sender": "@moderator:test",
                    "origin_server_ts": 2_000_u64,
                    "content": {}
                }
            }
        })))
        .add_timeline_event(raw(serde_json::json!({
            "type": "m.room.message",
            "event_id": "$edit:test",
            "sender": "@bob:test",
            "origin_server_ts": 3_000_u64,
            "content": {
                "msgtype": "m.text",
                "body": "* resurrected",
                "m.new_content": { "msgtype": "m.text", "body": "resurrected" },
                "m.relates_to": { "rel_type": "m.replace", "event_id": "$root:test" }
            }
        })));
    server.sync_room(&client, sync).await;

    let item = hydrate_outside_window_root(&room, &client).await;
    assert!(item.is_redacted);
    assert_eq!(item.body, None, "the redaction's empty content stands");
    assert!(
        !item.is_edited,
        "a redacted root must not claim the edit it cannot show"
    );
}

/// #2224: an `m.replace` without replacement content is not an edit this
/// projection can apply, so the root keeps its own body. The SDK's validity
/// rules accept it (only a decrypted replacement must carry `m.new_content`),
/// so the fold itself has to refuse it rather than trusting the picker.
#[tokio::test]
async fn hydrated_thread_root_ignores_an_edit_without_replacement_content() {
    use matrix_sdk::ruma::events::AnySyncTimelineEvent;
    use matrix_sdk::ruma::room_id;
    use matrix_sdk::ruma::serde::Raw;
    use matrix_sdk_test::JoinedRoomBuilder;

    let server = MatrixMockServer::new().await;
    let client = server.client_builder().build().await;
    let room_id = room_id!("!edit-without-content:test");
    let room = server.sync_joined_room(&client, room_id).await;
    let raw = |value: serde_json::Value| -> Raw<AnySyncTimelineEvent> {
        Raw::new(&value).expect("raw event").cast_unchecked()
    };
    let sync = JoinedRoomBuilder::new(room_id)
        .set_timeline_limited()
        .add_timeline_event(raw(serde_json::json!({
            "type": "m.room.message",
            "event_id": "$root:test",
            "sender": "@bob:test",
            "origin_server_ts": 1_000_u64,
            "content": { "msgtype": "m.text", "body": "the first draft" }
        })))
        .add_timeline_event(raw(serde_json::json!({
            "type": "m.room.message",
            "event_id": "$edit:test",
            "sender": "@bob:test",
            "origin_server_ts": 2_000_u64,
            "content": {
                "msgtype": "m.text",
                "body": "* the first draft is done",
                "m.relates_to": { "rel_type": "m.replace", "event_id": "$root:test" }
            }
        })));
    server.sync_room(&client, sync).await;

    let item = hydrate_outside_window_root(&room, &client).await;
    assert_eq!(
        item.body.as_deref(),
        Some("the first draft"),
        "the root keeps the body the replacement never carried"
    );
    assert!(
        !item.is_edited,
        "nothing was folded in, so nothing was edited"
    );
}

/// #2239: the stored copy is built once, from a raw event fetch plus the edits
/// the cache held at that moment. A later live `m.replace` of that root is
/// cached only as a relation event, and the root is already hydrated, so
/// nothing re-reads the copy: the row kept the pre-edit body and lost the
/// Edited marker until the thread was reopened. A refresh whose cached edit
/// moved must re-read the root it already holds.
#[tokio::test]
async fn aggregate_refresh_rereads_an_already_hydrated_root_after_a_live_edit() {
    use koushi_sdk::MatrixClientSession;
    use koushi_state::{SessionAuthenticationMethod, SessionInfo};
    use matrix_sdk::ruma::events::AnySyncTimelineEvent;
    use matrix_sdk::ruma::room_id;
    use matrix_sdk::ruma::serde::Raw;
    use matrix_sdk_test::JoinedRoomBuilder;

    use crate::threads_list::ThreadRootProjectionRefreshResult;

    let server = MatrixMockServer::new().await;
    let client = server.client_builder().build().await;
    let room_id = room_id!("!live-edited-root:test");
    server.sync_joined_room(&client, room_id).await;
    let session = Arc::new(MatrixClientSession::from_client_for_testing(
        client.clone(),
        SessionInfo {
            homeserver: server.server().uri(),
            user_id: client.user_id().expect("mock client user id").to_string(),
            device_id: client
                .device_id()
                .expect("mock client device id")
                .to_string(),
            authentication_method: SessionAuthenticationMethod::Unknown,
        },
    ));
    let raw = |value: serde_json::Value| -> Raw<AnySyncTimelineEvent> {
        Raw::new(&value).expect("raw event").cast_unchecked()
    };
    // The window keeps the reply and sends the root's row to the projection.
    server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(room_id)
                .set_timeline_limited()
                .set_timeline_prev_batch("before-edit")
                .add_timeline_event(raw(serde_json::json!({
                    "type": "m.room.message",
                    "event_id": "$root:test",
                    "sender": "@bob:test",
                    "origin_server_ts": 1_000_u64,
                    "content": { "msgtype": "m.text", "body": "the first draft" }
                })))
                .add_timeline_event(raw(serde_json::json!({
                    "type": "m.room.message",
                    "event_id": "$reply:test",
                    "sender": "@bob:test",
                    "origin_server_ts": 2_000_u64,
                    "content": {
                        "msgtype": "m.text",
                        "body": "a reply",
                        "m.relates_to": {
                            "rel_type": "m.thread",
                            "event_id": "$root:test",
                            "is_falling_back": true,
                            "m.in_reply_to": { "event_id": "$root:test" }
                        }
                    }
                }))),
        )
        .await;

    let key = TimelineKey::room(
        koushi_protocol::ids::AccountKey(client.user_id().expect("user").to_string()),
        room_id.as_str(),
    );
    let own_user_id = client.user_id().map(ToOwned::to_owned);
    let activity = ThreadRootProjectionActivity {
        activity_preview_formulas: Vec::new(),
        room_id: room_id.to_string(),
        root_event_id: "$root:test".to_owned(),
        activity_event_id: "$reply:test".to_owned(),
        activity_timestamp_ms: Some(2_000),
        activity_sender: Some("@bob:test".to_owned()),
        activity_sender_label: None,
        activity_body_preview: Some("a reply".to_owned()),
    };
    let mut service = ThreadRootProjectionService::default();
    assert!(matches!(
        service.observe(activity.clone()),
        ThreadRootProjectionDecision::StartFetch(_)
    ));
    // The accepted activity schedules its aggregate refresh while the root is
    // still pending, so the refresh hydrates the root itself.
    let refresh = service
        .schedule_aggregate_refresh(
            &activity,
            AggregateRefreshCause::InitialHydration,
            true,
            false,
        )
        .expect("initial aggregate refresh");
    assert!(refresh.hydrate_root);
    assert_eq!(refresh.root_edit_event_id, None);
    // The fetch worker's two calls.
    let hydrated =
        super::load_thread_root_projection_item(&session, &key, own_user_id.as_deref(), &activity)
            .await
            .expect("the hydrated root outside the window");
    assert_eq!(hydrated.item.body.as_deref(), Some("the first draft"));
    assert_eq!(hydrated.root_edit_event_id, None);
    service
        .mark_ready(&activity, hydrated.item, hydrated.root_edit_event_id)
        .expect("hydration terminal");
    let resolved =
        super::resolve_aggregate_refresh(&session, &key, own_user_id.as_deref(), &refresh)
            .await
            .expect("initial aggregate");
    assert!(
        matches!(
            &resolved,
            ThreadRootProjectionRefreshResult::Hydrated { item, .. }
                if item.body.as_deref() == Some("the first draft")
        ),
        "the initial refresh re-reads the unedited root"
    );
    service.complete_refresh(&refresh, Ok(resolved));

    // The edit reaches this device over sync; nothing in the window changes and
    // the root's row is already hydrated.
    server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(room_id).add_timeline_event(raw(serde_json::json!({
                "type": "m.room.message",
                "event_id": "$edit:test",
                "sender": "@bob:test",
                "origin_server_ts": 3_000_u64,
                "content": {
                    "msgtype": "m.text",
                    "body": "* the first draft is done",
                    "m.new_content": {
                        "msgtype": "m.text",
                        "body": "the first draft is done"
                    },
                    "m.relates_to": { "rel_type": "m.replace", "event_id": "$root:test" }
                }
            }))),
        )
        .await;

    let refresh = service
        .schedule_aggregate_refresh(
            &activity,
            AggregateRefreshCause::SelectedActivity,
            true,
            false,
        )
        .expect("live aggregate refresh");
    assert!(
        !refresh.hydrate_root,
        "the copy is hydrated; only a moved cached edit makes it stale"
    );
    let resolved =
        super::resolve_aggregate_refresh(&session, &key, own_user_id.as_deref(), &refresh)
            .await
            .expect("live aggregate");
    assert!(
        matches!(
            &resolved,
            ThreadRootProjectionRefreshResult::Hydrated { .. }
        ),
        "a live edit of an already-hydrated root must be re-read"
    );
    service.complete_refresh(&refresh, Ok(resolved));
    let item = service
        .root_item(room_id.as_str(), "$root:test")
        .expect("the retained root");
    assert_eq!(
        item.body.as_deref(),
        Some("the first draft is done"),
        "the row shows the live edit, not the copy's pre-edit body"
    );
    assert!(item.is_edited, "the re-read root carries the Edited marker");
}

/// The projection the room timeline keeps for `$root:test` while the root is
/// outside the loaded window, with `$reply:test` as the thread's latest reply.
async fn hydrate_outside_window_root(
    room: &matrix_sdk::Room,
    client: &matrix_sdk::Client,
) -> TimelineItem {
    let activity = ThreadRootProjectionActivity {
        activity_preview_formulas: Vec::new(),
        room_id: room.room_id().to_string(),
        root_event_id: "$root:test".to_owned(),
        activity_event_id: "$reply:test".to_owned(),
        activity_timestamp_ms: Some(3_000),
        activity_sender: Some("@bob:test".to_owned()),
        activity_sender_label: None,
        activity_body_preview: Some("a reply".to_owned()),
    };
    let key = TimelineKey::room(
        koushi_protocol::ids::AccountKey("@a:test".to_owned()),
        room.room_id().as_str(),
    );
    super::load_thread_root_projection_item_from_room(room, &key, client.user_id(), &activity)
        .await
        .expect("the hydrated root outside the window")
        .item
}

/// #1237: a raw thread reply whose `m.thread` relation carries the
/// `is_falling_back` compatibility target must not project that target as a
/// reply in the thread pane; a genuine in-thread reply keeps its own quote.
#[test]
fn raw_thread_projection_drops_a_falling_back_reply_target() {
    let key = thread_key();

    let falling_back = serde_json::json!({
        "type": "m.room.message",
        "event_id": "$own-reply:test",
        "sender": "@me:test",
        "origin_server_ts": 1_700_000_000_000_u64,
        "content": {
            "msgtype": "m.text",
            "body": "> <@alice:test> root body\n\nmy reply",
            "m.relates_to": {
                "rel_type": "m.thread",
                "event_id": "$root:test",
                "is_falling_back": true,
                "m.in_reply_to": { "event_id": "$root:test" }
            }
        }
    });
    let activity = ThreadRootProjectionActivity {
        activity_preview_formulas: Vec::new(),
        room_id: "!r:test".to_owned(),
        root_event_id: "$own-reply:test".to_owned(),
        activity_event_id: "$own-reply:test".to_owned(),
        activity_timestamp_ms: None,
        activity_sender: None,
        activity_sender_label: None,
        activity_body_preview: None,
    };
    let item = thread_root_projection_item_from_raw(&key, None, &activity, falling_back.clone())
        .expect("the projected event must render");
    assert_eq!(
        item.in_reply_to_event_id, None,
        "the thread fallback target is not a reply in the thread pane"
    );

    // A genuine in-thread reply (is_falling_back false/absent) keeps its target.
    let mut genuine = falling_back.clone();
    genuine["content"]["m.relates_to"]["is_falling_back"] = serde_json::json!(false);
    genuine["content"]["m.relates_to"]["m.in_reply_to"] =
        serde_json::json!({ "event_id": "$other-reply:test" });
    let item = thread_root_projection_item_from_raw(&key, None, &activity, genuine)
        .expect("the projected event must render");
    assert_eq!(
        item.in_reply_to_event_id.as_deref(),
        Some("$other-reply:test")
    );

    // The main timeline is unchanged: it keeps every `m.in_reply_to` target.
    let item = thread_root_projection_item_from_raw(&room_key(), None, &activity, falling_back)
        .expect("the projected event must render");
    assert_eq!(item.in_reply_to_event_id.as_deref(), Some("$root:test"));
}

/// #1704: roots projected from loaded JSON follow the same pin rule as the
/// SDK path: message-like content only, never state, calls or malformed events.
#[test]
fn raw_root_pin_eligibility_matches_message_like_content() {
    use serde_json::json;
    let cases = [
        (
            json!({"type": "m.room.message", "content": {"msgtype": "m.text"}}),
            true,
        ),
        (json!({"type": "m.sticker", "content": {}}), true),
        (json!({"type": "m.room.encrypted", "content": {}}), true),
        (json!({"type": "m.poll.start", "content": {}}), true),
        (
            json!({"type": "org.matrix.msc3381.poll.start", "content": {}}),
            true,
        ),
        (
            json!({"type": "m.room.message", "content": {"body": "no msgtype"}}),
            false,
        ),
        (json!({"type": "m.call.invite", "content": {}}), false),
        (
            json!({"type": "org.matrix.msc4075.rtc.notification", "content": {}}),
            false,
        ),
        (
            json!({"type": "m.room.pinned_events", "state_key": "", "content": {}}),
            false,
        ),
        (
            json!({"type": "m.room.message", "state_key": "", "content": {"msgtype": "m.text"}}),
            false,
        ),
    ];
    for (raw, expected) in cases {
        assert_eq!(
            super::is_pinnable_raw_event(&raw),
            expected,
            "{}",
            raw["type"]
        );
    }
}

/// A raw projection (a fetched thread root, a hydrated sent reply) carries no
/// SDK reply details, so it must start the same `Loading` quote a canonical
/// row starts with; without one the row shows no quote at all and no lookup
/// is ever requested for its original.
#[test]
fn raw_projection_starts_a_loading_quote_for_its_reply_target() {
    let reply = serde_json::json!({
        "type": "m.room.message",
        "event_id": "$root:test",
        "sender": "@alice:test",
        "origin_server_ts": 1_700_000_000_000_u64,
        "content": {
            "msgtype": "m.text",
            "body": "Synthetic reply",
            "m.relates_to": { "m.in_reply_to": { "event_id": "$original:test" } }
        }
    });
    let activity = ThreadRootProjectionActivity {
        activity_preview_formulas: Vec::new(),
        room_id: "!r:test".to_owned(),
        root_event_id: "$root:test".to_owned(),
        activity_event_id: "$thread-reply:test".to_owned(),
        activity_timestamp_ms: None,
        activity_sender: None,
        activity_sender_label: None,
        activity_body_preview: None,
    };
    let item = thread_root_projection_item_from_raw(&room_key(), None, &activity, reply.clone())
        .expect("the projected event must render");
    let quote = item
        .reply_quote
        .expect("a reply target must project a reply quote");
    assert_eq!(quote.event_id, "$original:test");
    assert_eq!(quote.state, koushi_state::ReplyQuoteState::Loading);
    assert_eq!(item.in_reply_to_event_id.as_deref(), Some("$original:test"));

    // No reply target, no quote.
    let mut plain = reply.clone();
    plain["content"]
        .as_object_mut()
        .expect("content object")
        .remove("m.relates_to");
    let item = thread_root_projection_item_from_raw(&room_key(), None, &activity, plain)
        .expect("the projected event must render");
    assert_eq!(item.reply_quote, None);

    // #1237: the thread pane's compatibility fallback is not a reply.
    let mut falling_back = reply;
    falling_back["content"]["m.relates_to"] = serde_json::json!({
        "rel_type": "m.thread",
        "event_id": "$thread:test",
        "is_falling_back": true,
        "m.in_reply_to": { "event_id": "$original:test" }
    });
    let item = thread_root_projection_item_from_raw(&thread_key(), None, &activity, falling_back)
        .expect("the projected event must render");
    assert_eq!(item.reply_quote, None);
}

fn reaction(key: &str, count: u32, mine: bool) -> koushi_protocol::event::ReactionGroup {
    koushi_protocol::event::ReactionGroup {
        key: key.to_owned(),
        count,
        reacted_by_me: mine,
        my_reaction_event_id: mine.then(|| format!("$reaction-{key}:test")),
        sender_preview: Vec::new(),
    }
}

fn threaded_root(reactions: Vec<koushi_protocol::event::ReactionGroup>) -> TimelineItem {
    let mut root = timeline_item("$root:test", Some("root"), "@root:test", false);
    root.thread_summary = Some(ThreadSummaryDto {
        latest_preview_formulas: Vec::new(),
        reply_count: 1,
        unread_count: 0,
        latest_event_id: Some("$reply:test".to_owned()),
        latest_sender: Some("@b:test".to_owned()),
        latest_sender_label: None,
        latest_body_preview: Some("reply".to_owned()),
        latest_timestamp_ms: Some(100),
    });
    root.reactions = reactions;
    root
}

// #2080: one event id has one reaction count on every surface, so the thread
// pane's root row reads the reaction groups the room timeline projected.
#[test]
fn a_thread_root_row_shows_the_room_timelines_reaction_groups() {
    let service = Arc::new(Mutex::new(ThreadRootProjectionService::default()));
    let room_root = threaded_root(vec![reaction("👍", 2, false), reaction("🎉", 1, true)]);
    super::seed_thread_summary_item(&service, &room_key(), &room_root);

    // The thread timeline's own aggregations only ever saw one of them.
    let thread_root = threaded_root(vec![reaction("👍", 1, false)]);
    let mut diff = TimelineDiff::Set {
        index: 0,
        item: thread_root,
    };
    super::overlay_thread_root_reactions_diff(&service, &thread_key(), &mut diff);
    let TimelineDiff::Set { item, .. } = &diff else {
        panic!("expected the root Set to stay a Set")
    };
    assert_eq!(item.reactions, room_root.reactions);
    // The signed-in user's own reaction keeps its selected state on the root row.
    let mine = item
        .reactions
        .iter()
        .find(|group| group.key == "🎉")
        .expect("own reaction group");
    assert!(mine.reacted_by_me);
    assert_eq!(
        mine.my_reaction_event_id.as_deref(),
        Some("$reaction-🎉:test")
    );
}

// A removal is the same mechanism in the other direction: the room row loses a
// sender, the repaint moves the root row with it.
#[test]
fn removing_a_reaction_on_the_root_repaints_the_thread_root_row() {
    let service = Arc::new(Mutex::new(ThreadRootProjectionService::default()));
    let mut room_root = threaded_root(vec![reaction("👍", 2, true)]);
    super::seed_thread_summary_item(&service, &room_key(), &room_root);
    let mut thread_items = vec![threaded_root(vec![reaction("👍", 2, true)])];

    room_root.reactions = vec![reaction("👍", 1, false)];
    super::seed_thread_summary_item(&service, &room_key(), &room_root);

    let reactions = super::thread_root_reactions(&service, &thread_key()).expect("room root");
    let diff =
        super::thread_root_reaction_repaint_diff(&thread_key(), &mut thread_items, reactions)
            .expect("the removed reaction repaints the root row");
    let TimelineDiff::Set { item, .. } = &diff else {
        panic!("expected a Set")
    };
    assert_eq!(item.reactions, vec![reaction("👍", 1, false)]);
    assert!(!item.reactions[0].reacted_by_me);
    assert_eq!(item.reactions[0].my_reaction_event_id, None);
}

// The thread timeline may see a reaction first; the room row is the surface the
// reader compares against, so the root row follows the room and both agree.
#[test]
fn a_reaction_only_the_thread_timeline_saw_still_shows_the_rooms_count() {
    let service = Arc::new(Mutex::new(ThreadRootProjectionService::default()));
    super::seed_thread_summary_item(
        &service,
        &room_key(),
        &threaded_root(vec![reaction("👍", 1, false)]),
    );

    let mut diff = TimelineDiff::Set {
        index: 0,
        item: threaded_root(vec![reaction("👍", 2, false), reaction("🎉", 1, false)]),
    };
    super::overlay_thread_root_reactions_diff(&service, &thread_key(), &mut diff);
    let TimelineDiff::Set { item, .. } = &diff else {
        panic!("expected the root Set to stay a Set")
    };
    assert_eq!(item.reactions, vec![reaction("👍", 1, false)]);
}

#[test]
fn a_thread_root_row_keeps_its_own_reactions_when_the_room_holds_no_root() {
    let service = Arc::new(Mutex::new(ThreadRootProjectionService::default()));
    let thread_root = threaded_root(vec![reaction("👍", 1, false)]);
    let mut diff = TimelineDiff::Set {
        index: 0,
        item: thread_root.clone(),
    };
    super::overlay_thread_root_reactions_diff(&service, &thread_key(), &mut diff);
    let TimelineDiff::Set { item, .. } = &diff else {
        panic!("expected the root Set to stay a Set")
    };
    assert_eq!(item.reactions, thread_root.reactions);
}

#[test]
fn a_thread_reply_keeps_its_own_reaction_groups() {
    let service = Arc::new(Mutex::new(ThreadRootProjectionService::default()));
    super::seed_thread_summary_item(
        &service,
        &room_key(),
        &threaded_root(vec![reaction("👍", 2, false)]),
    );

    let mut reply = thread_reply_item("$reply:test", "@b:test", "$root:test");
    reply.reactions = vec![reaction("👀", 1, false)];
    let mut diff = TimelineDiff::Set {
        index: 1,
        item: reply.clone(),
    };
    super::overlay_thread_root_reactions_diff(&service, &thread_key(), &mut diff);
    let TimelineDiff::Set { item, .. } = &diff else {
        panic!("expected the reply Set to stay a Set")
    };
    assert_eq!(item.reactions, reply.reactions);
}

#[test]
fn a_room_timeline_root_keeps_its_own_reaction_groups() {
    let service = Arc::new(Mutex::new(ThreadRootProjectionService::default()));
    super::seed_thread_summary_item(
        &service,
        &room_key(),
        &threaded_root(vec![reaction("👍", 2, false)]),
    );

    let mut diff = TimelineDiff::Set {
        index: 0,
        item: threaded_root(vec![reaction("👍", 1, false)]),
    };
    let before = match &diff {
        TimelineDiff::Set { item, .. } => item.reactions.clone(),
        _ => unreachable!(),
    };
    super::overlay_thread_root_reactions_diff(&service, &room_key(), &mut diff);
    let TimelineDiff::Set { item, .. } = &diff else {
        panic!("expected the root Set to stay a Set")
    };
    assert_eq!(item.reactions, before);
}

#[test]
fn a_changed_room_root_reaction_group_names_the_thread_root_to_repaint() {
    let before = vec![threaded_root(vec![reaction("👍", 1, false)])];
    let after = vec![threaded_root(vec![reaction("👍", 2, false)])];
    assert_eq!(
        super::thread_root_reaction_change_event_ids(&before, &after),
        vec!["$root:test".to_owned()]
    );
    // An unchanged reaction set is not a repaint.
    assert!(super::thread_root_reaction_change_event_ids(&after, &after).is_empty());
    // A plain reply row is not a thread root.
    let reply = vec![thread_reply_item("$reply:test", "@b:test", "$root:test")];
    assert!(super::thread_root_reaction_change_event_ids(&reply, &reply).is_empty());
}

#[test]
fn the_thread_root_row_is_repainted_only_where_the_reaction_groups_differ() {
    let key = thread_key();
    let mut items = vec![
        threaded_root(vec![reaction("👍", 1, false)]),
        thread_reply_item("$reply:test", "@b:test", "$root:test"),
    ];
    let diff =
        super::thread_root_reaction_repaint_diff(&key, &mut items, vec![reaction("👍", 2, false)])
            .expect("a differing root reaction set repaints the root row");
    let TimelineDiff::Set { index, item } = &diff else {
        panic!("expected a Set")
    };
    assert_eq!(*index, 0);
    assert_eq!(item.reactions, vec![reaction("👍", 2, false)]);
    assert_eq!(items[1].reactions, Vec::new(), "the reply row is untouched");

    assert!(
        super::thread_root_reaction_repaint_diff(&key, &mut items, vec![reaction("👍", 2, false)])
            .is_none(),
        "an unchanged reaction set emits nothing"
    );
}

#[test]
fn targeted_thread_activity_work_follows_affected_roots_not_window_size() {
    let key = room_key();
    let mut results = Vec::new();
    for unrelated in [2usize, 300] {
        let mut items = vec![
            thread_reply_item("$reply-a1:test", "@a:test", "$root-a:test"),
            thread_reply_item("$reply-a2:test", "@b:test", "$root-a:test"),
        ];
        for index in 0..unrelated {
            let mut item = timeline_item(
                &format!("$unrelated-{index}:test"),
                Some("unrelated formatted body"),
                "@c:test",
                false,
            );
            if index % 2 == 0 {
                item.formatted = Some(koushi_protocol::event::TimelineFormattedBody {
                    html: "<b>unrelated</b>".to_owned(),
                    plain_text: "unrelated".to_owned(),
                    code_blocks: Vec::new(),
                });
            }
            items.push(item);
        }
        let ranks = items
            .iter()
            .enumerate()
            .filter_map(|(rank, item)| {
                timeline_item_event_id(item).map(|id| (id.to_owned(), rank as u64))
            })
            .collect::<HashMap<_, _>>();
        let index = RoomThreadActivityIndex::from_items(&items);
        let affected = HashSet::from(["$root-a:test".to_owned()]);
        let mut cache = PreviewProjectionCache::default();
        let activities = targeted_thread_root_activities(
            key.room_id(),
            &items,
            &ranks,
            &index,
            &affected,
            &mut cache,
        );
        let work = cache.take_work();
        assert_eq!(
            work.lookups, 1,
            "only the winning reply reaches the preview cache"
        );
        assert_eq!(work.computes, 1);
        assert_eq!(work.mention_parses, 0);
        assert_eq!(activities.len(), 1);
        let activity = activities.get("$root-a:test").expect("affected root");
        assert_eq!(activity.activity_event_id, "$reply-a2:test");
        results.push(activity.clone());
    }
    assert_eq!(results[0], results[1]);
}

#[test]
fn room_thread_activity_index_tracks_batch_changes_by_identity() {
    let mut root = timeline_item("$root:test", Some("root"), "@a:test", false);
    root.thread_summary = Some(ThreadSummaryDto {
        latest_preview_formulas: Vec::new(),
        reply_count: 1,
        unread_count: 0,
        latest_event_id: Some("$reply:test".to_owned()),
        latest_sender: Some("@b:test".to_owned()),
        latest_sender_label: None,
        latest_body_preview: Some("reply".to_owned()),
        latest_timestamp_ms: Some(10),
    });
    let reply = thread_reply_item("$reply:test", "@b:test", "$root:test");
    let mut index = RoomThreadActivityIndex::from_items(&[root.clone(), reply.clone()]);
    assert!(index.is_canonical_root("$root:test"));
    assert!(
        index
            .replies_for_root("$root:test")
            .is_some_and(|r| r.contains("$reply:test"))
    );
    assert!(!index.is_redacted("$reply:test"));

    let mut redacted = reply.clone();
    redacted.is_redacted = true;
    index.apply_batch([&reply], [&redacted]);
    assert!(index.is_redacted("$reply:test"));
    assert!(
        index
            .replies_for_root("$root:test")
            .is_some_and(|r| r.contains("$reply:test"))
    );

    index.apply_batch([&root], std::iter::empty());
    assert!(!index.is_canonical_root("$root:test"));
}
