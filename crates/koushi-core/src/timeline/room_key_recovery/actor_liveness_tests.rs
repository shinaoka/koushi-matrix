//! #1482: actor-level liveness tests proving `RequestRoomKey` network waits do
//! not block `TimelineActor` publication of pending sends or incoming diffs.

use std::sync::{
    Arc, Condvar, Mutex,
    atomic::{AtomicUsize, Ordering},
};
use std::time::Duration;

use koushi_diagnostics::DiagnosticValue;
use koushi_protocol::{
    command::KeyRequestOrigin,
    event::{
        CoreEvent, RoomEvent, RoomKeyRequestStage, RoomKeyRequestWithheldCode, TimelineDiff,
        TimelineEvent, TimelineItem, TimelineItemId,
    },
    failure::{CoreFailure, TimelineFailureKind},
    ids::{AccountKey, TimelineKey},
};
use koushi_sdk::MatrixClientSession;
use koushi_state::SessionInfo;
use matrix_sdk::{
    ruma::{
        event_id,
        events::room::encrypted::{
            EncryptedEventScheme, MegolmV1AesSha2ContentInit, RoomEncryptedEventContent,
        },
        room_id,
    },
    test_utils::mocks::MatrixMockServer,
};
use matrix_sdk_test::{JoinedRoomBuilder, User, event_factory::EventFactory};
use matrix_sdk_ui::timeline::TimelineFocus;
use tokio::sync::{broadcast, mpsc, oneshot};
use wiremock::{
    Mock, ResponseTemplate,
    matchers::{method, path_regex},
};

use super::super::{
    actor::{TimelineActor, TimelineActorHandle, TimelineActorMessage},
    outbound_send::{PendingSendPhase, PendingSendProjection, pending_send_item},
    relay::koushi_timeline_builder,
    test_support::{fake_rid, live_tail_test_manager},
};
use super::DecryptRetryNetworkOutcome;
use crate::executor;
use crate::link_preview::LinkPreviewContext;

const UTD_EVENT_ID: &str = "$utd-request-key:example.invalid";
const UTD_SESSION_ID: &str = "synthetic-megolm-session-1482";
const UTD_EVENT_ID_2: &str = "$utd-request-key-2:example.invalid";
const UTD_SESSION_ID_2: &str = "synthetic-megolm-session-1482-b";
const PENDING_TXN_ID: &str = "synthetic-pending-1482";
const LIVENESS: Duration = Duration::from_secs(2);

struct HeldHttp {
    entered: oneshot::Receiver<()>,
    barrier: Arc<(Mutex<bool>, Condvar)>,
}

impl Drop for HeldHttp {
    fn drop(&mut self) {
        self.release();
    }
}

impl HeldHttp {
    fn release(&self) {
        let (lock, wake) = &*self.barrier;
        *lock.lock().unwrap() = true;
        wake.notify_all();
    }

    async fn response(
        server: &MatrixMockServer,
        verb: &'static str,
        path: &'static str,
        body: serde_json::Value,
        status: u16,
    ) -> Self {
        let barrier = Arc::new((Mutex::new(false), Condvar::new()));
        let waiting = barrier.clone();
        let (entered_tx, entered) = oneshot::channel();
        let entered_tx = Mutex::new(Some(entered_tx));
        Mock::given(method(verb))
            .and(path_regex(path))
            .respond_with(move |_: &wiremock::Request| {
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
            .mount(server.server())
            .await;
        Self { entered, barrier }
    }

    async fn sequence(
        server: &MatrixMockServer,
        verb: &'static str,
        path: &'static str,
        responses: Vec<(u16, serde_json::Value, bool)>,
    ) -> Vec<Self> {
        let mut handles = Vec::with_capacity(responses.len());
        let mut slots = Vec::with_capacity(responses.len());
        for (status, body, held) in responses {
            let (entered_tx, entered) = oneshot::channel();
            let barrier = Arc::new((Mutex::new(!held), Condvar::new()));
            slots.push((
                Mutex::new(Some(entered_tx)),
                status,
                body,
                Arc::clone(&barrier),
            ));
            handles.push(Self { entered, barrier });
        }
        let slots = Arc::new(slots);
        let next = Arc::new(AtomicUsize::new(0));
        Mock::given(method(verb))
            .and(path_regex(path))
            .respond_with(move |_: &wiremock::Request| {
                let index = next.fetch_add(1, Ordering::SeqCst);
                let slot_index = index.min(slots.len().saturating_sub(1));
                let (entered_tx, status, body, barrier) = &slots[slot_index];
                if let Some(sender) = entered_tx.lock().unwrap().take() {
                    let _ = sender.send(());
                }
                let (lock, wake) = &**barrier;
                let mut released = lock.lock().unwrap();
                while !*released {
                    released = wake.wait(released).unwrap();
                }
                ResponseTemplate::new(*status).set_body_json(body.clone())
            })
            .mount(server.server())
            .await;
        handles
    }

    async fn wait(&mut self) {
        tokio::time::timeout(Duration::from_secs(10), &mut self.entered)
            .await
            .expect("SDK must reach held HTTP")
            .unwrap();
    }
}

struct RequestRoomKeyFixture {
    server: MatrixMockServer,
    key: TimelineKey,
    actor_generation: u64,
    events: broadcast::Receiver<CoreEvent>,
    actor: Option<TimelineActorHandle>,
    drain: Option<executor::JoinHandle<()>>,
}

impl Drop for RequestRoomKeyFixture {
    fn drop(&mut self) {
        if let Some(task) = self.drain.take() {
            task.abort();
        }
    }
}

fn synthetic_utd_event(
    factory: &EventFactory,
    event_id: &matrix_sdk::ruma::EventId,
    session_id: &str,
) -> matrix_sdk::ruma::serde::Raw<matrix_sdk::ruma::events::AnySyncTimelineEvent> {
    factory
        .event(RoomEncryptedEventContent::new(
            EncryptedEventScheme::MegolmV1AesSha2(
                MegolmV1AesSha2ContentInit {
                    ciphertext: concat!(
                        "AwgAEtABPRMavuZMDJrPo6pGQP4qVmpcuapuXtzKXJyi3YpEsjSWdzuRKIgJzD4P",
                        "cSqJM1A8kzxecTQNJsC5q22+KSFEPxPnI4ltpm7GFowSoPSW9+bFdnlfUzEP1jPq",
                        "YevHAsMJp2fRKkzQQbPordrUk1gNqEpGl4BYFeRqKl9GPdKFwy45huvQCLNNueql",
                        "CFZVoYMuhxrfyMiJJAVNTofkr2um2mKjDTlajHtr39pTG8k0eOjSXkLOSdZvNOMz",
                        "hGhSaFNeERSA2G2YbeknOvU7MvjiO0AKuxaAe1CaVhAI14FCgzrJ8g0y5nly+n7x",
                        "QzL2G2Dn8EoXM5Iqj8W99iokQoVsSrUEnaQ1WnSIfewvDDt4LCaD/w7PGETMCQ"
                    )
                    .to_owned(),
                    sender_key: "DeHIg4gwhClxzFYcmNntPNF9YtsdZbmMy8+3kzCMXHA".to_owned(),
                    device_id: "BOBDEVICE".into(),
                    session_id: session_id.to_owned(),
                }
                .into(),
            ),
            None,
        ))
        .event_id(event_id)
        .into_raw_sync()
}

impl RequestRoomKeyFixture {
    async fn new() -> Self {
        Self::new_with_events(&[(
            event_id!("$utd-request-key:example.invalid"),
            UTD_SESSION_ID,
        )])
        .await
    }

    async fn with_two_utd_events() -> Self {
        Self::new_with_events(&[
            (
                event_id!("$utd-request-key:example.invalid"),
                UTD_SESSION_ID,
            ),
            (
                event_id!("$utd-request-key-2:example.invalid"),
                UTD_SESSION_ID_2,
            ),
        ])
        .await
    }

    async fn new_with_events(utd_events: &[(&matrix_sdk::ruma::EventId, &'static str)]) -> Self {
        let server = MatrixMockServer::new().await;
        let client = server
            .client_builder()
            .logged_in_with_token("synthetic".into(), User::Alice.into(), "SYNTHETIC".into())
            .build()
            .await;
        let room_id = room_id!("!request-room-key:example.invalid");
        let room = server.sync_joined_room(&client, room_id).await;
        let factory = EventFactory::new().room(room_id).sender(User::Bob);
        let mut joined = JoinedRoomBuilder::new(room_id).add_state_event(factory.room_encryption());
        for &(id, session_id) in utd_events {
            joined = joined.add_timeline_event(synthetic_utd_event(&factory, id, session_id));
        }
        server.sync_room(&client, joined).await;

        let timeline = Arc::new(
            koushi_timeline_builder(
                &room,
                TimelineFocus::Live {
                    hide_threaded_events: false,
                },
            )
            .build()
            .await
            .expect("live timeline"),
        );
        let session = Arc::new(MatrixClientSession::from_client_for_testing(
            client,
            SessionInfo {
                homeserver: server.uri(),
                user_id: User::Alice.to_string(),
                device_id: "SYNTHETIC".into(),
                authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
            },
        ));
        let key = TimelineKey::room(AccountKey(User::Alice.to_string()), room_id.to_string());
        let mut manager = live_tail_test_manager(Default::default());
        let (action_tx, mut action_rx) = mpsc::channel(64);
        manager.action_tx = action_tx;
        let drain = executor::spawn(async move { while action_rx.recv().await.is_some() {} });
        manager.event_tx = broadcast::channel(256).0;
        let events = manager.event_tx.subscribe();
        let actor_generation = manager
            .timeline_actor_generations
            .activate_after_quiescence(&key)
            .await
            .generation;
        let actor = TimelineActor::spawn_unclaimed(
            key.clone(),
            timeline,
            Arc::clone(&session),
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

        let mut fixture = Self {
            server,
            key,
            actor_generation,
            events,
            actor: Some(actor),
            drain: Some(drain),
        };
        let expected_ids: Vec<String> =
            utd_events.iter().map(|(id, _)| (*id).to_string()).collect();
        fixture
            .wait_for(Duration::from_secs(10), "initial_utd", |event| {
                matches!(
                    event,
                    CoreEvent::Timeline(TimelineEvent::InitialItems { items, .. })
                    if expected_ids.iter().all(|expected| {
                        items.iter().any(|item| matches!(&item.id, TimelineItemId::Event { event_id } if event_id == expected))
                    })
                )
            })
            .await;
        fixture
    }

    async fn wait_for(
        &mut self,
        timeout: Duration,
        stage: &str,
        predicate: impl Fn(&CoreEvent) -> bool,
    ) {
        tokio::time::timeout(timeout, async {
            loop {
                let event = self.events.recv().await.expect("event stream open");
                if predicate(&event) {
                    return;
                }
            }
        })
        .await
        .unwrap_or_else(|_| panic!("stage {stage} stalled while RequestRoomKey HTTP remains held"));
    }

    fn pending_projection(&self) -> PendingSendProjection {
        PendingSendProjection {
            lifecycle_trace: None,
            key: self.key.clone(),
            sequence: 1,
            client_txn_id: PENDING_TXN_ID.into(),
            item: pending_send_item(
                PENDING_TXN_ID,
                "Synthetic pending while key request held",
                None,
                None,
                Some(User::Alice.as_str()),
            ),
            sdk_transaction_id: None,
            handle: None,
            terminal_event_id: None,
            phase: PendingSendPhase::Pending,
        }
    }

    fn actor(&self) -> &TimelineActorHandle {
        self.actor.as_ref().expect("actor still running")
    }

    async fn decrypt_retry_operation(&self, event_id: &str) -> Option<u64> {
        let (response, answer) = oneshot::channel();
        assert!(
            self.actor()
                .send(TimelineActorMessage::TestDecryptRetryOperation {
                    event_id: event_id.to_owned(),
                    response,
                })
                .await
        );
        tokio::time::timeout(LIVENESS, answer)
            .await
            .expect("actor must report decrypt-retry operation")
            .unwrap()
    }

    async fn observe_decrypt_retry_network_finished(
        &self,
    ) -> mpsc::UnboundedReceiver<(String, u64, DecryptRetryNetworkOutcome)> {
        let (tx, rx) = mpsc::unbounded_channel();
        let (acknowledged, ready) = oneshot::channel();
        assert!(
            self.actor()
                .send(
                    TimelineActorMessage::TestObserveDecryptRetryNetworkFinished {
                        tx,
                        acknowledged,
                    }
                )
                .await
        );
        tokio::time::timeout(LIVENESS, ready)
            .await
            .expect("actor must install decrypt-retry network finish observer")
            .unwrap();
        rx
    }

    async fn stop(mut self) {
        if let Some(actor) = self.actor.take() {
            actor.stop().await;
        }
        if let Some(task) = self.drain.take() {
            task.abort();
            let _ = task.await;
        }
    }
}

fn is_pending_update(event: &CoreEvent) -> bool {
    matches!(event, CoreEvent::Timeline(TimelineEvent::ItemsUpdated { diffs, .. }) if diffs.iter().any(|diff| {
        let item: Option<&TimelineItem> = match diff {
            TimelineDiff::PushFront { item }
            | TimelineDiff::PushBack { item }
            | TimelineDiff::Insert { item, .. }
            | TimelineDiff::Set { item, .. } => Some(item),
            TimelineDiff::Reset { items } => {
                return items.iter().any(|item| {
                    matches!(&item.id, TimelineItemId::Transaction { transaction_id } if transaction_id == PENDING_TXN_ID)
                });
            }
            _ => None,
        };
        item.is_some_and(|item| {
            matches!(&item.id, TimelineItemId::Transaction { transaction_id } if transaction_id == PENDING_TXN_ID)
        })
    }))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn held_request_room_key_publishes_pending_items_and_diffs() {
    let _diagnostic_lock = koushi_diagnostics::test_support::lock_async().await;
    let mut fixture = RequestRoomKeyFixture::new().await;
    let mut held = HeldHttp::response(
        &fixture.server,
        "PUT",
        "/sendToDevice/m\\.room_key_request/",
        serde_json::json!({}),
        200,
    )
    .await;

    assert!(
        fixture
            .actor()
            .send(TimelineActorMessage::RequestRoomKey {
                request_id: Some(fake_rid(10)),
                event_id: UTD_EVENT_ID.to_owned(),
                origin: KeyRequestOrigin::User,
            })
            .await
    );
    fixture
        .wait_for(Duration::from_secs(10), "key_request_sent", |event| {
            matches!(
                event,
                CoreEvent::Room(RoomEvent::RoomKeyRequestStateChanged {
                    event_id,
                    stage: RoomKeyRequestStage::Sent,
                    ..
                }) if event_id == UTD_EVENT_ID
            )
        })
        .await;
    held.wait().await;

    // While the /sendToDevice/m.room_key_request HTTP wait is held, the actor
    // must still publish pending sends and apply incoming timeline diffs.
    let (acknowledged, accepted) = oneshot::channel();
    assert!(
        fixture
            .actor()
            .send(TimelineActorMessage::RefreshPendingSendProjection {
                actor_generation: fixture.actor_generation,
                projections: vec![fixture.pending_projection()],
                acknowledged,
            })
            .await
    );
    assert!(
        tokio::time::timeout(LIVENESS, accepted)
            .await
            .expect("actor must handle pending refresh while RequestRoomKey HTTP is held")
            .unwrap()
    );
    fixture
        .wait_for(LIVENESS, "pending_publication", is_pending_update)
        .await;

    let (diff_ack_tx, diff_ack_rx) = oneshot::channel();
    assert!(
        fixture
            .actor()
            .send(TimelineActorMessage::TestInjectDiff {
                diffs: vec![eyeball_im::VectorDiff::Clear],
                projections: Default::default(),
                acknowledged: diff_ack_tx,
            })
            .await
    );
    tokio::time::timeout(LIVENESS, diff_ack_rx)
        .await
        .expect("actor must apply incoming diffs while RequestRoomKey HTTP is held")
        .unwrap();
    fixture
        .wait_for(LIVENESS, "incoming_diff", |event| {
            matches!(
                event,
                CoreEvent::Timeline(TimelineEvent::ItemsUpdated { diffs, .. })
                if diffs.iter().any(|diff| matches!(diff, TimelineDiff::Clear | TimelineDiff::Remove { .. }))
            )
        })
        .await;

    drop(held);
    fixture.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn held_request_room_key_http_failure_settles_with_sdk_error_and_send_failed() {
    let _diagnostic_lock = koushi_diagnostics::test_support::lock_async().await;
    let mut fixture = RequestRoomKeyFixture::new().await;
    let mut held = HeldHttp::response(
        &fixture.server,
        "PUT",
        "/sendToDevice/m\\.room_key_request/",
        serde_json::json!({ "errcode": "M_FORBIDDEN", "error": "Synthetic refusal" }),
        403,
    )
    .await;

    assert!(
        fixture
            .actor()
            .send(TimelineActorMessage::RequestRoomKey {
                request_id: Some(fake_rid(11)),
                event_id: UTD_EVENT_ID.to_owned(),
                origin: KeyRequestOrigin::User,
            })
            .await
    );
    held.wait().await;
    drop(held);

    let mut saw_send_failed = false;
    let mut saw_operation_failed = false;
    tokio::time::timeout(Duration::from_secs(10), async {
        while !(saw_send_failed && saw_operation_failed) {
            match fixture.events.recv().await.expect("event stream open") {
                CoreEvent::Room(RoomEvent::RoomKeyRequestStateChanged {
                    event_id,
                    stage: RoomKeyRequestStage::SendFailed,
                    ..
                }) if event_id == UTD_EVENT_ID => saw_send_failed = true,
                CoreEvent::OperationFailed {
                    request_id,
                    failure:
                        CoreFailure::TimelineOperationFailed {
                            kind: TimelineFailureKind::Sdk,
                        },
                } if request_id == fake_rid(11) => saw_operation_failed = true,
                _ => {}
            }
        }
    })
    .await
    .expect("released HTTP failure must settle SendFailed and OperationFailed");

    fixture.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn held_request_room_key_withheld_settles_early_and_ignores_late_failure() {
    let _diagnostic_lock = koushi_diagnostics::test_support::lock_async().await;
    let mut fixture = RequestRoomKeyFixture::new().await;
    let mut held = HeldHttp::response(
        &fixture.server,
        "PUT",
        "/sendToDevice/m\\.room_key_request/",
        serde_json::json!({ "errcode": "M_FORBIDDEN", "error": "Synthetic late refusal" }),
        403,
    )
    .await;

    assert!(
        fixture
            .actor()
            .send(TimelineActorMessage::RequestRoomKey {
                request_id: Some(fake_rid(12)),
                event_id: UTD_EVENT_ID.to_owned(),
                origin: KeyRequestOrigin::User,
            })
            .await
    );
    held.wait().await;

    // While HTTP is still held, a to-device withheld observation settles immediately.
    assert!(
        fixture
            .actor()
            .send(TimelineActorMessage::RoomKeyWithheldObserved {
                room_id: fixture.key.room_id().to_owned(),
                session_id: UTD_SESSION_ID.to_owned(),
                code: "unverified",
            })
            .await
    );
    fixture
        .wait_for(LIVENESS, "early_withheld_settlement", |event| {
            matches!(
                event,
                CoreEvent::Room(RoomEvent::RoomKeyRequestStateChanged {
                    event_id,
                    stage: RoomKeyRequestStage::Withheld,
                    withheld_code: Some(RoomKeyRequestWithheldCode::Unverified),
                    ..
                }) if event_id == UTD_EVENT_ID
            )
        })
        .await;

    // Releasing the failing HTTP response afterwards must not regress Withheld or fail.
    drop(held);
    let (barrier_tx, barrier_rx) = oneshot::channel();
    assert!(
        fixture
            .actor()
            .send(TimelineActorMessage::Barrier(barrier_tx))
            .await
    );
    tokio::time::timeout(LIVENESS, barrier_rx)
        .await
        .expect("barrier completes")
        .unwrap();
    while let Ok(event) = fixture.events.try_recv() {
        assert!(
            !matches!(
                event,
                CoreEvent::Room(RoomEvent::RoomKeyRequestStateChanged {
                    stage: RoomKeyRequestStage::SendFailed,
                    ..
                })
            ) && !matches!(
                event,
                CoreEvent::OperationFailed { request_id, .. } if request_id == fake_rid(12)
            ),
            "late HTTP failure after early withheld settlement must be ignored: {event:?}"
        );
    }

    fixture.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn back_to_back_request_room_key_for_distinct_events_completes_both_outbound_sends() {
    let _diagnostic_lock = koushi_diagnostics::test_support::lock_async().await;
    let mut fixture = RequestRoomKeyFixture::with_two_utd_events().await;
    let mut finished_rx = fixture.observe_decrypt_retry_network_finished().await;
    let cursor = koushi_diagnostics::test_support::detail_cursor();
    let mut slots = HeldHttp::sequence(
        &fixture.server,
        "PUT",
        "/sendToDevice/m\\.room_key_request/",
        vec![
            (200, serde_json::json!({}), true),
            (200, serde_json::json!({}), false),
        ],
    )
    .await;
    let mut second_http = slots.pop().expect("second slot");
    let mut first_http = slots.pop().expect("first slot");

    assert!(
        fixture
            .actor()
            .send(TimelineActorMessage::RequestRoomKey {
                request_id: Some(fake_rid(20)),
                event_id: UTD_EVENT_ID.to_owned(),
                origin: KeyRequestOrigin::User,
            })
            .await
    );
    first_http.wait().await;
    let first_op = fixture
        .decrypt_retry_operation(UTD_EVENT_ID)
        .await
        .expect("first RequestRoomKey operation must be tracked by the actor");

    // A second RequestRoomKey for a distinct UTD event supersedes only the
    // retry wait/timer of the first event; it must not abort the first event's
    // independent outbound HTTP send.
    assert!(
        fixture
            .actor()
            .send(TimelineActorMessage::RequestRoomKey {
                request_id: Some(fake_rid(21)),
                event_id: UTD_EVENT_ID_2.to_owned(),
                origin: KeyRequestOrigin::User,
            })
            .await
    );
    let mut saw_first_still_waiting = false;
    let mut saw_second_sent = false;
    tokio::time::timeout(Duration::from_secs(10), async {
        while !(saw_first_still_waiting && saw_second_sent) {
            match fixture.events.recv().await.expect("event stream open") {
                CoreEvent::Room(RoomEvent::RoomKeyRequestStateChanged {
                    event_id,
                    stage: RoomKeyRequestStage::StillWaiting,
                    ..
                }) if event_id == UTD_EVENT_ID => saw_first_still_waiting = true,
                CoreEvent::Room(RoomEvent::RoomKeyRequestStateChanged {
                    event_id,
                    stage: RoomKeyRequestStage::Sent,
                    ..
                }) if event_id == UTD_EVENT_ID_2 => saw_second_sent = true,
                _ => {}
            }
        }
    })
    .await
    .expect("second RequestRoomKey must supersede first timer and publish Sent");
    let second_op = fixture
        .decrypt_retry_operation(UTD_EVENT_ID_2)
        .await
        .expect("second RequestRoomKey operation must be tracked by the actor");
    assert_ne!(
        first_op, second_op,
        "distinct events must run distinct decrypt-retry operations"
    );

    let saw_first_superseded = koushi_diagnostics::test_support::detail_records_since(cursor)
        .into_iter()
        .any(|record| {
            record.event.source == "core.decrypt_retry"
                && record.event.stage == "settled"
                && record.event.fields.iter().any(|field| {
                    field.key == "operation"
                        && field.value == DiagnosticValue::Correlation(first_op)
                })
                && record.event.fields.iter().any(|field| {
                    field.key == "result" && field.value == DiagnosticValue::Token("superseded")
                })
        });
    assert!(
        saw_first_superseded,
        "supersede must record settled(superseded) for UTD_EVENT_ID operation {first_op}"
    );

    // Release the held first HTTP response now that the second RequestRoomKey
    // has superseded the first timer; the superseded first operation must STILL
    // complete its outbound device request (was not aborted) alongside the
    // second operation.
    drop(first_http);
    second_http.wait().await;
    let mut first_finished = false;
    let mut second_finished = false;
    tokio::time::timeout(Duration::from_secs(3), async {
        while !(first_finished && second_finished) {
            let (event_id, op, outcome) = finished_rx
                .recv()
                .await
                .expect("decrypt-retry finish observer open");
            if event_id == UTD_EVENT_ID && op == first_op {
                assert_eq!(outcome, DecryptRetryNetworkOutcome::ReadyForTimeout);
                first_finished = true;
            } else if event_id == UTD_EVENT_ID_2 && op == second_op {
                assert_eq!(outcome, DecryptRetryNetworkOutcome::ReadyForTimeout);
                second_finished = true;
            }
        }
    })
    .await
    .expect("both distinct RequestRoomKey outbound sends must complete without aborting the first");

    let sent_ops: std::collections::BTreeSet<u64> =
        koushi_diagnostics::test_support::detail_records_since(cursor)
            .into_iter()
            .filter(|record| {
                record.event.source == "core.decrypt_retry"
                    && record.event.stage == "device_request"
                    && record.event.fields.iter().any(|field| {
                        field.key == "result" && field.value == DiagnosticValue::Token("sent")
                    })
            })
            .filter_map(|record| {
                record.event.fields.iter().find_map(|field| {
                    if field.key == "operation" {
                        match field.value {
                            DiagnosticValue::Correlation(op) => Some(op),
                            _ => None,
                        }
                    } else {
                        None
                    }
                })
            })
            .collect();
    assert!(
        sent_ops.contains(&first_op) && sent_ops.contains(&second_op),
        "expected device_request(sent) for both first_op={first_op} and second_op={second_op}, got {sent_ops:?}"
    );

    fixture.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn superseded_request_room_key_http_failure_still_reports_send_failed() {
    let _diagnostic_lock = koushi_diagnostics::test_support::lock_async().await;
    let mut fixture = RequestRoomKeyFixture::with_two_utd_events().await;
    let mut slots = HeldHttp::sequence(
        &fixture.server,
        "PUT",
        "/sendToDevice/m\\.room_key_request/",
        vec![
            (
                403,
                serde_json::json!({ "errcode": "M_FORBIDDEN", "error": "Synthetic first refusal" }),
                true,
            ),
            (200, serde_json::json!({}), false),
        ],
    )
    .await;
    let mut second_http = slots.pop().expect("second slot");
    let mut first_http = slots.pop().expect("first slot");

    assert!(
        fixture
            .actor()
            .send(TimelineActorMessage::RequestRoomKey {
                request_id: Some(fake_rid(22)),
                event_id: UTD_EVENT_ID.to_owned(),
                origin: KeyRequestOrigin::User,
            })
            .await
    );
    first_http.wait().await;

    assert!(
        fixture
            .actor()
            .send(TimelineActorMessage::RequestRoomKey {
                request_id: Some(fake_rid(23)),
                event_id: UTD_EVENT_ID_2.to_owned(),
                origin: KeyRequestOrigin::User,
            })
            .await
    );
    let mut saw_first_still_waiting = false;
    let mut saw_second_sent = false;
    tokio::time::timeout(Duration::from_secs(10), async {
        while !(saw_first_still_waiting && saw_second_sent) {
            match fixture.events.recv().await.expect("event stream open") {
                CoreEvent::Room(RoomEvent::RoomKeyRequestStateChanged {
                    event_id,
                    stage: RoomKeyRequestStage::StillWaiting,
                    ..
                }) if event_id == UTD_EVENT_ID => saw_first_still_waiting = true,
                CoreEvent::Room(RoomEvent::RoomKeyRequestStateChanged {
                    event_id,
                    stage: RoomKeyRequestStage::Sent,
                    ..
                }) if event_id == UTD_EVENT_ID_2 => saw_second_sent = true,
                _ => {}
            }
        }
    })
    .await
    .expect("second RequestRoomKey must supersede first timer and publish Sent");
    drop(first_http);
    second_http.wait().await;

    let mut saw_first_send_failed = false;
    let mut saw_first_operation_failed = false;
    tokio::time::timeout(Duration::from_secs(3), async {
        while !(saw_first_send_failed && saw_first_operation_failed) {
            match fixture.events.recv().await.expect("event stream open") {
                CoreEvent::Room(RoomEvent::RoomKeyRequestStateChanged {
                    event_id,
                    stage: RoomKeyRequestStage::SendFailed,
                    ..
                }) if event_id == UTD_EVENT_ID => saw_first_send_failed = true,
                CoreEvent::OperationFailed {
                    request_id,
                    failure:
                        CoreFailure::TimelineOperationFailed {
                            kind: TimelineFailureKind::Sdk,
                        },
                } if request_id == fake_rid(22) => saw_first_operation_failed = true,
                _ => {}
            }
        }
    })
    .await
    .expect("superseded RequestRoomKey HTTP failure must still report SendFailed and Sdk failure");

    fixture.stop().await;
}

struct ReleaseOnDrop(Arc<(Mutex<bool>, Condvar)>);

impl Drop for ReleaseOnDrop {
    fn drop(&mut self) {
        let (lock, wake) = &*self.0;
        *lock.lock().unwrap() = true;
        wake.notify_all();
    }
}

fn room_key_request_session_id(request: &wiremock::Request) -> Option<String> {
    let body: serde_json::Value = serde_json::from_slice(&request.body).ok()?;
    let messages = body.get("messages")?.as_object()?;
    for devices in messages.values() {
        let Some(devices) = devices.as_object() else {
            continue;
        };
        for content in devices.values() {
            if content.get("action").and_then(serde_json::Value::as_str) == Some("request")
                && let Some(session_id) = content
                    .get("body")
                    .and_then(|body| body.get("session_id"))
                    .and_then(serde_json::Value::as_str)
            {
                return Some(session_id.to_owned());
            }
        }
    }
    None
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn same_event_rerequest_aborts_held_outbound_send_and_completes_replacement() {
    // The timeout drops the mock server when it fires, so it belongs inside too.
    crate::wiremock_test_support::with_mock_servers(async {
        // Cover setup, actor mailbox sends, and shutdown as well as the timed observations.
        tokio::time::timeout(Duration::from_secs(60), check_same_event_rerequest())
            .await
            .expect("timed out waiting for the same-event re-request to abort the held send, complete its replacement, and stop the actor");
    })
    .await;
}

async fn check_same_event_rerequest() {
    let _diagnostic_lock = koushi_diagnostics::test_support::lock_async().await;
    let mut fixture = RequestRoomKeyFixture::with_two_utd_events().await;
    let mut finished_rx = fixture.observe_decrypt_retry_network_finished().await;
    let cursor = koushi_diagnostics::test_support::detail_cursor();

    let first_barrier = Arc::new((Mutex::new(false), Condvar::new()));
    let waiting_first = first_barrier.clone();
    let held_first = ReleaseOnDrop(first_barrier);
    let (first_entered_tx, first_entered) = oneshot::channel();
    let (replacement_entered_tx, replacement_entered) = oneshot::channel();
    let first_entered_tx = Mutex::new(Some(first_entered_tx));
    let replacement_entered_tx = Mutex::new(Some(replacement_entered_tx));
    let first_event_requests = Arc::new(AtomicUsize::new(0));

    Mock::given(method("PUT"))
        .and(path_regex("/sendToDevice/m\\.room_key_request/"))
        .respond_with(move |request: &wiremock::Request| {
            if room_key_request_session_id(request).as_deref() == Some(UTD_SESSION_ID) {
                if first_event_requests.fetch_add(1, Ordering::SeqCst) == 0 {
                    if let Some(sender) = first_entered_tx.lock().unwrap().take() {
                        let _ = sender.send(());
                    }
                    let (lock, wake) = &*waiting_first;
                    let mut released = lock.lock().unwrap();
                    while !*released {
                        released = wake.wait(released).unwrap();
                    }
                } else if let Some(sender) = replacement_entered_tx.lock().unwrap().take() {
                    let _ = sender.send(());
                }
            }
            ResponseTemplate::new(200).set_body_json(serde_json::json!({}))
        })
        .mount(fixture.server.server())
        .await;

    // 1. Start and hold the outbound sendToDevice PUT for UTD_EVENT_ID.
    assert!(
        fixture
            .actor()
            .send(TimelineActorMessage::RequestRoomKey {
                request_id: Some(fake_rid(24)),
                event_id: UTD_EVENT_ID.to_owned(),
                origin: KeyRequestOrigin::User,
            })
            .await
    );
    tokio::time::timeout(Duration::from_secs(10), first_entered)
        .await
        .expect("first outbound RequestRoomKey HTTP must enter mock")
        .unwrap();
    let first_op = fixture
        .decrypt_retry_operation(UTD_EVENT_ID)
        .await
        .expect("first operation must be active");

    // 2. Move decrypt_retry.pending to a distinct event so UTD_EVENT_ID's first
    //    outbound task stays in flight in decrypt_retry_network_tasks while a
    //    re-request for UTD_EVENT_ID is admitted rather than coalesced.
    assert!(
        fixture
            .actor()
            .send(TimelineActorMessage::RequestRoomKey {
                request_id: Some(fake_rid(25)),
                event_id: UTD_EVENT_ID_2.to_owned(),
                origin: KeyRequestOrigin::User,
            })
            .await
    );
    let mut saw_first_still_waiting = false;
    let mut saw_other_sent = false;
    tokio::time::timeout(Duration::from_secs(10), async {
        while !(saw_first_still_waiting && saw_other_sent) {
            match fixture.events.recv().await.expect("event stream open") {
                CoreEvent::Room(RoomEvent::RoomKeyRequestStateChanged {
                    event_id,
                    stage: RoomKeyRequestStage::StillWaiting,
                    ..
                }) if event_id == UTD_EVENT_ID => saw_first_still_waiting = true,
                CoreEvent::Room(RoomEvent::RoomKeyRequestStateChanged {
                    event_id,
                    stage: RoomKeyRequestStage::Sent,
                    ..
                }) if event_id == UTD_EVENT_ID_2 => saw_other_sent = true,
                _ => {}
            }
        }
    })
    .await
    .expect("distinct RequestRoomKey must supersede pending timer");
    assert_eq!(
        fixture.decrypt_retry_operation(UTD_EVENT_ID).await,
        Some(first_op),
        "held first outbound task must still be running before same-event re-request"
    );

    // 3. Re-request the room key for the SAME event while its first sendToDevice
    //    PUT is still held: handle_request_room_key must abort the in-flight
    //    task and spawn a replacement send.
    assert!(
        fixture
            .actor()
            .send(TimelineActorMessage::RequestRoomKey {
                request_id: Some(fake_rid(26)),
                event_id: UTD_EVENT_ID.to_owned(),
                origin: KeyRequestOrigin::User,
            })
            .await
    );
    fixture
        .wait_for(
            Duration::from_secs(10),
            "same_event_replacement_sent",
            |event| {
                matches!(
                    event,
                    CoreEvent::Room(RoomEvent::RoomKeyRequestStateChanged {
                        event_id,
                        request_id: Some(rid),
                        stage: RoomKeyRequestStage::Sent,
                        ..
                    }) if event_id == UTD_EVENT_ID && *rid == fake_rid(26)
                )
            },
        )
        .await;
    let replacement_op = fixture
        .decrypt_retry_operation(UTD_EVENT_ID)
        .await
        .expect("replacement operation must be active");
    assert_ne!(
        replacement_op, first_op,
        "same-event re-request must replace the aborted operation"
    );

    // 4. Release the held first HTTP handler and assert the replacement send
    //    actually goes out over HTTP and completes cleanly.
    drop(held_first);
    tokio::time::timeout(Duration::from_secs(10), replacement_entered)
        .await
        .expect("replacement sendToDevice m.room_key_request must go out over HTTP")
        .unwrap();
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let (event_id, op, outcome) = finished_rx
                .recv()
                .await
                .expect("decrypt-retry finish observer open");
            assert_ne!(
                op, first_op,
                "aborted first operation {first_op} must not report network completion"
            );
            if event_id == UTD_EVENT_ID && op == replacement_op {
                assert_eq!(outcome, DecryptRetryNetworkOutcome::ReadyForTimeout);
                break;
            }
        }
    })
    .await
    .expect("replacement same-event outbound send must complete");

    let (barrier_tx, barrier_rx) = oneshot::channel();
    assert!(
        fixture
            .actor()
            .send(TimelineActorMessage::Barrier(barrier_tx))
            .await
    );
    tokio::time::timeout(LIVENESS, barrier_rx)
        .await
        .expect("barrier completes")
        .unwrap();

    let records = koushi_diagnostics::test_support::detail_records_since(cursor);
    let replacement_sent =
        records.iter().any(|record| {
            record.event.source == "core.decrypt_retry"
                && record.event.stage == "device_request"
                && record.event.fields.iter().any(|field| {
                    field.key == "operation"
                        && field.value == DiagnosticValue::Correlation(replacement_op)
                })
                && record.event.fields.iter().any(|field| {
                    field.key == "result" && field.value == DiagnosticValue::Token("sent")
                })
        });
    assert!(
        replacement_sent,
        "replacement operation {replacement_op} must record device_request(sent)"
    );
    let first_recorded_device_request = records.iter().any(|record| {
        record.event.source == "core.decrypt_retry"
            && record.event.stage == "device_request"
            && record.event.fields.iter().any(|field| {
                field.key == "operation" && field.value == DiagnosticValue::Correlation(first_op)
            })
    });
    assert!(
        !first_recorded_device_request,
        "aborted first operation {first_op} must not record a device_request completion"
    );
    while let Ok(event) = fixture.events.try_recv() {
        assert!(
            !matches!(
                &event,
                CoreEvent::Room(RoomEvent::RoomKeyRequestStateChanged {
                    event_id,
                    stage: RoomKeyRequestStage::SendFailed,
                    ..
                }) if event_id == UTD_EVENT_ID
            ) && !matches!(
                &event,
                CoreEvent::OperationFailed { request_id, .. }
                    if *request_id == fake_rid(24) || *request_id == fake_rid(26)
            ),
            "aborting and replacing same-event send must not emit failure: {event:?}"
        );
    }

    fixture.stop().await;
}
