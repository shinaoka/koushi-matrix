//! #2393 / #1634: `TimelineManagerActor` must not block on a `TimelineActor`
//! mailbox when delivering sync checkpoints or global response commits, and it
//! must drain `terminal_rx` before falling through to `msg_rx` after polling
//! the global send-completion observer.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use futures_util::{FutureExt, StreamExt};
use koushi_protocol::command::TimelineCommand;
use koushi_protocol::event::{CoreEvent, TimelineEvent};
use koushi_protocol::ids::{AccountKey, TimelineKey};
use koushi_sdk::{
    MatrixClientSession, MatrixCommittedRoomTimelineCheckpoint as MatrixRoomSubscriptionCheckpoint,
};
use koushi_state::{ComposerDocument, SessionAuthenticationMethod, SessionInfo};
use matrix_sdk::linked_chunk::{ChunkIdentifier, LinkedChunkId, Position, Update};
use matrix_sdk::ruma::{OwnedRoomId, OwnedTransactionId, event_id, room_id};
use matrix_sdk::send_queue::{RoomSendQueueUpdate, SendQueueUpdate};
use matrix_sdk::test_utils::mocks::MatrixMockServer;
use matrix_sdk_base::event_cache::Gap;
use matrix_sdk_test::{User, event_factory::EventFactory};
use tokio::sync::{Barrier, broadcast, mpsc, oneshot};

use crate::executor;

use super::super::actor::{
    ThreadSummaryProjectionIngress, TimelineActorHandle, TimelineActorMessage,
};
use super::super::gap_repair::{GlobalResponseCommit, SyncActorDelivery, SyncDeliverySupervisor};
use super::super::outbound_send::{
    GlobalSendCompletionObserverFuture, SendCompletionRegistration,
    run_global_send_completion_observer,
};
use super::super::test_support::{fake_rid, live_tail_test_manager};
use super::TimelineMessage;

async fn seed_gap_checkpoint(
    server: &MatrixMockServer,
    client: &matrix_sdk::Client,
    session: &MatrixClientSession,
    room_id: &matrix_sdk::ruma::RoomId,
    generation: u64,
    response_sequence: u64,
) -> MatrixRoomSubscriptionCheckpoint {
    let older_id = event_id!("$sync-delivery-older:example.invalid");
    let newer_id = event_id!("$sync-delivery-newer:example.invalid");
    let factory = EventFactory::new().room(room_id).sender(User::Alice);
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
                        items: vec![factory.text_msg("older").event_id(older_id).into_event()],
                    },
                    Update::NewGapChunk {
                        previous: Some(ChunkIdentifier::new(0)),
                        new: ChunkIdentifier::new(1),
                        next: None,
                        gap: Gap {
                            token: "sync-delivery-gap".to_owned(),
                        },
                    },
                    Update::NewItemsChunk {
                        previous: Some(ChunkIdentifier::new(1)),
                        new: ChunkIdentifier::new(2),
                        next: None,
                    },
                    Update::PushItems {
                        at: Position::new(ChunkIdentifier::new(2), 0),
                        items: vec![factory.text_msg("newer").event_id(newer_id).into_event()],
                    },
                ],
            )
            .await
            .expect("seed gap chunk");
    }
    server.sync_joined_room(client, room_id).await;
    let inspection = session
        .inspect_room_timeline_gaps(room_id.as_str())
        .await
        .expect("inspect seeded room gap");
    let gap = inspection
        .gaps
        .first()
        .expect("seeded room must expose one gap handle");
    MatrixRoomSubscriptionCheckpoint::from_gap_for_testing(generation, response_sequence, 1, gap)
}

#[tokio::test]
async fn held_actor_mailbox_does_not_stall_checkpoint_commit_or_send_terminal() {
    let server = MatrixMockServer::new().await;
    let client = server.client_builder().build().await;
    let held_room_id = room_id!("!held-mailbox:example.invalid");
    let open_room_id = room_id!("!open-mailbox:example.invalid");
    let sent_event_id = event_id!("$sent-under-pressure:example.invalid");
    let session = Arc::new(MatrixClientSession::from_client_for_testing(
        client.clone(),
        SessionInfo {
            homeserver: server.server().uri(),
            user_id: client.user_id().expect("mock user id").to_string(),
            device_id: client.device_id().expect("mock device id").to_string(),
            authentication_method: SessionAuthenticationMethod::Unknown,
        },
    ));
    let checkpoint = seed_gap_checkpoint(&server, &client, &session, held_room_id, 1, 1).await;
    server.sync_joined_room(&client, open_room_id).await;
    server.mock_room_state_encryption().plain().mount().await;
    server
        .mock_room_send()
        .ok(sent_event_id)
        .expect(1)
        .mount()
        .await;

    let account_key = AccountKey(session.info.user_id.clone());
    let held_key = TimelineKey::room(account_key.clone(), held_room_id.as_str());
    let open_key = TimelineKey::room(account_key, open_room_id.as_str());

    // Prefill the held actor's capacity-1 mailbox and gate its receiver behind
    // a barrier so any blocking `handle.send(...).await` stalls the manager.
    let (held_tx, mut held_rx) = mpsc::channel(1);
    held_tx
        .try_send(TimelineActorMessage::OwnReadReceiptChanged)
        .expect("prefill held actor mailbox");
    let release_barrier = Arc::new(Barrier::new(2));
    let actor_barrier = Arc::clone(&release_barrier);
    let (drained_tx, mut drained_rx) = mpsc::unbounded_channel();
    let held_task = executor::spawn(async move {
        actor_barrier.wait().await;
        while let Some(msg) = held_rx.recv().await {
            if drained_tx.send(msg).is_err() {
                break;
            }
        }
    });
    let held_handle = TimelineActorHandle {
        tx: held_tx,
        control_tx: None,
        thread_summary_projection: ThreadSummaryProjectionIngress::channel().0,
        position_rx: None,
        task: Some(held_task),
        auxiliary_tasks: Vec::new(),
        subscription_generation: Some(1),
        enqueue_context: None,
    };

    let (open_tx, mut open_rx) = mpsc::channel(8);
    let open_handle = TimelineActorHandle {
        tx: open_tx,
        control_tx: None,
        thread_summary_projection: ThreadSummaryProjectionIngress::channel().0,
        position_rx: None,
        task: None,
        auxiliary_tasks: Vec::new(),
        subscription_generation: Some(1),
        enqueue_context: None,
    };

    let mut manager = live_tail_test_manager(HashMap::from([
        (held_key.clone(), held_handle),
        (open_key.clone(), open_handle),
    ]));
    manager.session = Some(session);
    manager.test_session_available = false;
    manager.room_subscription_service_epoch = 1;
    manager.global_response_commit = Some(GlobalResponseCommit::new(1, 0));
    let (action_tx, mut action_rx) = mpsc::channel(32);
    manager.action_tx = action_tx;
    let action_drain = executor::spawn(async move { while action_rx.recv().await.is_some() {} });
    let (event_tx, mut event_rx) = broadcast::channel(32);
    manager.event_tx = event_tx;
    let (msg_tx, msg_rx) = mpsc::channel(32);
    manager.msg_tx = msg_tx.clone();
    manager.msg_rx = msg_rx;
    manager.global_send_completion_observer_future =
        Some(Box::pin(run_global_send_completion_observer(
            client.send_queue().subscribe(),
            Arc::clone(&manager.send_completion),
            manager.terminal_ingress.clone(),
            Some(client),
        )) as GlobalSendCompletionObserverFuture);

    let manager_task = executor::spawn(manager.run());
    let pre_barrier_deadline = tokio::time::Instant::now() + Duration::from_secs(2);

    // Deliver a room checkpoint and a global response commit while `held_key`'s
    // mailbox is full, then send a message that must still settle end-to-end.
    msg_tx
        .send(TimelineMessage::RoomSubscriptionCheckpoint {
            service_epoch: 1,
            checkpoint: checkpoint.clone(),
        })
        .await
        .expect("enqueue room checkpoint");
    msg_tx
        .send(TimelineMessage::AllRoomsResponseCommitted {
            core_generation: 1,
            response_sequence: 1,
        })
        .await
        .expect("enqueue global commit");
    let send_rid = fake_rid(239_301);
    msg_tx
        .send(TimelineMessage::Command(TimelineCommand::SendText {
            request_id: send_rid,
            key: held_key.clone(),
            transaction_id: "txn-held-mailbox".to_owned(),
            document: ComposerDocument::from_plain_text("hello under backpressure"),
        }))
        .await
        .expect("enqueue send command");

    // Both the sibling room's global commit and the outbound send terminal must
    // make progress BEFORE the held actor's mailbox barrier is released.
    let open_commit = tokio::time::timeout_at(pre_barrier_deadline, open_rx.recv())
        .await
        .expect("sibling room must receive global commit while held actor is blocked")
        .expect("sibling mailbox stays open");
    assert!(matches!(
        open_commit,
        TimelineActorMessage::GlobalResponseCommitted(commit)
            if commit == GlobalResponseCommit::new(1, 1)
    ));

    let completed = tokio::time::timeout_at(pre_barrier_deadline, async {
        loop {
            match event_rx.recv().await {
                Ok(CoreEvent::Timeline(TimelineEvent::SendCompleted {
                    request_id,
                    key,
                    event_id,
                    ..
                })) if request_id == send_rid => {
                    break (key, event_id);
                }
                Ok(_) => continue,
                Err(error) => panic!("event stream closed before SendCompleted: {error:?}"),
            }
        }
    })
    .await
    .expect("SendCompleted must settle under bounded deadline while actor mailbox is held");
    assert_eq!(completed.0, held_key);
    assert_eq!(completed.1, sent_event_id.as_str());

    // Release the held mailbox barrier and confirm the deferred checkpoint and
    // global commit still reach the held actor in order once capacity returns.
    release_barrier.wait().await;
    let flush_deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    let mut saw_checkpoint = false;
    let mut saw_global_commit = false;
    tokio::time::timeout_at(flush_deadline, async {
        while !(saw_checkpoint && saw_global_commit) {
            let msg = drained_rx
                .recv()
                .await
                .expect("held actor drains deferred sync deliveries");
            match msg {
                TimelineActorMessage::RoomSubscriptionCheckpoint(delivered) => {
                    assert!(
                        !saw_global_commit,
                        "room checkpoint must be delivered before its global commit"
                    );
                    assert!(delivered.same_response_as(&checkpoint));
                    saw_checkpoint = true;
                }
                TimelineActorMessage::GlobalResponseCommitted(commit) => {
                    assert_eq!(commit, GlobalResponseCommit::new(1, 1));
                    saw_global_commit = true;
                }
                _ => {}
            }
        }
    })
    .await
    .expect("held actor must receive deferred checkpoint and global commit after release");

    let shutdown_deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    msg_tx
        .send(TimelineMessage::Shutdown {
            acknowledged: Some(shutdown_tx),
        })
        .await
        .expect("enqueue shutdown");
    tokio::time::timeout_at(shutdown_deadline, shutdown_rx)
        .await
        .expect("manager shutdown completes")
        .expect("shutdown acknowledged");
    let _ = manager_task.await;
    action_drain.abort();
    let _ = action_drain.await;
}

#[tokio::test]
async fn terminal_rx_drains_before_msg_rx_after_global_observer_admits_terminal() {
    let key = TimelineKey::room(
        AccountKey("@alice:example.invalid".to_owned()),
        "!drain-order:example.invalid",
    );
    let mut manager = live_tail_test_manager(HashMap::new());
    let (event_tx, mut event_rx) = broadcast::channel(16);
    manager.event_tx = event_tx;
    let (msg_tx, msg_rx) = mpsc::channel(16);
    manager.msg_tx = msg_tx.clone();
    manager.msg_rx = msg_rx;

    let (updates_tx, updates_rx) = broadcast::channel(8);
    manager.global_send_completion_observer_future =
        Some(Box::pin(run_global_send_completion_observer(
            updates_rx,
            Arc::clone(&manager.send_completion),
            manager.terminal_ingress.clone(),
            None,
        )) as GlobalSendCompletionObserverFuture);

    let send_rid = fake_rid(239_310);
    let mut registration = SendCompletionRegistration::begin(
        Arc::clone(&manager.send_completion),
        manager.terminal_ingress.clone(),
        key.clone(),
        "client-txn-order".to_owned(),
        None,
        send_rid,
        false,
    );
    registration.activate();
    registration.bind("sdk-txn-order".to_owned());

    // Queue BOTH a ready SentEvent for the global observer (so terminal_rx is
    // empty until the observer is polled) AND a ready msg_rx command that
    // synchronously emits an OperationFailed onto the same CoreEvent channel.
    updates_tx
        .send(SendQueueUpdate {
            room_id: OwnedRoomId::try_from(key.room_id()).expect("room id"),
            update: RoomSendQueueUpdate::SentEvent {
                transaction_id: OwnedTransactionId::from("sdk-txn-order"),
                event_id: event_id!("$ordered-sent:example.invalid").to_owned(),
            },
        })
        .expect("buffer SentEvent before manager poll");
    let probe_rid = fake_rid(239_311);
    msg_tx
        .try_send(TimelineMessage::Command(TimelineCommand::SendText {
            request_id: probe_rid,
            key: key.clone(),
            transaction_id: "probe-empty".to_owned(),
            document: ComposerDocument::from_plain_text(""),
        }))
        .expect("buffer msg_rx probe before manager poll");

    let manager_task = executor::spawn(manager.run());
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);

    let first = tokio::time::timeout_at(deadline, event_rx.recv())
        .await
        .expect("first event arrives")
        .expect("event stream open");
    let second = tokio::time::timeout_at(deadline, event_rx.recv())
        .await
        .expect("second event arrives")
        .expect("event stream open");

    assert!(
        matches!(
            first,
            CoreEvent::Timeline(TimelineEvent::SendCompleted {
                request_id,
                ref event_id,
                ..
            }) if request_id == send_rid && event_id == "$ordered-sent:example.invalid"
        ),
        "terminal_rx must drain SendCompleted before falling through to msg_rx; got first={first:?}, second={second:?}"
    );
    assert!(
        matches!(
            second,
            CoreEvent::OperationFailed { request_id, .. } if request_id == probe_rid
        ),
        "msg_rx probe should follow SendCompleted; got second={second:?}"
    );

    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    msg_tx
        .send(TimelineMessage::Shutdown {
            acknowledged: Some(shutdown_tx),
        })
        .await
        .expect("enqueue shutdown");
    tokio::time::timeout_at(deadline, shutdown_rx)
        .await
        .expect("manager shutdown completes")
        .expect("shutdown acknowledged");
    let _ = manager_task.await;
}

#[tokio::test]
async fn deferred_sync_deliveries_coalesce_and_preserve_causal_order() {
    let server = MatrixMockServer::new().await;
    let client = server.client_builder().build().await;
    let room_id = room_id!("!coalesce-sync:example.invalid");
    let session = Arc::new(MatrixClientSession::from_client_for_testing(
        client.clone(),
        SessionInfo {
            homeserver: server.server().uri(),
            user_id: client.user_id().expect("mock user id").to_string(),
            device_id: client.device_id().expect("mock device id").to_string(),
            authentication_method: SessionAuthenticationMethod::Unknown,
        },
    ));
    let cp_gen1 = seed_gap_checkpoint(&server, &client, &session, room_id, 1, 1).await;
    let cp_gen2_older = MatrixRoomSubscriptionCheckpoint::from_gap_for_testing(
        2,
        2,
        2,
        &cp_gen1.inserted_gap_handle().expect("gap handle"),
    );
    let cp_gen2_newer = MatrixRoomSubscriptionCheckpoint::from_gap_for_testing(
        2,
        3,
        3,
        &cp_gen1.inserted_gap_handle().expect("gap handle"),
    );

    let key = TimelineKey::room(AccountKey(session.info.user_id.clone()), room_id.as_str());
    let (tx, mut rx) = mpsc::channel(1);
    tx.try_send(TimelineActorMessage::OwnReadReceiptChanged)
        .expect("prefill actor mailbox");
    let handle = TimelineActorHandle {
        tx,
        control_tx: None,
        thread_summary_projection: ThreadSummaryProjectionIngress::channel().0,
        position_rx: None,
        task: None,
        auxiliary_tasks: Vec::new(),
        subscription_generation: Some(1),
        enqueue_context: None,
    };

    let mut manager = live_tail_test_manager(HashMap::from([(key.clone(), handle)]));
    manager.deliver_sync_update_to_actor(
        &key,
        SyncActorDelivery::RoomSubscriptionCheckpoint(cp_gen1.clone()),
    );
    manager.deliver_sync_update_to_actor(&key, SyncActorDelivery::UpdateSubscriptionGeneration(2));
    manager.deliver_sync_update_to_actor(
        &key,
        SyncActorDelivery::RoomSubscriptionCheckpoint(cp_gen2_older),
    );
    manager.deliver_sync_update_to_actor(
        &key,
        SyncActorDelivery::RoomSubscriptionCheckpoint(cp_gen2_newer.clone()),
    );
    manager.deliver_sync_update_to_actor(
        &key,
        SyncActorDelivery::GlobalResponseCommitted(GlobalResponseCommit::new(1, 2)),
    );
    manager.deliver_sync_update_to_actor(
        &key,
        SyncActorDelivery::GlobalResponseCommitted(GlobalResponseCommit::new(1, 3)),
    );

    assert_eq!(
        manager.sync_deliveries.tasks.len(),
        1,
        "repeated deferred sync updates for one actor coalesce onto a single permit waiter"
    );

    let (msg_tx, msg_rx) = mpsc::channel(8);
    manager.msg_tx = msg_tx.clone();
    manager.msg_rx = msg_rx;
    let manager_task = executor::spawn(manager.run());
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);

    // Drain the prefill message so the deferred reservations can flush.
    assert!(matches!(
        tokio::time::timeout_at(deadline, rx.recv())
            .await
            .expect("prefill drain"),
        Some(TimelineActorMessage::OwnReadReceiptChanged)
    ));

    let first = tokio::time::timeout_at(deadline, rx.recv())
        .await
        .expect("pre-generation checkpoint delivered")
        .expect("mailbox open");
    assert!(matches!(
        first,
        TimelineActorMessage::RoomSubscriptionCheckpoint(cp) if cp.same_response_as(&cp_gen1)
    ));

    let second = tokio::time::timeout_at(deadline, rx.recv())
        .await
        .expect("generation advance delivered")
        .expect("mailbox open");
    assert!(matches!(
        second,
        TimelineActorMessage::UpdateSubscriptionGeneration(2)
    ));

    let third = tokio::time::timeout_at(deadline, rx.recv())
        .await
        .expect("latest post-generation checkpoint delivered")
        .expect("mailbox open");
    assert!(matches!(
        third,
        TimelineActorMessage::RoomSubscriptionCheckpoint(cp) if cp.same_response_as(&cp_gen2_newer)
    ));

    let fourth = tokio::time::timeout_at(deadline, rx.recv())
        .await
        .expect("latest global commit delivered")
        .expect("mailbox open");
    assert!(matches!(
        fourth,
        TimelineActorMessage::GlobalResponseCommitted(commit)
            if commit == GlobalResponseCommit::new(1, 3)
    ));

    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    msg_tx
        .send(TimelineMessage::Shutdown {
            acknowledged: Some(shutdown_tx),
        })
        .await
        .expect("enqueue shutdown");
    tokio::time::timeout_at(deadline, shutdown_rx)
        .await
        .expect("manager shutdown completes")
        .expect("shutdown acknowledged");
    let _ = manager_task.await;
}

#[tokio::test]
async fn sync_delivery_supervisor_discards_stale_epoch_after_clear_and_cancels_all() {
    let key = TimelineKey::room(
        AccountKey("@alice:example.invalid".to_owned()),
        "!supervisor-lifecycle:example.invalid",
    );
    let (tx, mut rx) = mpsc::channel(1);
    tx.try_send(TimelineActorMessage::OwnReadReceiptChanged)
        .expect("prefill capacity-1 mailbox");
    let handle = TimelineActorHandle {
        tx: tx.clone(),
        control_tx: None,
        thread_summary_projection: ThreadSummaryProjectionIngress::channel().0,
        position_rx: None,
        task: None,
        auxiliary_tasks: Vec::new(),
        subscription_generation: Some(1),
        enqueue_context: None,
    };
    let timelines = HashMap::from([(key.clone(), handle)]);

    let mut supervisor = SyncDeliverySupervisor::default();
    supervisor.deliver_or_defer(
        &key,
        &timelines[&key],
        SyncActorDelivery::GlobalResponseCommitted(GlobalResponseCommit::new(1, 1)),
    );
    assert!(supervisor.has_pending(&key));
    assert_eq!(supervisor.tasks.len(), 1);

    // Clearing the key drops the pending entry; when the already-spawned old
    // waiter resolves with a permit, the epoch guard discards it without
    // sending anything to the actor.
    supervisor.clear_key(&key);
    assert!(!supervisor.has_pending(&key));
    assert!(matches!(
        rx.try_recv(),
        Ok(TimelineActorMessage::OwnReadReceiptChanged)
    ));
    let stale_after_clear = supervisor
        .tasks
        .next()
        .await
        .expect("old reservation waiter resolves once capacity returns");
    supervisor.complete_reservation(stale_after_clear, &timelines);
    assert!(!supervisor.has_pending(&key));
    assert!(supervisor.tasks.is_empty());
    assert!(
        rx.try_recv().is_err(),
        "stale completion after clear_key must not send to the mailbox"
    );

    // A defer -> clear -> defer cycle transiently holds two waiters; the stale
    // waiter's completion is discarded while the newer epoch stays pending
    // until shutdown calls `cancel_all`.
    tx.try_send(TimelineActorMessage::OwnReadReceiptChanged)
        .expect("prefill mailbox for replace cycle");
    supervisor.deliver_or_defer(
        &key,
        &timelines[&key],
        SyncActorDelivery::GlobalResponseCommitted(GlobalResponseCommit::new(1, 2)),
    );
    // Poll once while full so the old waiter registers on the FIFO semaphore
    // ahead of the post-replace waiter.
    assert!(supervisor.tasks.next().now_or_never().is_none());
    supervisor.clear_key(&key);
    supervisor.deliver_or_defer(
        &key,
        &timelines[&key],
        SyncActorDelivery::GlobalResponseCommitted(GlobalResponseCommit::new(1, 3)),
    );
    assert!(supervisor.tasks.next().now_or_never().is_none());
    assert!(supervisor.has_pending(&key));
    assert_eq!(supervisor.tasks.len(), 2);

    assert!(matches!(
        rx.try_recv(),
        Ok(TimelineActorMessage::OwnReadReceiptChanged)
    ));
    let stale_after_replace = supervisor
        .tasks
        .next()
        .await
        .expect("stale pre-replace waiter resolves first");
    supervisor.complete_reservation(stale_after_replace, &timelines);
    assert!(
        supervisor.has_pending(&key),
        "stale epoch completion must leave the newer pending entry untouched"
    );
    assert!(
        rx.try_recv().is_err(),
        "stale epoch completion must not send to the mailbox"
    );

    supervisor.cancel_all();
    assert_eq!(supervisor.pending_len(), 0);
    assert!(supervisor.tasks.is_empty());
    assert!(
        rx.try_recv().is_err(),
        "cancel_all must drop pending deliveries and waiters without sending"
    );
}
