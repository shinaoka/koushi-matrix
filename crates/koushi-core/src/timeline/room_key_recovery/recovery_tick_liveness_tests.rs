//! #1482: actor-level liveness regressions for `RoomKeyRecoveryTick`.
//!
//! `TimelineActor::handle_room_key_recovery_tick` previously awaited outbound
//! room-key recovery HTTP (`download_room_key_from_backup`,
//! `request_room_key_for_event`) and crypto-store lookups directly on the
//! `TimelineActor` mailbox loop. While that HTTP request was held, unrelated
//! pending-send publication (`RefreshPendingSendProjection`) and incoming live
//! timeline diffs stalled behind it.

use std::sync::{
    Arc, Condvar, Mutex,
    atomic::{AtomicUsize, Ordering},
};
use std::time::Duration;

use koushi_diagnostics::DiagnosticValue;
use koushi_protocol::{
    event::{CoreEvent, TimelineDiff, TimelineEvent, TimelineItemId},
    ids::{AccountKey, TimelineKey, TimelineKind},
};
use koushi_sdk::MatrixClientSession;
use koushi_state::SessionInfo;
use matrix_sdk::{
    ruma::{RoomId, event_id, events::AnySyncTimelineEvent, serde::Raw, user_id},
    test_utils::mocks::MatrixMockServer,
};
use matrix_sdk_test::{JoinedRoomBuilder, event_factory::EventFactory};
use matrix_sdk_ui::timeline::TimelineFocus;
use tokio::sync::{broadcast, mpsc, oneshot};
use wiremock::{
    Mock, ResponseTemplate,
    matchers::{method, path_regex},
};

use super::super::{
    actor::{TimelineActor, TimelineActorHandle, TimelineActorMessage},
    outbound_send::{PendingSendPhase, PendingSendProjection, pending_send_item},
    recovery_model::{RecoveryStage, RecoveryStepOutcome},
    relay::koushi_timeline_builder,
    test_support::{fake_rid, live_tail_test_manager},
};
use crate::link_preview::LinkPreviewContext;

const LIVENESS_TIMEOUT: Duration = Duration::from_secs(3);
const SETUP_TIMEOUT: Duration = Duration::from_secs(10);

struct HeldHttp {
    entered: oneshot::Receiver<()>,
    barrier: Arc<(Mutex<bool>, Condvar)>,
    hits: Arc<AtomicUsize>,
    _guard: wiremock::MockGuard,
}

impl Drop for HeldHttp {
    fn drop(&mut self) {
        self.release();
    }
}

impl HeldHttp {
    async fn mount(
        server: &MatrixMockServer,
        verb: &'static str,
        path: &'static str,
        status: u16,
        body: serde_json::Value,
    ) -> Self {
        let barrier = Arc::new((Mutex::new(false), Condvar::new()));
        let waiting = barrier.clone();
        let hits = Arc::new(AtomicUsize::new(0));
        let hit_counter = hits.clone();
        let (entered_tx, entered) = oneshot::channel();
        let entered_tx = Mutex::new(Some(entered_tx));
        let guard = Mock::given(method(verb))
            .and(path_regex(path))
            .respond_with(move |_: &wiremock::Request| {
                hit_counter.fetch_add(1, Ordering::SeqCst);
                if let Some(sender) = entered_tx.lock().unwrap().take() {
                    let _ = sender.send(());
                }
                let (lock, wake) = &*waiting;
                let mut released = lock.lock().unwrap();
                while !*released {
                    released = wake.wait(released).unwrap();
                }
                ResponseTemplate::new(status).set_body_json(body.clone())
            })
            .mount_as_scoped(server.server())
            .await;
        Self {
            entered,
            barrier,
            hits,
            _guard: guard,
        }
    }

    async fn wait_entered(&mut self) {
        tokio::time::timeout(SETUP_TIMEOUT, &mut self.entered)
            .await
            .expect("SDK must reach held HTTP endpoint")
            .expect("held HTTP entered signal");
    }

    fn release(&self) {
        let (lock, wake) = &*self.barrier;
        *lock.lock().unwrap() = true;
        wake.notify_all();
    }

    fn hits(&self) -> usize {
        self.hits.load(Ordering::SeqCst)
    }
}

fn has_recovery_stage_since(
    cursor: koushi_diagnostics::test_support::DetailCursor,
    stage: &'static str,
) -> bool {
    koushi_diagnostics::test_support::detail_records_since(cursor)
        .iter()
        .any(|record| {
            record.event.source == "core.room_key_recovery"
                && record.event.stage == "stage"
                && record.event.fields.iter().any(|field| {
                    field.key == "stage" && field.value == DiagnosticValue::Token(stage)
                })
        })
}

async fn wait_for_recovery_stage(
    cursor: koushi_diagnostics::test_support::DetailCursor,
    stage: &'static str,
) {
    tokio::time::timeout(SETUP_TIMEOUT, async {
        loop {
            if has_recovery_stage_since(cursor, stage) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("expected room_key_recovery diagnostic stage '{stage}'"));
}

fn encrypted_utd_event(event_id: &str) -> (String, Raw<AnySyncTimelineEvent>) {
    let mut group_session = matrix_sdk_base::crypto::vodozemac::megolm::GroupSession::new(
        matrix_sdk_base::crypto::vodozemac::megolm::SessionConfig::version_2(),
    );
    let sender_key = matrix_sdk_base::crypto::vodozemac::olm::Account::new()
        .identity_keys()
        .curve25519
        .to_base64();
    let ciphertext = group_session.encrypt("synthetic secret").to_base64();
    let session_id = group_session.session_id();
    let now_ts = matrix_sdk::ruma::MilliSecondsSinceUnixEpoch::now().0;
    let raw = Raw::from_json_string(
        serde_json::json!({
            "type": "m.room.encrypted",
            "event_id": event_id,
            "sender": "@bob:example.invalid",
            "origin_server_ts": now_ts,
            "content": {
                "algorithm": "m.megolm.v1.aes-sha2",
                "sender_key": sender_key,
                "ciphertext": ciphertext,
                "session_id": session_id,
                "device_id": "BOBDEVICE"
            }
        })
        .to_string(),
    )
    .expect("valid encrypted timeline event JSON");
    (session_id, raw)
}

fn diff_contains_item_id(diffs: &[TimelineDiff], target: &TimelineItemId) -> bool {
    diffs.iter().any(|diff| match diff {
        TimelineDiff::Reset { items } => items.iter().any(|item| &item.id == target),
        TimelineDiff::PushFront { item }
        | TimelineDiff::PushBack { item }
        | TimelineDiff::Insert { item, .. }
        | TimelineDiff::Set { item, .. } => &item.id == target,
        _ => false,
    })
}

async fn wait_for_event_match<F>(
    events: &mut broadcast::Receiver<CoreEvent>,
    predicate: F,
    timeout: Duration,
    label: &str,
) where
    F: Fn(&CoreEvent) -> bool,
{
    tokio::time::timeout(timeout, async {
        loop {
            match events.recv().await {
                Ok(event) if predicate(&event) => break,
                Ok(_) => {}
                Err(broadcast::error::RecvError::Lagged(_)) => {}
                Err(broadcast::error::RecvError::Closed) => {
                    panic!("actor event stream closed while waiting for {label}");
                }
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("timed out waiting for {label}"));
}

struct RecoveryTickFixture {
    server: MatrixMockServer,
    key: TimelineKey,
    actor_generation: u64,
    actor: TimelineActorHandle,
    events: broadcast::Receiver<CoreEvent>,
    session_id: String,
    _manager: super::super::manager::TimelineManagerActor,
    action_drain: crate::executor::JoinHandle<()>,
}

impl RecoveryTickFixture {
    async fn spawn_with_utd(room_name: &str) -> Self {
        let server = MatrixMockServer::new().await;
        let client = server.client_builder().build().await;
        let room_id_owned =
            matrix_sdk::ruma::OwnedRoomId::try_from(format!("!{room_name}:example.invalid"))
                .expect("valid test room id");
        let room_id: &RoomId = &room_id_owned;
        let me = user_id!("@me:example.invalid");
        let bob = user_id!("@bob:example.invalid");
        let room = server.sync_joined_room(&client, room_id).await;
        let factory = EventFactory::new().room(room_id).sender(bob);
        server
            .sync_room(
                &client,
                JoinedRoomBuilder::new(room_id)
                    .add_state_event(factory.room_encryption())
                    .add_timeline_event(
                        factory
                            .text_msg("Initial message")
                            .event_id(event_id!("$initial-recovery-tick:example.invalid"))
                            .into_raw_sync(),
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
            .expect("live timeline"),
        );
        let session = Arc::new(MatrixClientSession::from_client_for_testing(
            client.clone(),
            SessionInfo {
                homeserver: server.server().uri(),
                user_id: me.to_string(),
                device_id: "SYNTHETIC".into(),
                authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
            },
        ));
        let key = TimelineKey {
            account_key: AccountKey(me.to_string()),
            kind: TimelineKind::Room {
                room_id: room_id.to_string(),
            },
        };
        let mut manager = live_tail_test_manager(Default::default());
        let (action_tx, mut action_rx) = mpsc::channel(256);
        manager.action_tx = action_tx;
        let action_drain =
            crate::executor::spawn(async move { while action_rx.recv().await.is_some() {} });
        manager.event_tx = broadcast::channel(1024).0;
        let mut events = manager.event_tx.subscribe();
        let actor_generation = manager
            .timeline_actor_generations
            .activate_after_quiescence(&key)
            .await
            .generation;
        let actor = TimelineActor::spawn_unclaimed(
            key.clone(),
            Arc::clone(&timeline),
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
            actor_generation,
            None,
            Default::default(),
            manager.terminal_ingress.clone(),
            manager.msg_tx.clone(),
            None,
            Default::default(),
        )
        .await;

        wait_for_event_match(
            &mut events,
            |event| {
                matches!(
                    event,
                    CoreEvent::Timeline(TimelineEvent::InitialItems { .. })
                )
            },
            SETUP_TIMEOUT,
            "InitialItems",
        )
        .await;

        let utd_event_id = "$utd-recovery-tick:example.invalid";
        let (session_id, utd_raw) = encrypted_utd_event(utd_event_id);
        let checking_local_cursor = koushi_diagnostics::test_support::detail_cursor();
        server
            .sync_room(
                &client,
                JoinedRoomBuilder::new(room_id).add_timeline_event(utd_raw),
            )
            .await;
        let target = TimelineItemId::Event {
            event_id: utd_event_id.to_owned(),
        };
        wait_for_event_match(
            &mut events,
            |event| {
                matches!(
                    event,
                    CoreEvent::Timeline(TimelineEvent::ItemsUpdated { diffs, .. })
                        if diff_contains_item_id(diffs, &target)
                )
            },
            SETUP_TIMEOUT,
            "UTD ItemsUpdated",
        )
        .await;
        wait_for_recovery_stage(checking_local_cursor, "checking_local").await;

        Self {
            server,
            key,
            actor_generation,
            actor,
            events,
            session_id,
            _manager: manager,
            action_drain,
        }
    }

    async fn send_tick(&self, attempt: u32) {
        assert!(
            self.actor
                .send(TimelineActorMessage::RoomKeyRecoveryTick {
                    session_id: self.session_id.clone(),
                    attempt,
                    actor_generation: self.actor_generation,
                })
                .await
        );
    }

    async fn advance_to_requesting_own_devices(&self, attempt: u32) {
        let checking_backup_cursor = koushi_diagnostics::test_support::detail_cursor();
        self.send_tick(attempt).await;
        wait_for_recovery_stage(checking_backup_cursor, "checking_backup").await;

        let requesting_cursor = koushi_diagnostics::test_support::detail_cursor();
        self.send_tick(attempt).await;
        wait_for_recovery_stage(requesting_cursor, "requesting_own_devices").await;
    }

    async fn stop(self) {
        self.stop_actor().await;
    }

    async fn stop_actor(self) -> MatrixMockServer {
        tokio::time::timeout(LIVENESS_TIMEOUT, self.actor.stop())
            .await
            .expect("actor stop must settle promptly even with held recovery HTTP");
        self.action_drain.abort();
        self.server
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn held_room_key_recovery_tick_publishes_pending_items_and_diffs() {
    let _diagnostic_lock = koushi_diagnostics::test_support::lock_async().await;
    let mut fixture = RecoveryTickFixture::spawn_with_utd("issue-1482-recovery-tick").await;

    let mut held = HeldHttp::mount(
        &fixture.server,
        "PUT",
        r"/sendToDevice/m\.room_key_request/",
        200,
        serde_json::json!({}),
    )
    .await;

    fixture.advance_to_requesting_own_devices(1).await;

    let repairing_olm_cursor = koushi_diagnostics::test_support::detail_cursor();
    fixture.send_tick(1).await;
    held.wait_entered().await;

    // A duplicate tick for the same (session, attempt, stage) while in flight
    // must be ignored rather than spawning a second outbound HTTP request.
    fixture.send_tick(1).await;

    // While the recovery-tick HTTP wait is held, pending-send publication and
    // unrelated incoming diffs must continue progressing on the actor loop.
    let pending_txn = "pending-during-recovery-tick";
    let pending_projection = PendingSendProjection {
        lifecycle_trace: None,
        key: fixture.key.clone(),
        sequence: 1,
        client_txn_id: pending_txn.to_owned(),
        item: pending_send_item(
            pending_txn,
            "Pending message while recovery tick is held",
            None,
            None,
            Some("@me:example.invalid"),
        ),
        sdk_transaction_id: None,
        handle: None,
        terminal_event_id: None,
        phase: PendingSendPhase::Pending,
    };
    let (ack_tx, ack_rx) = oneshot::channel();
    assert!(
        fixture
            .actor
            .send(TimelineActorMessage::RefreshPendingSendProjection {
                actor_generation: fixture.actor_generation,
                projections: vec![pending_projection],
                acknowledged: ack_tx,
            })
            .await
    );
    let accepted = tokio::time::timeout(LIVENESS_TIMEOUT, ack_rx)
        .await
        .expect("actor must handle pending refresh while RoomKeyRecoveryTick HTTP is held")
        .expect("pending refresh ack channel");
    assert!(accepted, "pending refresh must be accepted");
    let pending_id = TimelineItemId::Transaction {
        transaction_id: pending_txn.to_owned(),
    };
    wait_for_event_match(
        &mut fixture.events,
        |event| {
            matches!(
                event,
                CoreEvent::Timeline(TimelineEvent::ItemsUpdated { diffs, .. })
                    if diff_contains_item_id(diffs, &pending_id)
            )
        },
        LIVENESS_TIMEOUT,
        "pending send ItemsUpdated",
    )
    .await;

    // Exercise the real actor diff path while the recovery HTTP request is
    // still held behind the barrier (matches timeline_mutations/liveness.rs).
    let (diff_ack_tx, diff_ack_rx) = oneshot::channel();
    assert!(
        fixture
            .actor
            .send(TimelineActorMessage::TestInjectDiff {
                diffs: vec![eyeball_im::VectorDiff::Clear],
                projections: Default::default(),
                acknowledged: diff_ack_tx,
            })
            .await
    );
    tokio::time::timeout(LIVENESS_TIMEOUT, diff_ack_rx)
        .await
        .expect("actor must apply incoming diffs while RoomKeyRecoveryTick HTTP is held")
        .expect("injected diff ack channel");
    wait_for_event_match(
        &mut fixture.events,
        |event| {
            matches!(
                event,
                CoreEvent::Timeline(TimelineEvent::ItemsUpdated { diffs, .. })
                    if diffs.iter().any(|diff| matches!(diff, TimelineDiff::Clear | TimelineDiff::Remove { .. }))
            )
        },
        LIVENESS_TIMEOUT,
        "incoming diff ItemsUpdated",
    )
    .await;

    assert_eq!(
        held.hits(),
        1,
        "duplicate tick while step is in flight must not issue a second HTTP request"
    );

    held.release();
    wait_for_recovery_stage(repairing_olm_cursor, "repairing_olm").await;
    fixture.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn held_room_key_recovery_tick_failure_stale_and_teardown_settle_cleanly() {
    let _diagnostic_lock = koushi_diagnostics::test_support::lock_async().await;
    let fixture = RecoveryTickFixture::spawn_with_utd("issue-1482-recovery-tick-fail").await;

    let mut held = HeldHttp::mount(
        &fixture.server,
        "PUT",
        r"/sendToDevice/m\.room_key_request/",
        403,
        serde_json::json!({ "errcode": "M_FORBIDDEN", "error": "Synthetic refusal" }),
    )
    .await;

    fixture.advance_to_requesting_own_devices(1).await;

    let fail_cursor = koushi_diagnostics::test_support::detail_cursor();
    fixture.send_tick(1).await;
    held.wait_entered().await;

    // Stale actor_generation and stale stage completions must be ignored.
    assert!(
        fixture
            .actor
            .send(TimelineActorMessage::RoomKeyRecoveryStepFinished {
                session_id: fixture.session_id.clone(),
                attempt: 1,
                stage: RecoveryStage::RequestingOwnDevices,
                actor_generation: fixture.actor_generation + 99,
                outcome: RecoveryStepOutcome::OwnDeviceRequestQueued,
            })
            .await
    );
    assert!(
        fixture
            .actor
            .send(TimelineActorMessage::RoomKeyRecoveryStepFinished {
                session_id: fixture.session_id.clone(),
                attempt: 1,
                stage: RecoveryStage::CheckingBackup,
                actor_generation: fixture.actor_generation,
                outcome: RecoveryStepOutcome::BackupImported,
            })
            .await
    );
    let (barrier_tx, barrier_rx) = oneshot::channel();
    assert!(
        fixture
            .actor
            .send(TimelineActorMessage::Barrier(barrier_tx))
            .await
    );
    tokio::time::timeout(LIVENESS_TIMEOUT, barrier_rx)
        .await
        .expect("actor must stay responsive after stale step completions")
        .expect("barrier ack");
    assert!(
        !has_recovery_stage_since(fail_cursor, "repairing_olm")
            && !has_recovery_stage_since(fail_cursor, "key_received"),
        "stale step completions must not advance the recovery state machine"
    );

    // Releasing the 500 error settles attempt 1 as TemporarilyFailed and arms
    // attempt 2 (CheckingLocal).
    held.release();
    wait_for_recovery_stage(fail_cursor, "temporarily_failed").await;
    wait_for_recovery_stage(fail_cursor, "checking_local").await;
    drop(held);

    // Drive attempt 2 into a new held HTTP request, then stop the actor while
    // the request is still held: teardown must abort the worker and return
    // promptly without hanging.
    let mut held_for_teardown = HeldHttp::mount(
        &fixture.server,
        "PUT",
        r"/sendToDevice/m\.room_key_request/",
        200,
        serde_json::json!({}),
    )
    .await;
    fixture.advance_to_requesting_own_devices(2).await;
    fixture.send_tick(2).await;
    held_for_teardown.wait_entered().await;

    let _server = fixture.stop_actor().await;
    held_for_teardown.release();
    drop(held_for_teardown);
}
