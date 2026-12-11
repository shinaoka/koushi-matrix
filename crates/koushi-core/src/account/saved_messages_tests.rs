//! `AccountActor` production-path tests for personal saved messages (#60)
//! against a mock homeserver.

use std::sync::{Arc, Mutex};

use koushi_protocol::{
    command::{AccountCommand, SavedMessagesRequest},
    event::{AccountEvent, CoreEvent},
    failure::CoreFailure,
    ids::{RequestId, RuntimeConnectionId},
};
use koushi_state::{
    AppAction, SavedMessageItem, SavedMessagesAccountData, SavedMessagesFailureKind,
    SavedMessagesOperation, SessionInfo,
};
use matrix_sdk::test_utils::mocks::MatrixMockServer;
use serde_json::json;
use tempfile::tempdir;
use tokio::time::{Duration, timeout};
use wiremock::{
    Mock, Request, Respond, ResponseTemplate,
    matchers::{method, path_regex},
};

use super::{
    actor::{AccountActorHandle, AccountMessage},
    test_support::{shutdown_and_ack, spawn_actor_with_dirs},
};

const ROOM_A: &str = "!room-a:example.invalid";
const EVENT_1: &str = "$event-1:example.invalid";
const EVENT_2: &str = "$event-2:example.invalid";

struct AccountDataResponder {
    stored: Arc<Mutex<Option<serde_json::Value>>>,
    put_count: Arc<Mutex<usize>>,
}

impl Respond for AccountDataResponder {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        match request.method.as_str() {
            "GET" => match self.stored.lock().expect("stored lock").clone() {
                Some(body) => ResponseTemplate::new(200).set_body_json(body),
                None => ResponseTemplate::new(404).set_body_json(json!({
                    "errcode": "M_NOT_FOUND",
                    "error": "Account data not found"
                })),
            },
            "PUT" => {
                *self.put_count.lock().expect("put_count lock") += 1;
                let value: serde_json::Value =
                    serde_json::from_slice(&request.body).expect("valid account_data JSON");
                *self.stored.lock().expect("stored lock") = Some(value);
                ResponseTemplate::new(200).set_body_json(json!({}))
            }
            _ => ResponseTemplate::new(405),
        }
    }
}

async fn install_session(server: &MatrixMockServer, handle: &AccountActorHandle) {
    let client = server.client_builder().build().await;
    let session = koushi_sdk::MatrixClientSession::from_client_for_testing(
        client.clone(),
        SessionInfo {
            homeserver: server.uri(),
            user_id: client.user_id().expect("mock user id").to_string(),
            device_id: client.device_id().expect("mock device id").to_string(),
            authentication_method: koushi_state::SessionAuthenticationMethod::Password,
        },
    );
    assert!(
        handle
            .install_residency_test_session(Arc::new(session))
            .await
    );
}

fn request(sequence: u64) -> RequestId {
    RequestId {
        connection_id: RuntimeConnectionId(5),
        sequence,
    }
}

async fn send(handle: &AccountActorHandle, request_id: RequestId, request: SavedMessagesRequest) {
    handle
        .send(AccountMessage::Command(AccountCommand::SavedMessages {
            request_id,
            request,
        }))
        .await;
}

async fn next_saved_messages_action(
    action_rx: &mut tokio::sync::mpsc::Receiver<Vec<AppAction>>,
) -> AppAction {
    loop {
        let actions = timeout(Duration::from_secs(5), action_rx.recv())
            .await
            .expect("saved messages action in time")
            .expect("action channel open");
        for action in actions {
            if matches!(
                action,
                AppAction::SavedMessagesLoaded { .. }
                    | AppAction::SavedMessagesLoadFailed { .. }
                    | AppAction::SavedMessageOperationSucceeded { .. }
                    | AppAction::SavedMessageOperationFailed { .. }
            ) {
                return action;
            }
        }
    }
}

async fn next_saved_messages_event(
    event_rx: &mut tokio::sync::broadcast::Receiver<CoreEvent>,
) -> CoreEvent {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let event = tokio::time::timeout_at(deadline, event_rx.recv())
            .await
            .expect("core event in time")
            .expect("event channel open");
        if matches!(
            event,
            CoreEvent::Account(AccountEvent::SavedMessagesUpdated { .. })
                | CoreEvent::OperationFailed { .. }
        ) {
            return event;
        }
    }
}

#[tokio::test]
async fn account_actor_saved_messages_list_save_duplicate_unsave_and_remote_reconcile() {
    let server = MatrixMockServer::new().await;
    let stored = Arc::new(Mutex::new(None::<serde_json::Value>));
    let put_count = Arc::new(Mutex::new(0usize));

    Mock::given(path_regex(
        r"^/_matrix/client/v3/user/[^/]+/account_data/app\.koushi\.saved_messages$",
    ))
    .respond_with(AccountDataResponder {
        stored: Arc::clone(&stored),
        put_count: Arc::clone(&put_count),
    })
    .mount(server.server())
    .await;

    let data_dir = tempdir().expect("data dir");
    let cred_dir = tempdir().expect("cred dir");
    let (handle, mut action_rx, mut event_rx) =
        spawn_actor_with_dirs(cred_dir.path(), data_dir.path());
    install_session(&server, &handle).await;

    // 1. Initial List against absent account_data -> empty list, no write.
    send(&handle, request(1), SavedMessagesRequest::List).await;
    assert_eq!(
        next_saved_messages_action(&mut action_rx).await,
        AppAction::SavedMessagesLoaded {
            request_id: 1,
            items: Vec::new(),
        }
    );
    match next_saved_messages_event(&mut event_rx).await {
        CoreEvent::Account(AccountEvent::SavedMessagesUpdated {
            request_id, items, ..
        }) => {
            assert_eq!(request_id, request(1));
            assert!(items.is_empty());
        }
        other => panic!("unexpected event: {other:?}"),
    }
    assert_eq!(*put_count.lock().expect("put_count"), 0);

    // 2. Save EVENT_1 -> writes app.koushi.saved_messages with ONLY {room_id, event_id, ts}.
    send(
        &handle,
        request(2),
        SavedMessagesRequest::Save {
            room_id: ROOM_A.to_owned(),
            event_id: EVENT_1.to_owned(),
        },
    )
    .await;
    let saved_ts = match next_saved_messages_action(&mut action_rx).await {
        AppAction::SavedMessageOperationSucceeded {
            request_id: 2,
            operation: SavedMessagesOperation::Save,
            items,
        } => {
            assert_eq!(items.len(), 1);
            assert_eq!(items[0].room_id, ROOM_A);
            assert_eq!(items[0].event_id, EVENT_1);
            items[0].ts
        }
        other => panic!("unexpected action: {other:?}"),
    };
    let _ = next_saved_messages_event(&mut event_rx).await;
    assert_eq!(*put_count.lock().expect("put_count"), 1);

    // Verify stored wire payload contains strictly room_id, event_id, ts.
    {
        let raw = stored
            .lock()
            .expect("stored")
            .clone()
            .expect("stored payload");
        let entry = raw["items"][0].as_object().expect("item object");
        assert_eq!(entry.len(), 3);
        assert_eq!(entry["room_id"], json!(ROOM_A));
        assert_eq!(entry["event_id"], json!(EVENT_1));
        assert_eq!(entry["ts"], json!(saved_ts));
    }

    // 3. Duplicate save is idempotent and performs zero additional PUT writes.
    send(
        &handle,
        request(3),
        SavedMessagesRequest::Save {
            room_id: ROOM_A.to_owned(),
            event_id: EVENT_1.to_owned(),
        },
    )
    .await;
    match next_saved_messages_action(&mut action_rx).await {
        AppAction::SavedMessageOperationSucceeded {
            request_id: 3,
            operation: SavedMessagesOperation::Save,
            items,
        } => {
            assert_eq!(items.len(), 1);
            assert_eq!(items[0].ts, saved_ts);
        }
        other => panic!("unexpected action: {other:?}"),
    }
    let _ = next_saved_messages_event(&mut event_rx).await;
    assert_eq!(*put_count.lock().expect("put_count"), 1);

    // 4. Out-of-band remote change: another device replaces account_data with EVENT_2 only.
    *stored.lock().expect("stored") = Some(
        serde_json::to_value(SavedMessagesAccountData {
            items: vec![SavedMessageItem {
                room_id: ROOM_A.to_owned(),
                event_id: EVENT_2.to_owned(),
                ts: saved_ts + 500,
            }],
        })
        .expect("serialize remote payload"),
    );

    // Attempting to unsave EVENT_1 (removed elsewhere) fails with NotSaved AND reconciles
    // local state to [EVENT_2] without issuing a PUT.
    send(
        &handle,
        request(4),
        SavedMessagesRequest::Unsave {
            room_id: ROOM_A.to_owned(),
            event_id: EVENT_1.to_owned(),
        },
    )
    .await;
    match next_saved_messages_action(&mut action_rx).await {
        AppAction::SavedMessageOperationFailed {
            request_id: 4,
            operation: SavedMessagesOperation::Unsave,
            failure_kind: SavedMessagesFailureKind::NotSaved,
            items: Some(reconciled),
        } => {
            assert_eq!(reconciled.len(), 1);
            assert_eq!(reconciled[0].event_id, EVENT_2);
        }
        other => panic!("unexpected action: {other:?}"),
    }
    assert!(matches!(
        next_saved_messages_event(&mut event_rx).await,
        CoreEvent::OperationFailed {
            request_id,
            failure: CoreFailure::SavedMessagesOperationFailed {
                kind: SavedMessagesFailureKind::NotSaved,
            },
        } if request_id == request(4)
    ));
    assert_eq!(*put_count.lock().expect("put_count"), 1);

    // 5. Unsave EVENT_2 succeeds and empties account_data.
    send(
        &handle,
        request(5),
        SavedMessagesRequest::Unsave {
            room_id: ROOM_A.to_owned(),
            event_id: EVENT_2.to_owned(),
        },
    )
    .await;
    assert_eq!(
        next_saved_messages_action(&mut action_rx).await,
        AppAction::SavedMessageOperationSucceeded {
            request_id: 5,
            operation: SavedMessagesOperation::Unsave,
            items: Vec::new(),
        }
    );
    let _ = next_saved_messages_event(&mut event_rx).await;
    assert_eq!(*put_count.lock().expect("put_count"), 2);

    shutdown_and_ack(&handle).await;
}

#[tokio::test]
async fn account_actor_saved_messages_maps_forbidden_error() {
    let server = MatrixMockServer::new().await;
    Mock::given(method("GET"))
        .and(path_regex(
            r"^/_matrix/client/v3/user/[^/]+/account_data/app\.koushi\.saved_messages$",
        ))
        .respond_with(ResponseTemplate::new(403).set_body_json(json!({
            "errcode": "M_FORBIDDEN",
            "error": "Forbidden"
        })))
        .mount(server.server())
        .await;

    let data_dir = tempdir().expect("data dir");
    let cred_dir = tempdir().expect("cred dir");
    let (handle, mut action_rx, mut event_rx) =
        spawn_actor_with_dirs(cred_dir.path(), data_dir.path());
    install_session(&server, &handle).await;

    send(&handle, request(9), SavedMessagesRequest::List).await;
    assert_eq!(
        next_saved_messages_action(&mut action_rx).await,
        AppAction::SavedMessagesLoadFailed {
            request_id: 9,
            failure_kind: SavedMessagesFailureKind::Forbidden,
        }
    );
    assert!(matches!(
        next_saved_messages_event(&mut event_rx).await,
        CoreEvent::OperationFailed {
            request_id,
            failure: CoreFailure::SavedMessagesOperationFailed {
                kind: SavedMessagesFailureKind::Forbidden,
            },
        } if request_id == request(9)
    ));

    shutdown_and_ack(&handle).await;
}

#[tokio::test]
async fn account_actor_saved_messages_tolerates_malformed_items_on_the_server() {
    let server = MatrixMockServer::new().await;
    let stored = Arc::new(Mutex::new(Some(json!({
        "items": [
            { "room_id": ROOM_A, "event_id": EVENT_1, "ts": 1_000 },
            { "room_id": ROOM_A, "event_id": "$missing-ts:example.invalid" },
            { "room_id": ROOM_A, "event_id": "$string-ts:example.invalid", "ts": "7" },
            { "room_id": 3, "event_id": "$numeric-room:example.invalid", "ts": 7 },
            "garbage",
        ],
    }))));
    let put_count = Arc::new(Mutex::new(0usize));
    Mock::given(path_regex(
        r"^/_matrix/client/v3/user/[^/]+/account_data/app\.koushi\.saved_messages$",
    ))
    .respond_with(AccountDataResponder {
        stored: Arc::clone(&stored),
        put_count: Arc::clone(&put_count),
    })
    .mount(server.server())
    .await;

    let data_dir = tempdir().expect("data dir");
    let cred_dir = tempdir().expect("cred dir");
    let (handle, mut action_rx, mut event_rx) =
        spawn_actor_with_dirs(cred_dir.path(), data_dir.path());
    install_session(&server, &handle).await;

    // List keeps the good item and drops the malformed ones instead of failing.
    send(&handle, request(1), SavedMessagesRequest::List).await;
    let good = SavedMessageItem {
        room_id: ROOM_A.to_owned(),
        event_id: EVENT_1.to_owned(),
        ts: 1_000,
    };
    assert_eq!(
        next_saved_messages_action(&mut action_rx).await,
        AppAction::SavedMessagesLoaded {
            request_id: 1,
            items: vec![good.clone()],
        }
    );
    let _ = next_saved_messages_event(&mut event_rx).await;

    // Save still works and rewrites a clean `{ room_id, event_id, ts }` payload.
    send(
        &handle,
        request(2),
        SavedMessagesRequest::Save {
            room_id: ROOM_A.to_owned(),
            event_id: EVENT_2.to_owned(),
        },
    )
    .await;
    match next_saved_messages_action(&mut action_rx).await {
        AppAction::SavedMessageOperationSucceeded {
            request_id: 2,
            operation: SavedMessagesOperation::Save,
            items,
        } => {
            assert_eq!(items.len(), 2);
            assert!(items.contains(&good));
        }
        other => panic!("unexpected action: {other:?}"),
    }
    let _ = next_saved_messages_event(&mut event_rx).await;
    assert_eq!(*put_count.lock().expect("put_count"), 1);
    let written = stored.lock().expect("stored").clone().expect("written");
    let decoded: SavedMessagesAccountData =
        serde_json::from_value(written.clone()).expect("clean payload");
    assert_eq!(decoded.items.len(), 2);
    for entry in written["items"].as_array().expect("items array") {
        let mut keys: Vec<&str> = entry
            .as_object()
            .expect("item object")
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort_unstable();
        assert_eq!(keys, ["event_id", "room_id", "ts"]);
    }

    shutdown_and_ack(&handle).await;
}

#[tokio::test]
async fn account_actor_saved_messages_save_write_failure_carries_server_list() {
    let server = MatrixMockServer::new().await;
    Mock::given(method("GET"))
        .and(path_regex(
            r"^/_matrix/client/v3/user/[^/]+/account_data/app\.koushi\.saved_messages$",
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "items": [{ "room_id": ROOM_A, "event_id": EVENT_1, "ts": 1_000 }],
        })))
        .mount(server.server())
        .await;
    Mock::given(method("PUT"))
        .and(path_regex(
            r"^/_matrix/client/v3/user/[^/]+/account_data/app\.koushi\.saved_messages$",
        ))
        .respond_with(ResponseTemplate::new(403).set_body_json(json!({
            "errcode": "M_FORBIDDEN",
            "error": "Forbidden"
        })))
        .mount(server.server())
        .await;

    let data_dir = tempdir().expect("data dir");
    let cred_dir = tempdir().expect("cred dir");
    let (handle, mut action_rx, mut event_rx) =
        spawn_actor_with_dirs(cred_dir.path(), data_dir.path());
    install_session(&server, &handle).await;

    send(
        &handle,
        request(3),
        SavedMessagesRequest::Save {
            room_id: ROOM_A.to_owned(),
            event_id: EVENT_2.to_owned(),
        },
    )
    .await;
    assert_eq!(
        next_saved_messages_action(&mut action_rx).await,
        AppAction::SavedMessageOperationFailed {
            request_id: 3,
            operation: SavedMessagesOperation::Save,
            failure_kind: SavedMessagesFailureKind::Forbidden,
            items: Some(vec![SavedMessageItem {
                room_id: ROOM_A.to_owned(),
                event_id: EVENT_1.to_owned(),
                ts: 1_000,
            }]),
        }
    );
    assert!(matches!(
        next_saved_messages_event(&mut event_rx).await,
        CoreEvent::OperationFailed {
            request_id,
            failure: CoreFailure::SavedMessagesOperationFailed {
                kind: SavedMessagesFailureKind::Forbidden,
            },
        } if request_id == request(3)
    ));

    shutdown_and_ack(&handle).await;
}
