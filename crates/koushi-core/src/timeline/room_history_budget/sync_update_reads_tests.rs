//! #2724 finding 7: an unloaded room must not reload its last chunk for a
//! sync update that does not need writable history.
//!
//! Encrypted SQLite stores, a scripted Simplified Sliding Sync server and
//! synthetic identifiers only. The unloaded room replays typing-only,
//! account-data-only and other-user-receipt updates; none may rehydrate or
//! open a persisted chunk body. A real append and an own receipt still
//! rehydrate, and unread counts and durable order survive reopening. A
//! retained room is the control.

use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
    time::Duration,
};

use koushi_sdk::{MatrixClientSession, MatrixEventCacheDiagnostics};
use koushi_state::{SessionAuthenticationMethod, SessionInfo};
use matrix_sdk::{
    Client, SlidingSync, SlidingSyncList,
    event_cache::RoomEventCacheUpdate,
    latest_events::LatestEventValue,
    ruma::{OwnedRoomId, OwnedUserId, events::fully_read::FullyReadEventContent},
    test_utils::mocks::MatrixMockServer,
};
use serde_json::{Value, json};
use wiremock::{
    Mock, Request, Respond, ResponseTemplate,
    matchers::{method, path},
};

const SLIDING_SYNC_PATH: &str = "/_matrix/client/unstable/org.matrix.simplified_msc3575/sync";
const PEER: &str = "@peer:example.invalid";

fn room(label: &str) -> OwnedRoomId {
    OwnedRoomId::try_from(format!("!typing{label}:example.invalid")).unwrap()
}

fn event_id(label: &str, index: usize) -> String {
    format!("$t{label}e{index}:example.invalid")
}

fn message_event(label: &str, index: usize, sender: &str, body: &str) -> Value {
    json!({
        "type": "m.room.message",
        "event_id": event_id(label, index),
        "sender": sender,
        "origin_server_ts": 1_700_000_000_000_u64 + index as u64,
        "content": {"msgtype": "m.text", "body": body},
    })
}

fn initial_state(label: &str, user: &str) -> Value {
    json!([
        {
            "type": "m.room.create",
            "state_key": "",
            "sender": user,
            "event_id": format!("$create{label}:example.invalid"),
            "origin_server_ts": 1,
            "content": {"creator": user, "room_version": "10"},
        },
        {
            "type": "m.room.member",
            "state_key": user,
            "sender": user,
            "event_id": format!("$member{label}:example.invalid"),
            "origin_server_ts": 2,
            "content": {"membership": "join"},
        },
        {
            "type": "m.room.name",
            "state_key": "",
            "sender": user,
            "event_id": format!("$name{label}:example.invalid"),
            "origin_server_ts": 3,
            "content": {"name": format!("synthetic room {label}")},
        },
    ])
}

fn initial_response(room_a: &str, room_b: &str, user: &str) -> Value {
    json!({
        "pos": "setup",
        "lists": {
            "all_rooms": {
                "count": 2,
                "ops": [{"op": "SYNC", "range": [0, 1], "room_ids": [room_a, room_b]}],
            },
        },
        "rooms": {
            room_a: {
                "initial": true,
                "required_state": initial_state("a", user),
                "timeline": (0..4)
                    .map(|index| message_event("a", index, PEER, &format!("initial {index}")))
                    .collect::<Vec<_>>(),
                "limited": true,
                "prev_batch": "prev-a",
            },
            room_b: {
                "initial": true,
                "required_state": initial_state("b", user),
                "timeline": (0..4)
                    .map(|index| message_event("b", index, PEER, &format!("initial {index}")))
                    .collect::<Vec<_>>(),
                "limited": true,
                "prev_batch": "prev-b",
            },
        },
    })
}

fn typing_response(pos: &str, rooms: &[&str], user: &str) -> Value {
    let mut typing_rooms = serde_json::Map::new();
    for room_id in rooms {
        typing_rooms.insert(
            (*room_id).to_owned(),
            json!({"type": "m.typing", "content": {"user_ids": [user]}}),
        );
    }
    json!({
        "pos": pos,
        "extensions": {"typing": {"rooms": Value::Object(typing_rooms)}},
    })
}

fn account_data_response(pos: &str, room_id: &str, read_marker: &str) -> Value {
    json!({
        "pos": pos,
        "extensions": {
            "account_data": {
                "rooms": {
                    room_id: [{
                        "type": "m.fully_read",
                        "content": {"event_id": read_marker},
                    }],
                },
            },
        },
    })
}

fn other_receipts_response(pos: &str, rooms: &[(&str, &str)]) -> Value {
    let mut receipt_rooms = serde_json::Map::new();
    for (room_id, target) in rooms {
        receipt_rooms.insert(
            (*room_id).to_owned(),
            json!({
                "type": "m.receipt",
                "content": {
                    *target: {
                        "m.read": {
                            PEER: {"ts": 1_700_000_001_000_u64},
                        },
                    },
                },
            }),
        );
    }
    json!({
        "pos": pos,
        "extensions": {"receipts": {"rooms": Value::Object(receipt_rooms)}},
    })
}

fn own_receipt_response(pos: &str, room_id: &str, target: &str, own_user: &str) -> Value {
    json!({
        "pos": pos,
        "extensions": {
            "receipts": {
                "rooms": {
                    room_id: {
                        "type": "m.receipt",
                        "content": {
                            target: {
                                "m.read": {
                                    own_user: {"ts": 1_700_000_002_000_u64},
                                },
                            },
                        },
                    },
                },
            },
        },
    })
}

fn append_response(pos: &str, room_id: &str, label: &str, index: usize, sender: &str) -> Value {
    json!({
        "pos": pos,
        "rooms": {
            room_id: {
                "timeline": [message_event(label, index, sender, "real append")],
            },
        },
    })
}

struct ScriptedSlidingSync {
    responses: Mutex<VecDeque<Value>>,
}

impl ScriptedSlidingSync {
    fn new(responses: Vec<Value>) -> Self {
        Self {
            responses: Mutex::new(responses.into()),
        }
    }
}

impl Respond for ScriptedSlidingSync {
    fn respond(&self, _request: &Request) -> ResponseTemplate {
        let response = self
            .responses
            .lock()
            .expect("script lock")
            .pop_front()
            .expect("scripted sliding sync response");
        ResponseTemplate::new(200).set_body_json(response)
    }
}

async fn mount_sliding_sync(server: &MatrixMockServer, responses: Vec<Value>) {
    let script = ScriptedSlidingSync::new(responses);
    Mock::given(method("POST"))
        .and(path(SLIDING_SYNC_PATH))
        .respond_with(script)
        .mount(server.server())
        .await;
}

async fn sliding_sync(client: &Client) -> SlidingSync {
    client
        .sliding_sync("koushi-test")
        .unwrap()
        .with_all_extensions()
        .add_list(SlidingSyncList::builder("all_rooms").timeline_limit(20))
        .build()
        .await
        .unwrap()
}

async fn sqlite_client(
    server: &MatrixMockServer,
    sdk: &std::path::Path,
    cache: &std::path::Path,
) -> Client {
    server
        .client_builder()
        .on_builder(|builder| {
            builder.sqlite_store_with_cache_path(sdk, cache, Some("synthetic-sdk-secret"))
        })
        .build()
        .await
}

fn session_for(client: &Client, server: &MatrixMockServer) -> Arc<MatrixClientSession> {
    let session_info = SessionInfo {
        homeserver: server.server().uri(),
        user_id: client.user_id().expect("mock client user id").to_string(),
        device_id: client
            .device_id()
            .expect("mock client device id")
            .to_string(),
        authentication_method: SessionAuthenticationMethod::Unknown,
    };
    Arc::new(MatrixClientSession::from_client_for_testing(
        client.clone(),
        session_info,
    ))
}

async fn retention(session: &MatrixClientSession) -> MatrixEventCacheDiagnostics {
    koushi_sdk::retention_diagnostics(session).await.event_cache
}

fn assert_no_history_reads(
    before: &MatrixEventCacheDiagnostics,
    after: &MatrixEventCacheDiagnostics,
    label: &str,
) {
    assert_eq!(
        after.history_rehydrations, before.history_rehydrations,
        "{label}: rehydrations changed: before={before:?} after={after:?}"
    );
    assert_eq!(
        after.chunk_body_opens, before.chunk_body_opens,
        "{label}: chunk body opens changed: before={before:?} after={after:?}"
    );
    assert_eq!(
        after.bounded_chunk_body_opens, before.bounded_chunk_body_opens,
        "{label}: bounded chunk body opens changed: before={before:?} after={after:?}"
    );
    assert_eq!(
        after.body_rows_decoded, before.body_rows_decoded,
        "{label}: decoded rows changed: before={before:?} after={after:?}"
    );
    assert_eq!(
        after.bounded_body_rows_decoded, before.bounded_body_rows_decoded,
        "{label}: bounded decoded rows changed: before={before:?} after={after:?}"
    );
    assert_eq!(
        after.body_bytes_decoded, before.body_bytes_decoded,
        "{label}: decoded bytes changed: before={before:?} after={after:?}"
    );
}

async fn send_typing_updates(
    sync: &SlidingSync,
    typing_rx: &mut tokio::sync::broadcast::Receiver<Vec<OwnedUserId>>,
    session: &MatrixClientSession,
    before: &mut MatrixEventCacheDiagnostics,
    delivered: &mut usize,
    count: usize,
) {
    let peer = OwnedUserId::try_from(PEER).unwrap();
    for _ in 0..count {
        sync.sync_once().await.unwrap();
        let users = tokio::time::timeout(Duration::from_secs(5), typing_rx.recv())
            .await
            .expect("typing delivery")
            .expect("typing channel");
        assert_eq!(users, vec![peer.clone()]);
        *delivered += 1;
    }
    let after = retention(session).await;
    assert_no_history_reads(before, &after, "typing-only updates");
    *before = after;
}

async fn wait_for_latest_event(client: &Client, room_id: &OwnedRoomId, event_id: &str) {
    let mut latest = client
        .latest_events()
        .await
        .unwrap()
        .listen_and_subscribe_to_room(room_id)
        .await
        .unwrap()
        .unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        if matches!(
            latest.get().await,
            LatestEventValue::Remote(event) if event.event_id().is_some_and(|id| id.as_str() == event_id)
        ) {
            return;
        }
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        assert!(
            !remaining.is_zero(),
            "latest event was not updated to {event_id}"
        );
        let _ = tokio::time::timeout(remaining, latest.next())
            .await
            .expect("latest event update");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn typing_only_sliding_sync_updates_do_not_reload_unloaded_room_history() {
    let room_a = room("a");
    let room_b = room("b");
    let room_a_id = room_a.as_str().to_owned();
    let room_b_id = room_b.as_str().to_owned();
    let sdk = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();

    // Phase 1: populate the encrypted SQLite store with two joined rooms.
    {
        let server = MatrixMockServer::new().await;
        let client = sqlite_client(&server, sdk.path(), cache.path()).await;
        let user = client.user_id().unwrap().to_string();
        mount_sliding_sync(
            &server,
            vec![initial_response(&room_a_id, &room_b_id, &user)],
        )
        .await;
        let sync = sliding_sync(&client).await;
        sync.sync_once().await.unwrap();
        assert_eq!(client.get_room(&room_a).unwrap().num_unread_messages(), 4);
        assert_eq!(client.get_room(&room_b).unwrap().num_unread_messages(), 4);
        let session = session_for(&client, &server);
        drop(sync);
        koushi_sdk::close_session_stores(&session).await.unwrap();
    }

    // Phase 2: reopen on the same encrypted store. Initial cache creation is
    // counted separately from the replayed sync updates.
    {
        let server = MatrixMockServer::new().await;
        let client = sqlite_client(&server, sdk.path(), cache.path()).await;
        let session = session_for(&client, &server);
        let event_cache = client.event_cache().unwrap();
        let own_user = client.user_id().unwrap().to_string();

        let before_creation = retention(&session).await;
        let (cache_b, _drop_b) = event_cache.room(&room_b).await.unwrap();
        assert!(
            !event_cache
                .set_room_history_retained(&room_b, true)
                .await
                .unwrap()
        );
        let after_b_creation = retention(&session).await;
        event_cache
            .set_unload_unretained_room_history(true)
            .await
            .unwrap();
        let (cache_a, _drop_a) = event_cache.room(&room_a).await.unwrap();
        let after_setup = retention(&session).await;

        let b_creation_opens = after_b_creation.chunk_body_opens - before_creation.chunk_body_opens;
        let a_creation_opens = after_setup.chunk_body_opens - after_b_creation.chunk_body_opens;
        let b_creation_rows =
            after_b_creation.body_rows_decoded - before_creation.body_rows_decoded;
        let a_creation_rows = after_setup.body_rows_decoded - after_b_creation.body_rows_decoded;
        let b_creation_bytes =
            after_b_creation.body_bytes_decoded - before_creation.body_bytes_decoded;
        let a_creation_bytes = after_setup.body_bytes_decoded - after_b_creation.body_bytes_decoded;
        assert_eq!((b_creation_opens, a_creation_opens), (1, 1));
        assert_eq!((b_creation_rows, a_creation_rows), (4, 4));
        assert!(b_creation_bytes > 0);
        assert!(a_creation_bytes > 0);
        assert_eq!(after_setup.history_rehydrations, 0);
        assert_eq!(
            after_setup.events, 4,
            "retained control keeps its history: {after_setup:?}"
        );
        assert_eq!(after_setup.unloaded_rooms, 1);
        assert_eq!(after_setup.retained_rooms, 1);
        assert_eq!(client.get_room(&room_a).unwrap().num_unread_messages(), 4);

        let room_a_handle = client.get_room(&room_a).unwrap();
        let (_typing_guard, mut typing_rx) = room_a_handle.subscribe_to_typing_notifications();
        let (events_b, mut subscriber_b) = cache_b.subscribe().await.unwrap();
        assert_eq!(events_b.len(), 4);

        let mut sequence = Vec::new();
        let mut sequence_pos = 0usize;
        let mut make_pos = || {
            let value = format!("pos-{sequence_pos}");
            sequence_pos += 1;
            value
        };
        for _ in 0..40 {
            sequence.push(typing_response(
                &make_pos(),
                &[&room_a_id, &room_b_id],
                PEER,
            ));
        }
        sequence.push(account_data_response(
            &make_pos(),
            &room_a_id,
            &event_id("a", 1),
        ));
        sequence.push(other_receipts_response(
            &make_pos(),
            &[
                (&room_a_id, &event_id("a", 1)),
                (&room_b_id, &event_id("b", 1)),
            ],
        ));
        for _ in 0..10 {
            sequence.push(typing_response(
                &make_pos(),
                &[&room_a_id, &room_b_id],
                PEER,
            ));
        }
        sequence.push(append_response(&make_pos(), &room_a_id, "a", 4, PEER));
        for _ in 0..25 {
            sequence.push(typing_response(
                &make_pos(),
                &[&room_a_id, &room_b_id],
                PEER,
            ));
        }
        sequence.push(own_receipt_response(
            &make_pos(),
            &room_a_id,
            &event_id("a", 4),
            &own_user,
        ));
        for _ in 0..25 {
            sequence.push(typing_response(
                &make_pos(),
                &[&room_a_id, &room_b_id],
                PEER,
            ));
        }
        assert_eq!(sequence.len(), 104);
        mount_sliding_sync(&server, sequence).await;
        let sync = sliding_sync(&client).await;

        let mut delivered_typing = 0usize;
        let mut before = after_setup;

        send_typing_updates(
            &sync,
            &mut typing_rx,
            &session,
            &mut before,
            &mut delivered_typing,
            40,
        )
        .await;

        sync.sync_once().await.unwrap();
        let account_data = room_a_handle
            .account_data_static::<FullyReadEventContent>()
            .await
            .unwrap()
            .expect("account data-only update delivered");
        assert_eq!(
            account_data
                .deserialize()
                .unwrap()
                .content
                .event_id
                .as_str(),
            event_id("a", 1)
        );
        let after_account_data = retention(&session).await;
        assert_no_history_reads(&before, &after_account_data, "account-data-only update");
        before = after_account_data;

        sync.sync_once().await.unwrap();
        let receipt = tokio::time::timeout(Duration::from_secs(5), subscriber_b.recv())
            .await
            .expect("other-user receipt broadcast")
            .expect("subscriber channel");
        assert!(matches!(
            receipt,
            RoomEventCacheUpdate::AddReadReceiptEvent { event }
                if event.0.keys().any(|id| id.as_str() == event_id("b", 1))
        ));
        let after_receipts = retention(&session).await;
        assert_no_history_reads(&before, &after_receipts, "other-user receipts");
        before = after_receipts;

        send_typing_updates(
            &sync,
            &mut typing_rx,
            &session,
            &mut before,
            &mut delivered_typing,
            10,
        )
        .await;
        assert_eq!(delivered_typing, 50);
        assert_eq!(room_a_handle.num_unread_messages(), 4);

        sync.sync_once().await.unwrap();
        wait_for_latest_event(&client, &room_a, &event_id("a", 4)).await;
        let after_append = retention(&session).await;
        assert_eq!(
            after_append.history_rehydrations,
            before.history_rehydrations + 1
        );
        assert_eq!(
            after_append.chunk_body_opens,
            before.chunk_body_opens + 2,
            "rehydration reads the four-event chunk, latest-event lookup reads five"
        );
        assert_eq!(after_append.body_rows_decoded, before.body_rows_decoded + 9);
        let append_bytes = after_append.body_bytes_decoded - before.body_bytes_decoded;
        assert!(append_bytes > a_creation_bytes);
        assert_eq!(room_a_handle.num_unread_messages(), 5);
        before = after_append;

        send_typing_updates(
            &sync,
            &mut typing_rx,
            &session,
            &mut before,
            &mut delivered_typing,
            25,
        )
        .await;
        assert_eq!(delivered_typing, 75);
        assert_eq!(room_a_handle.num_unread_messages(), 5);

        sync.sync_once().await.unwrap();
        let after_own_receipt = retention(&session).await;
        assert_eq!(
            after_own_receipt.history_rehydrations,
            before.history_rehydrations + 1
        );
        assert_eq!(
            after_own_receipt.chunk_body_opens,
            before.chunk_body_opens + 1
        );
        assert_eq!(
            after_own_receipt.body_rows_decoded,
            before.body_rows_decoded + 5
        );
        let receipt_bytes = after_own_receipt.body_bytes_decoded - before.body_bytes_decoded;
        assert!(receipt_bytes > a_creation_bytes);
        assert_eq!(
            append_bytes,
            a_creation_bytes + receipt_bytes,
            "append adds the four-event rehydration and the five-event latest-event read"
        );
        assert_eq!(room_a_handle.num_unread_messages(), 0);
        before = after_own_receipt;

        send_typing_updates(
            &sync,
            &mut typing_rx,
            &session,
            &mut before,
            &mut delivered_typing,
            25,
        )
        .await;
        assert_eq!(delivered_typing, 100);
        assert_eq!(room_a_handle.num_unread_messages(), 0);
        assert_eq!(before.history_rehydrations, 2);
        assert_eq!(before.unloaded_rooms, 1);
        assert_eq!(before.retained_rooms, 1);
        assert_eq!(
            before.events, 4,
            "retained control stays resident: {before:?}"
        );

        drop(subscriber_b);
        drop(typing_rx);
        drop(sync);
        drop(cache_a);
        drop(cache_b);
        koushi_sdk::close_session_stores(&session).await.unwrap();
    }

    // Phase 3: reopen and verify unread counts and durable ordering.
    let server = MatrixMockServer::new().await;
    let client = sqlite_client(&server, sdk.path(), cache.path()).await;
    let session = session_for(&client, &server);
    let event_cache = client.event_cache().unwrap();
    let (cache_a, _drop_a) = event_cache.room(&room_a).await.unwrap();
    let (events, _subscriber) = cache_a.subscribe().await.unwrap();
    let ids: Vec<_> = events
        .iter()
        .filter_map(|event| event.event_id().map(|id| id.to_owned()))
        .collect();
    let expected: Vec<_> = (0..4)
        .map(|index| event_id("a", index))
        .chain(std::iter::once(event_id("a", 4)))
        .collect();
    assert_eq!(
        ids.iter().map(|id| id.as_str()).collect::<Vec<_>>(),
        expected.iter().map(String::as_str).collect::<Vec<_>>()
    );
    assert_eq!(client.get_room(&room_a).unwrap().num_unread_messages(), 0);
    let _ = session;
}
