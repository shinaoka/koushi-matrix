//! #1482: actor-level liveness regression for `RoomKeyRecoveryTick`.
//!
//! `TimelineActor::handle_room_key_recovery_tick` previously awaited outbound
//! room-key recovery HTTP (`download_room_key_from_backup`,
//! `request_room_key_for_event`) and crypto-store lookups directly on the
//! `TimelineActor` mailbox loop. While that HTTP request was held, unrelated
//! pending-send publication (`RefreshPendingSendProjection`) and incoming live
//! timeline diffs stalled behind it.

use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use koushi_diagnostics::DiagnosticValue;
use koushi_protocol::{
    event::{CoreEvent, TimelineDiff, TimelineEvent, TimelineItemId},
    ids::{AccountKey, TimelineKey, TimelineKind},
};
use koushi_sdk::MatrixClientSession;
use koushi_state::SessionInfo;
use matrix_sdk::{
    ruma::{event_id, events::AnySyncTimelineEvent, room_id, serde::Raw, user_id},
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
    actor::{TimelineActor, TimelineActorMessage},
    outbound_send::{PendingSendPhase, PendingSendProjection, pending_send_item},
    relay::koushi_timeline_builder,
    test_support::{fake_rid, live_tail_test_manager},
};
use crate::link_preview::LinkPreviewContext;

const LIVENESS_TIMEOUT: Duration = Duration::from_secs(3);
const SETUP_TIMEOUT: Duration = Duration::from_secs(10);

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
    async fn mount(
        server: &MatrixMockServer,
        verb: &'static str,
        path: &'static str,
        status: u16,
        body: serde_json::Value,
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

async fn wait_for_item_updated(
    events: &mut broadcast::Receiver<CoreEvent>,
    target: &TimelineItemId,
    timeout: Duration,
) {
    tokio::time::timeout(timeout, async {
        loop {
            match events.recv().await {
                Ok(CoreEvent::Timeline(TimelineEvent::ItemsUpdated { diffs, .. }))
                    if diff_contains_item_id(&diffs, target) =>
                {
                    break;
                }
                Ok(_) => {}
                Err(broadcast::error::RecvError::Lagged(_)) => {}
                Err(broadcast::error::RecvError::Closed) => {
                    panic!("actor event stream closed while waiting for {target:?}");
                }
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("timed out waiting for ItemsUpdated containing {target:?}"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn held_room_key_recovery_tick_publishes_pending_items_and_diffs() {
    let _diagnostic_lock = koushi_diagnostics::test_support::lock_async().await;

    let server = MatrixMockServer::new().await;
    let client = server.client_builder().build().await;
    let room_id = room_id!("!issue-1482-recovery-tick:example.invalid");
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
                        .sender(bob)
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

    tokio::time::timeout(SETUP_TIMEOUT, async {
        loop {
            if matches!(
                events.recv().await,
                Ok(CoreEvent::Timeline(TimelineEvent::InitialItems { .. }))
            ) {
                break;
            }
        }
    })
    .await
    .expect("initial timeline items");

    let utd_event_id = "$utd-recovery-tick:example.invalid";
    let (session_id, utd_raw) = encrypted_utd_event(utd_event_id);
    let checking_local_cursor = koushi_diagnostics::test_support::detail_cursor();
    server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(room_id).add_timeline_event(utd_raw),
        )
        .await;
    wait_for_item_updated(
        &mut events,
        &TimelineItemId::Event {
            event_id: utd_event_id.to_owned(),
        },
        SETUP_TIMEOUT,
    )
    .await;
    let sdk_items = timeline.items().await;
    let utd_item = sdk_items
        .iter()
        .find_map(|item| {
            let ev = item.as_event()?;
            (ev.event_id().map(|id| id.as_str()) == Some(utd_event_id))
                .then(|| ev.content().as_unable_to_decrypt().cloned())
        })
        .flatten()
        .expect("synced encrypted event must appear as UnableToDecrypt in SDK timeline");
    assert!(
        matches!(
            utd_item,
            matrix_sdk_ui::timeline::EncryptedMessage::MegolmV1AesSha2 {
                cause: matrix_sdk_base::crypto::types::events::UtdCause::Unknown
                    | matrix_sdk_base::crypto::types::events::UtdCause::HistoricalMessageAndBackupIsDisabled,
                ..
            }
        ),
        "unexpected UTD classification: {utd_item:?}"
    );
    wait_for_recovery_stage(checking_local_cursor, "checking_local").await;

    let mut held = HeldHttp::mount(
        &server,
        "PUT",
        r"/sendToDevice/m\.room_key_request/",
        200,
        serde_json::json!({}),
    )
    .await;

    // Advance CheckingLocal -> CheckingBackup -> RequestingOwnDevices.
    let checking_backup_cursor = koushi_diagnostics::test_support::detail_cursor();
    assert!(
        actor
            .send(TimelineActorMessage::RoomKeyRecoveryTick {
                session_id: session_id.clone(),
                attempt: 1,
                actor_generation,
            })
            .await
    );
    wait_for_recovery_stage(checking_backup_cursor, "checking_backup").await;

    let requesting_own_devices_cursor = koushi_diagnostics::test_support::detail_cursor();
    assert!(
        actor
            .send(TimelineActorMessage::RoomKeyRecoveryTick {
                session_id: session_id.clone(),
                attempt: 1,
                actor_generation,
            })
            .await
    );
    wait_for_recovery_stage(requesting_own_devices_cursor, "requesting_own_devices").await;

    // Trigger RequestingOwnDevices: enters the held PUT /sendToDevice/m.room_key_request/ barrier.
    let repairing_olm_cursor = koushi_diagnostics::test_support::detail_cursor();
    assert!(
        actor
            .send(TimelineActorMessage::RoomKeyRecoveryTick {
                session_id: session_id.clone(),
                attempt: 1,
                actor_generation,
            })
            .await
    );
    held.wait_entered().await;

    // While the recovery-tick HTTP wait is held, pending-send publication and
    // unrelated incoming diffs must continue progressing on the actor loop.
    let pending_txn = "pending-during-recovery-tick";
    let pending_projection = PendingSendProjection {
        lifecycle_trace: None,
        key: key.clone(),
        sequence: 1,
        client_txn_id: pending_txn.to_owned(),
        item: pending_send_item(
            pending_txn,
            "Pending message while recovery tick is held",
            None,
            None,
            Some(me.as_str()),
        ),
        sdk_transaction_id: None,
        handle: None,
        terminal_event_id: None,
        phase: PendingSendPhase::Pending,
    };
    let (ack_tx, ack_rx) = oneshot::channel();
    assert!(
        actor
            .send(TimelineActorMessage::RefreshPendingSendProjection {
                actor_generation,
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
    wait_for_item_updated(
        &mut events,
        &TimelineItemId::Transaction {
            transaction_id: pending_txn.to_owned(),
        },
        LIVENESS_TIMEOUT,
    )
    .await;

    let live_event = event_id!("$live-during-recovery-tick:example.invalid");
    let factory = EventFactory::new().room(room_id).sender(bob);
    server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(room_id).add_timeline_event(
                factory
                    .text_msg("Live message while recovery tick is held")
                    .sender(bob)
                    .event_id(live_event)
                    .into_raw_sync(),
            ),
        )
        .await;
    wait_for_item_updated(
        &mut events,
        &TimelineItemId::Event {
            event_id: live_event.to_string(),
        },
        LIVENESS_TIMEOUT,
    )
    .await;

    // Release the held HTTP request and verify the recovery tick settles.
    held.release();
    wait_for_recovery_stage(repairing_olm_cursor, "repairing_olm").await;

    actor.stop().await;
    action_drain.abort();
}
