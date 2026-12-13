//! #1482: actor-level liveness tests proving `RequestRoomKey` network waits do
//! not block `TimelineActor` publication of pending sends or incoming diffs.

use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use koushi_protocol::{
    command::KeyRequestOrigin,
    event::{
        CoreEvent, RoomEvent, RoomKeyRequestStage, TimelineDiff, TimelineEvent, TimelineItem,
        TimelineItemId,
    },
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
use crate::executor;
use crate::link_preview::LinkPreviewContext;

const UTD_EVENT_ID: &str = "$utd-request-key:example.invalid";
const UTD_SESSION_ID: &str = "synthetic-megolm-session-1482";
const PENDING_TXN_ID: &str = "synthetic-pending-1482";
const LIVENESS: Duration = Duration::from_secs(2);

struct HeldHttp {
    entered: oneshot::Receiver<()>,
    barrier: Arc<(Mutex<bool>, Condvar)>,
}

impl Drop for HeldHttp {
    fn drop(&mut self) {
        let (lock, wake) = &*self.barrier;
        *lock.lock().unwrap() = true;
        wake.notify_all();
    }
}

impl HeldHttp {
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

impl RequestRoomKeyFixture {
    async fn new() -> Self {
        let server = MatrixMockServer::new().await;
        let client = server
            .client_builder()
            .logged_in_with_token("synthetic".into(), User::Alice.into(), "SYNTHETIC".into())
            .build()
            .await;
        let room_id = room_id!("!request-room-key:example.invalid");
        let room = server.sync_joined_room(&client, room_id).await;
        let factory = EventFactory::new().room(room_id).sender(User::Bob);
        let encrypted_event = factory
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
                        session_id: UTD_SESSION_ID.to_owned(),
                    }
                    .into(),
                ),
                None,
            ))
            .event_id(event_id!("$utd-request-key:example.invalid"))
            .into_raw_sync();
        server
            .sync_room(
                &client,
                JoinedRoomBuilder::new(room_id)
                    .add_state_event(factory.room_encryption())
                    .add_timeline_event(encrypted_event),
            )
            .await;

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

        let mut fixture = Self {
            server,
            key,
            actor_generation,
            events,
            actor: Some(actor),
            drain: Some(drain),
        };
        fixture
            .wait_for(Duration::from_secs(10), "initial_utd", |event| {
                matches!(
                    event,
                    CoreEvent::Timeline(TimelineEvent::InitialItems { items, .. })
                    if items.iter().any(|item| matches!(&item.id, TimelineItemId::Event { event_id } if event_id == UTD_EVENT_ID))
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
