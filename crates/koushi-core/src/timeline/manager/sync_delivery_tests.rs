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
use koushi_sdk::MatrixCommittedRoomTimelineCheckpoint as MatrixRoomSubscriptionCheckpoint;
use koushi_state::ComposerDocument;
use matrix_sdk::ruma::{OwnedRoomId, OwnedTransactionId, event_id, room_id};
use matrix_sdk::send_queue::{RoomSendQueueUpdate, SendQueueUpdate};
use tokio::sync::{Barrier, broadcast, mpsc, oneshot};

use crate::executor;

use super::super::actor::{
    ThreadSummaryProjectionIngress, TimelineActorHandle, TimelineActorMessage,
};
use super::super::gap_repair::{GlobalResponseCommit, SyncActorDelivery, SyncDeliverySupervisor};
use super::super::outbound_send::{
    GlobalSendCompletionObserverFuture, SendCompletionRegistration, SendEnqueueSuccess,
    run_global_send_completion_observer,
};
use super::super::test_support::{fake_rid, live_tail_test_manager};
use super::TimelineMessage;

fn test_actor_handle(
    tx: mpsc::Sender<TimelineActorMessage>,
    task: Option<executor::JoinHandle<()>>,
) -> TimelineActorHandle {
    TimelineActorHandle {
        tx,
        control_tx: None,
        thread_summary_projection: ThreadSummaryProjectionIngress::channel().0,
        position_rx: None,
        task,
        auxiliary_tasks: Vec::new(),
        subscription_generation: Some(1),
        enqueue_context: None,
    }
}

#[tokio::test(start_paused = true)]
async fn held_actor_mailbox_does_not_stall_checkpoint_commit_or_send_terminal() {
    let account_key = AccountKey("@alice:example.invalid".to_owned());
    let held_room_id = room_id!("!held-mailbox:example.invalid");
    let open_room_id = room_id!("!open-mailbox:example.invalid");
    let sent_event_id = event_id!("$sent-under-pressure:example.invalid");
    let held_key = TimelineKey::room(account_key.clone(), held_room_id.as_str());
    let open_key = TimelineKey::room(account_key, open_room_id.as_str());
    let checkpoint =
        MatrixRoomSubscriptionCheckpoint::for_testing(held_room_id.to_owned(), 1, 1, Some(1));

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
    let held_handle = test_actor_handle(held_tx, Some(held_task));

    let (open_tx, mut open_rx) = mpsc::channel(8);
    let open_handle = test_actor_handle(open_tx, None);

    let mut manager = live_tail_test_manager(HashMap::from([
        (held_key.clone(), held_handle),
        (open_key.clone(), open_handle),
    ]));
    manager.room_subscription_service_epoch = 1;
    manager.global_response_commit = Some(GlobalResponseCommit::new(1, 0));
    let (event_tx, mut event_rx) = broadcast::channel(32);
    manager.event_tx = event_tx;
    let (msg_tx, msg_rx) = mpsc::channel(32);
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

    let send_rid = fake_rid(239_301);
    let mut registration = SendCompletionRegistration::begin(
        Arc::clone(&manager.send_completion),
        manager.terminal_ingress.clone(),
        held_key.clone(),
        "txn-held-mailbox".to_owned(),
        None,
        send_rid,
        false,
    );
    registration.activate();
    registration.bind("sdk-txn-held-mailbox".to_owned());

    let manager_task = executor::spawn(manager.run());
    let pre_barrier_deadline = tokio::time::Instant::now() + Duration::from_secs(2);

    // Deliver a room checkpoint and a global response commit while `held_key`'s
    // mailbox is full, then settle a bound outbound send via the global observer.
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
    updates_tx
        .send(SendQueueUpdate {
            room_id: held_room_id.to_owned(),
            update: RoomSendQueueUpdate::SentEvent {
                transaction_id: OwnedTransactionId::from("sdk-txn-held-mailbox"),
                event_id: sent_event_id.to_owned(),
            },
        })
        .expect("enqueue SentEvent update");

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
}

#[tokio::test(start_paused = true)]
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
}

#[tokio::test(start_paused = true)]
async fn global_observer_sent_event_before_enqueue_worker_bind_still_settles_send_completed() {
    let key = TimelineKey::room(
        AccountKey("@alice:example.invalid".to_owned()),
        "!observer-before-bind:example.invalid",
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

    // Registration is active but NOT yet bound; the global observer sits above
    // `send_enqueue_workers` in `biased` select!, so `SentEvent` is observed
    // before the enqueue worker runs `bind_with_handle`.
    let send_rid = fake_rid(239_315);
    let mut registration = SendCompletionRegistration::begin(
        Arc::clone(&manager.send_completion),
        manager.terminal_ingress.clone(),
        key.clone(),
        "client-txn-early".to_owned(),
        None,
        send_rid,
        false,
    );
    registration.activate();
    updates_tx
        .send(SendQueueUpdate {
            room_id: OwnedRoomId::try_from(key.room_id()).expect("room id"),
            update: RoomSendQueueUpdate::SentEvent {
                transaction_id: OwnedTransactionId::from("sdk-txn-early"),
                event_id: event_id!("$early-sent:example.invalid").to_owned(),
            },
        })
        .expect("buffer SentEvent before worker binds");
    manager.spawn_send_enqueue_future(registration, async {
        Ok(SendEnqueueSuccess::terminal_only(
            "sdk-txn-early".to_owned(),
        ))
    });

    let manager_task = executor::spawn(manager.run());
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    let completed = tokio::time::timeout_at(deadline, event_rx.recv())
        .await
        .expect("SendCompleted arrives after worker binds buffered terminal")
        .expect("event stream open");
    assert!(
        matches!(
            completed,
            CoreEvent::Timeline(TimelineEvent::SendCompleted {
                request_id,
                key: ref emitted_key,
                ref event_id,
                ..
            }) if request_id == send_rid
                && emitted_key == &key
                && event_id == "$early-sent:example.invalid"
        ),
        "early SentEvent must settle cleanly once enqueue worker binds; got {completed:?}"
    );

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
}

#[tokio::test(start_paused = true)]
async fn intermediate_generation_update_is_delivered_before_its_parked_checkpoint() {
    let room_id = room_id!("!intermediate-generation:example.invalid");
    let key = TimelineKey::room(
        AccountKey("@alice:example.invalid".to_owned()),
        room_id.as_str(),
    );
    let cp_gen2 = MatrixRoomSubscriptionCheckpoint::for_testing(room_id.to_owned(), 2, 2, Some(2));

    // The actor sits at generation 1 with a full mailbox while the room goes
    // 1 -> 2 -> 3 and a gen-2 checkpoint (which may be gap-bearing) is parked.
    let (tx, mut rx) = mpsc::channel(1);
    tx.try_send(TimelineActorMessage::OwnReadReceiptChanged)
        .expect("prefill capacity-1 mailbox");
    let timelines = HashMap::from([(key.clone(), test_actor_handle(tx, None))]);

    let mut supervisor = SyncDeliverySupervisor::default();
    for delivery in [
        SyncActorDelivery::UpdateSubscriptionGeneration(2),
        SyncActorDelivery::RoomSubscriptionCheckpoint(cp_gen2.clone()),
        SyncActorDelivery::UpdateSubscriptionGeneration(3),
    ] {
        supervisor.deliver_or_defer(&key, &timelines[&key], delivery);
    }
    assert_eq!(
        supervisor.tasks.len(),
        1,
        "the three deliveries coalesce onto a single permit waiter"
    );
    assert!(matches!(
        rx.try_recv(),
        Ok(TimelineActorMessage::OwnReadReceiptChanged)
    ));

    let delivered = drain_deferred_sync_deliveries(&mut supervisor, &timelines, &mut rx).await;
    assert!(!supervisor.has_pending(&key));
    assert_eq!(
        delivered.len(),
        3,
        "the coalesced gen-3 advance must not swallow the intermediate gen-2 step"
    );
    assert!(matches!(
        &delivered[0],
        TimelineActorMessage::UpdateSubscriptionGeneration(2)
    ));
    assert!(matches!(
        &delivered[1],
        TimelineActorMessage::RoomSubscriptionCheckpoint(cp) if cp.same_response_as(&cp_gen2)
    ));
    assert!(matches!(
        &delivered[2],
        TimelineActorMessage::UpdateSubscriptionGeneration(3)
    ));

    let mut gate = ActorSubscriptionGate::at(1);
    for message in &delivered {
        gate.deliver(message);
    }
    assert_eq!(
        gate.accepted_checkpoint_generations,
        vec![2],
        "the checkpoint is accepted at its exact generation, so its live-edge gap \
         repair is not skipped"
    );
    assert!(
        gate.dropped_checkpoint_generations.is_empty(),
        "a checkpoint delivered at a mismatched generation is dropped by the actor"
    );
    assert_eq!(gate.generation, Some(3));
}

#[tokio::test(start_paused = true)]
async fn parked_checkpoint_is_preceded_by_its_own_generation_through_a_longer_advance() {
    let room_id = room_id!("!parked-generation-chain:example.invalid");
    let key = TimelineKey::room(
        AccountKey("@alice:example.invalid".to_owned()),
        room_id.as_str(),
    );
    let cp_gen2 = MatrixRoomSubscriptionCheckpoint::for_testing(room_id.to_owned(), 2, 2, Some(2));

    let (tx, mut rx) = mpsc::channel(1);
    tx.try_send(TimelineActorMessage::OwnReadReceiptChanged)
        .expect("prefill capacity-1 mailbox");
    let timelines = HashMap::from([(key.clone(), test_actor_handle(tx, None))]);

    // Two generation advances coalesce past the parked gen-2 checkpoint. The
    // replayed step must be the checkpoint's own generation, and the coalesced
    // maximum still lands after it.
    let mut supervisor = SyncDeliverySupervisor::default();
    for delivery in [
        SyncActorDelivery::UpdateSubscriptionGeneration(2),
        SyncActorDelivery::RoomSubscriptionCheckpoint(cp_gen2.clone()),
        SyncActorDelivery::UpdateSubscriptionGeneration(3),
        SyncActorDelivery::UpdateSubscriptionGeneration(4),
    ] {
        supervisor.deliver_or_defer(&key, &timelines[&key], delivery);
    }
    assert!(matches!(
        rx.try_recv(),
        Ok(TimelineActorMessage::OwnReadReceiptChanged)
    ));

    let delivered = drain_deferred_sync_deliveries(&mut supervisor, &timelines, &mut rx).await;
    assert!(!supervisor.has_pending(&key));
    assert_eq!(delivered.len(), 3);
    assert!(matches!(
        &delivered[0],
        TimelineActorMessage::UpdateSubscriptionGeneration(2)
    ));
    assert!(matches!(
        &delivered[1],
        TimelineActorMessage::RoomSubscriptionCheckpoint(cp) if cp.same_response_as(&cp_gen2)
    ));
    assert!(matches!(
        &delivered[2],
        TimelineActorMessage::UpdateSubscriptionGeneration(4)
    ));

    let mut gate = ActorSubscriptionGate::at(1);
    for message in &delivered {
        gate.deliver(message);
    }
    assert_eq!(gate.accepted_checkpoint_generations, vec![2]);
    assert!(gate.dropped_checkpoint_generations.is_empty());
    assert_eq!(gate.generation, Some(4));
}

/// Drains `supervisor` into the pre-filled capacity-1 mailbox, returning the
/// messages the mailbox received in delivery order.
async fn drain_deferred_sync_deliveries(
    supervisor: &mut SyncDeliverySupervisor,
    timelines: &HashMap<TimelineKey, TimelineActorHandle>,
    rx: &mut mpsc::Receiver<TimelineActorMessage>,
) -> Vec<TimelineActorMessage> {
    let mut delivered = Vec::new();
    while let Some(completion) = supervisor.tasks.next().await {
        supervisor.complete_reservation(completion, timelines);
        while let Ok(message) = rx.try_recv() {
            delivered.push(message);
        }
    }
    delivered
}

/// Models `TimelineActor`'s room checkpoint gate: a checkpoint is only accepted
/// when its generation is exactly the actor's expected generation, and only an
/// accepted gap-bearing checkpoint queues
/// `TimelineGapRepairTrigger::LiveEdge` (`actor.rs`, `handle_msg`).
struct ActorSubscriptionGate {
    generation: Option<u64>,
    accepted_checkpoint_generations: Vec<u64>,
    dropped_checkpoint_generations: Vec<u64>,
}

impl ActorSubscriptionGate {
    fn at(generation: u64) -> Self {
        Self {
            generation: Some(generation),
            accepted_checkpoint_generations: Vec::new(),
            dropped_checkpoint_generations: Vec::new(),
        }
    }

    fn deliver(&mut self, message: &TimelineActorMessage) {
        match message {
            TimelineActorMessage::UpdateSubscriptionGeneration(generation) => {
                self.generation = Some(*generation);
            }
            TimelineActorMessage::RoomSubscriptionCheckpoint(checkpoint) => {
                if self.generation == Some(checkpoint.generation()) {
                    self.accepted_checkpoint_generations
                        .push(checkpoint.generation());
                } else {
                    self.dropped_checkpoint_generations
                        .push(checkpoint.generation());
                }
            }
            _ => {}
        }
    }
}

#[tokio::test(start_paused = true)]
async fn deferred_sync_deliveries_coalesce_and_preserve_causal_order() {
    let room_id = room_id!("!coalesce-sync:example.invalid");
    let key = TimelineKey::room(
        AccountKey("@alice:example.invalid".to_owned()),
        room_id.as_str(),
    );
    let cp_gen1 = MatrixRoomSubscriptionCheckpoint::for_testing(room_id.to_owned(), 1, 1, Some(1));
    let cp_gen3_older =
        MatrixRoomSubscriptionCheckpoint::for_testing(room_id.to_owned(), 3, 2, Some(2));
    let cp_gen3_newer =
        MatrixRoomSubscriptionCheckpoint::for_testing(room_id.to_owned(), 3, 3, Some(3));

    let (tx, mut rx) = mpsc::channel(1);
    tx.try_send(TimelineActorMessage::OwnReadReceiptChanged)
        .expect("prefill actor mailbox");
    let handle = test_actor_handle(tx.clone(), None);

    let mut manager = live_tail_test_manager(HashMap::from([(key.clone(), handle)]));
    // Phase 1: pre-generation checkpoint + generation advance + coalesced global commits.
    manager.deliver_sync_update_to_actor(
        &key,
        SyncActorDelivery::RoomSubscriptionCheckpoint(cp_gen1.clone()),
    );
    manager.deliver_sync_update_to_actor(&key, SyncActorDelivery::UpdateSubscriptionGeneration(2));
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
    let phase1_deadline = tokio::time::Instant::now() + Duration::from_secs(2);

    // Drain the prefill message so the deferred reservations can flush.
    assert!(matches!(
        tokio::time::timeout_at(phase1_deadline, rx.recv())
            .await
            .expect("prefill drain"),
        Some(TimelineActorMessage::OwnReadReceiptChanged)
    ));

    let first = tokio::time::timeout_at(phase1_deadline, rx.recv())
        .await
        .expect("pre-generation checkpoint delivered")
        .expect("mailbox open");
    assert!(matches!(
        first,
        TimelineActorMessage::RoomSubscriptionCheckpoint(cp) if cp.same_response_as(&cp_gen1)
    ));

    let second = tokio::time::timeout_at(phase1_deadline, rx.recv())
        .await
        .expect("generation advance delivered")
        .expect("mailbox open");
    assert!(matches!(
        second,
        TimelineActorMessage::UpdateSubscriptionGeneration(2)
    ));

    let third = tokio::time::timeout_at(phase1_deadline, rx.recv())
        .await
        .expect("latest global commit delivered")
        .expect("mailbox open");
    assert!(matches!(
        third,
        TimelineActorMessage::GlobalResponseCommitted(commit)
            if commit == GlobalResponseCommit::new(1, 3)
    ));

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

    // Phase 2: generation advance + multiple post-generation checkpoints coalesce
    // directly through SyncDeliverySupervisor in exact causal order.
    let (tx2, mut rx2) = mpsc::channel(1);
    tx2.try_send(TimelineActorMessage::OwnReadReceiptChanged)
        .expect("prefill phase 2 mailbox");
    let timelines = HashMap::from([(key.clone(), test_actor_handle(tx2, None))]);
    let mut supervisor = SyncDeliverySupervisor::default();
    supervisor.deliver_or_defer(
        &key,
        &timelines[&key],
        SyncActorDelivery::UpdateSubscriptionGeneration(3),
    );
    supervisor.deliver_or_defer(
        &key,
        &timelines[&key],
        SyncActorDelivery::RoomSubscriptionCheckpoint(cp_gen3_older),
    );
    supervisor.deliver_or_defer(
        &key,
        &timelines[&key],
        SyncActorDelivery::RoomSubscriptionCheckpoint(cp_gen3_newer.clone()),
    );
    supervisor.deliver_or_defer(
        &key,
        &timelines[&key],
        SyncActorDelivery::GlobalResponseCommitted(GlobalResponseCommit::new(1, 4)),
    );
    supervisor.deliver_or_defer(
        &key,
        &timelines[&key],
        SyncActorDelivery::GlobalResponseCommitted(GlobalResponseCommit::new(1, 5)),
    );
    assert_eq!(supervisor.tasks.len(), 1);

    let mut delivered = Vec::new();
    assert!(matches!(
        rx2.try_recv(),
        Ok(TimelineActorMessage::OwnReadReceiptChanged)
    ));
    while let Some(completion) = supervisor.tasks.next().await {
        supervisor.complete_reservation(completion, &timelines);
        while let Ok(msg) = rx2.try_recv() {
            delivered.push(msg);
        }
    }
    assert!(!supervisor.has_pending(&key));
    assert_eq!(delivered.len(), 3);
    assert!(matches!(
        &delivered[0],
        TimelineActorMessage::UpdateSubscriptionGeneration(3)
    ));
    assert!(matches!(
        &delivered[1],
        TimelineActorMessage::RoomSubscriptionCheckpoint(cp) if cp.same_response_as(&cp_gen3_newer)
    ));
    assert!(matches!(
        &delivered[2],
        TimelineActorMessage::GlobalResponseCommitted(commit)
            if *commit == GlobalResponseCommit::new(1, 5)
    ));
}

#[tokio::test(start_paused = true)]
async fn sync_delivery_supervisor_cancels_on_clear_and_handles_removed_replaced_closed_and_shutdown()
 {
    let key = TimelineKey::room(
        AccountKey("@alice:example.invalid".to_owned()),
        "!supervisor-lifecycle:example.invalid",
    );
    let (tx, mut rx) = mpsc::channel(1);
    tx.try_send(TimelineActorMessage::OwnReadReceiptChanged)
        .expect("prefill capacity-1 mailbox");
    let mut timelines = HashMap::from([(key.clone(), test_actor_handle(tx.clone(), None))]);

    let mut supervisor = SyncDeliverySupervisor::default();
    supervisor.deliver_or_defer(
        &key,
        &timelines[&key],
        SyncActorDelivery::GlobalResponseCommitted(GlobalResponseCommit::new(1, 1)),
    );
    assert!(supervisor.has_pending(&key));
    assert_eq!(supervisor.tasks.len(), 1);
    // Poll once while full so the waiter is parked on `reserve_owned()`.
    assert!(supervisor.tasks.next().now_or_never().is_none());

    // 1. `clear_key` immediately cancels the parked waiter even while the
    // mailbox stays full, and discards its completion without sending.
    supervisor.clear_key(&key);
    assert!(!supervisor.has_pending(&key));
    let cancelled_completion = supervisor
        .tasks
        .next()
        .now_or_never()
        .flatten()
        .expect("clear_key must cancel parked reserve_owned waiter immediately");
    supervisor.complete_reservation(cancelled_completion, &timelines);
    assert!(supervisor.tasks.is_empty());
    assert!(matches!(
        rx.try_recv(),
        Ok(TimelineActorMessage::OwnReadReceiptChanged)
    ));
    assert!(
        rx.try_recv().is_err(),
        "cancelled completion after clear_key must not send to the mailbox"
    );

    // 2. Actor replacement: even if an older waiter already obtained a permit
    // before `clear_key` + replace, the epoch guard discards it without sending
    // to either actor, and new deliveries go to the replacement mailbox.
    tx.try_send(TimelineActorMessage::OwnReadReceiptChanged)
        .expect("prefill old mailbox for replace cycle");
    supervisor.deliver_or_defer(
        &key,
        &timelines[&key],
        SyncActorDelivery::GlobalResponseCommitted(GlobalResponseCommit::new(1, 2)),
    );
    assert!(matches!(
        rx.try_recv(),
        Ok(TimelineActorMessage::OwnReadReceiptChanged)
    ));
    let stale_ready_permit = supervisor
        .tasks
        .next()
        .await
        .expect("old waiter resolves with permit before clear_key");

    let (new_tx, mut new_rx) = mpsc::channel(1);
    new_tx
        .try_send(TimelineActorMessage::OwnReadReceiptChanged)
        .expect("prefill replacement mailbox");
    supervisor.clear_key(&key);
    timelines.insert(key.clone(), test_actor_handle(new_tx, None));
    supervisor.deliver_or_defer(
        &key,
        &timelines[&key],
        SyncActorDelivery::GlobalResponseCommitted(GlobalResponseCommit::new(1, 3)),
    );
    supervisor.complete_reservation(stale_ready_permit, &timelines);
    assert!(
        supervisor.has_pending(&key),
        "stale epoch completion must leave the replacement entry untouched"
    );
    assert!(
        rx.try_recv().is_err(),
        "stale permit must not send to old mailbox"
    );
    assert!(matches!(
        new_rx.try_recv(),
        Ok(TimelineActorMessage::OwnReadReceiptChanged)
    ));
    let replacement_completion = supervisor
        .tasks
        .next()
        .await
        .expect("replacement waiter resolves once capacity returns");
    supervisor.complete_reservation(replacement_completion, &timelines);
    assert!(!supervisor.has_pending(&key));
    assert!(matches!(
        new_rx.try_recv(),
        Ok(TimelineActorMessage::GlobalResponseCommitted(commit))
            if commit == GlobalResponseCommit::new(1, 3)
    ));

    // 3. Removed actor: if the actor is removed from `timelines` without
    // `clear_key`, `complete_reservation` drops the pending entry cleanly.
    let (rem_tx, mut rem_rx) = mpsc::channel(1);
    rem_tx
        .try_send(TimelineActorMessage::OwnReadReceiptChanged)
        .expect("prefill removable actor mailbox");
    timelines.insert(key.clone(), test_actor_handle(rem_tx, None));
    supervisor.deliver_or_defer(
        &key,
        &timelines[&key],
        SyncActorDelivery::GlobalResponseCommitted(GlobalResponseCommit::new(1, 4)),
    );
    assert!(supervisor.has_pending(&key));
    timelines.remove(&key);
    assert!(matches!(
        rem_rx.try_recv(),
        Ok(TimelineActorMessage::OwnReadReceiptChanged)
    ));
    let removed_completion = supervisor
        .tasks
        .next()
        .await
        .expect("waiter resolves after mailbox drains");
    supervisor.complete_reservation(removed_completion, &timelines);
    assert!(!supervisor.has_pending(&key));
    assert!(
        rem_rx.try_recv().is_err(),
        "removed actor must not receive deferred delivery"
    );

    // 4. Closed actor mailbox: fast path drops closed sends and deferred
    // waiter cleans up when receiver drops.
    let (closed_tx, closed_rx) = mpsc::channel(1);
    closed_tx
        .try_send(TimelineActorMessage::OwnReadReceiptChanged)
        .expect("prefill closable mailbox");
    timelines.insert(key.clone(), test_actor_handle(closed_tx, None));
    supervisor.deliver_or_defer(
        &key,
        &timelines[&key],
        SyncActorDelivery::GlobalResponseCommitted(GlobalResponseCommit::new(1, 5)),
    );
    drop(closed_rx);
    let closed_completion = supervisor
        .tasks
        .next()
        .await
        .expect("waiter resolves when mailbox closes");
    supervisor.complete_reservation(closed_completion, &timelines);
    assert!(!supervisor.has_pending(&key));
    supervisor.deliver_or_defer(
        &key,
        &timelines[&key],
        SyncActorDelivery::GlobalResponseCommitted(GlobalResponseCommit::new(1, 6)),
    );
    assert!(!supervisor.has_pending(&key));
    assert!(supervisor.tasks.is_empty());

    // 5. Shutdown `cancel_all` drops pending entries and all waiters without sending.
    let (shut_tx, mut shut_rx) = mpsc::channel(1);
    shut_tx
        .try_send(TimelineActorMessage::OwnReadReceiptChanged)
        .expect("prefill shutdown mailbox");
    timelines.insert(key.clone(), test_actor_handle(shut_tx, None));
    supervisor.deliver_or_defer(
        &key,
        &timelines[&key],
        SyncActorDelivery::GlobalResponseCommitted(GlobalResponseCommit::new(1, 7)),
    );
    assert_eq!(supervisor.pending_len(), 1);
    assert_eq!(supervisor.tasks.len(), 1);
    supervisor.cancel_all();
    assert_eq!(supervisor.pending_len(), 0);
    assert!(supervisor.tasks.is_empty());
    assert!(matches!(
        shut_rx.try_recv(),
        Ok(TimelineActorMessage::OwnReadReceiptChanged)
    ));
    assert!(
        shut_rx.try_recv().is_err(),
        "cancel_all must drop pending deliveries and waiters without sending"
    );
}
