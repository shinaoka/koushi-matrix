#![cfg(feature = "test-hooks")]

//! #2829: pin/unpin must build the new `m.room.pinned_events` list from the
//! homeserver's current state, not the SDK's possibly stale room cache.

use koushi_sdk::{MatrixClientSession, MatrixPinnedEventOutcome, pin_event, unpin_event};
use koushi_state::{SessionAuthenticationMethod, SessionInfo};
use matrix_sdk::{
    ruma::{event_id, events::StateEventType, owned_event_id, room_id, user_id},
    test_utils::mocks::MatrixMockServer,
};
use matrix_sdk_test::{JoinedRoomBuilder, event_factory::EventFactory};
use serde_json::json;

async fn session_with_cached_pins(
    server: &MatrixMockServer,
    cached: Vec<matrix_sdk::ruma::OwnedEventId>,
) -> (MatrixClientSession, matrix_sdk::ruma::OwnedRoomId) {
    let client = server.client_builder().build().await;
    let info = SessionInfo {
        homeserver: server.server().uri(),
        user_id: client.user_id().unwrap().to_string(),
        device_id: client.device_id().unwrap().to_string(),
        authentication_method: SessionAuthenticationMethod::Unknown,
    };
    let room_id = room_id!("!pins:example.invalid").to_owned();
    let factory = EventFactory::new()
        .room(&room_id)
        .sender(user_id!("@alice:example.invalid"));
    server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(&room_id).add_state_event(factory.room_pinned_events(cached)),
        )
        .await;
    (
        MatrixClientSession::from_client_for_testing(client, info),
        room_id,
    )
}

async fn mock_server_pins(server: &MatrixMockServer, pinned: Vec<matrix_sdk::ruma::OwnedEventId>) {
    server
        .mock_get_room_state_event(&StateEventType::RoomPinnedEvents, "")
        .ok_json(json!({ "pinned": pinned }))
        .mock_once()
        .mount()
        .await;
}

#[tokio::test]
async fn pin_writes_server_state_when_the_cache_is_stale() {
    let server = MatrixMockServer::new().await;
    let target = owned_event_id!("$target:example.invalid");
    let (session, room_id) = session_with_cached_pins(&server, vec![target.clone()]).await;
    mock_server_pins(&server, Vec::new()).await;
    server
        .mock_set_room_pinned_events()
        .body_json(json!({ "pinned": [target] }))
        .ok(event_id!("$pins:example.invalid").to_owned())
        .mock_once()
        .mount()
        .await;

    let outcome = pin_event(&session, room_id.as_str(), target.as_str())
        .await
        .expect("pin should reach the server");

    assert_eq!(outcome, MatrixPinnedEventOutcome::Written);
}

#[tokio::test]
async fn pin_preserves_server_pins_the_cache_never_saw() {
    let server = MatrixMockServer::new().await;
    let target = owned_event_id!("$target:example.invalid");
    let existing = owned_event_id!("$existing:example.invalid");
    let (session, room_id) =
        session_with_cached_pins(&server, vec![owned_event_id!("$stale:example.invalid")]).await;
    mock_server_pins(&server, vec![existing.clone()]).await;
    server
        .mock_set_room_pinned_events()
        .body_json(json!({ "pinned": [existing, target] }))
        .ok(event_id!("$pins:example.invalid").to_owned())
        .mock_once()
        .mount()
        .await;

    let outcome = pin_event(&session, room_id.as_str(), target.as_str())
        .await
        .expect("pin should reach the server");

    assert_eq!(outcome, MatrixPinnedEventOutcome::Written);
}

#[tokio::test]
async fn pin_is_unchanged_when_the_server_already_has_the_target() {
    let server = MatrixMockServer::new().await;
    let target = owned_event_id!("$target:example.invalid");
    let existing = owned_event_id!("$existing:example.invalid");
    let (session, room_id) = session_with_cached_pins(&server, Vec::new()).await;
    mock_server_pins(&server, vec![existing, target.clone()]).await;

    let outcome = pin_event(&session, room_id.as_str(), target.as_str())
        .await
        .expect("an already-pinned target is not an error");

    assert_eq!(outcome, MatrixPinnedEventOutcome::Unchanged);
}

#[tokio::test]
async fn unpin_writes_server_state_when_the_cache_is_stale() {
    let server = MatrixMockServer::new().await;
    let target = owned_event_id!("$target:example.invalid");
    let existing = owned_event_id!("$existing:example.invalid");
    let (session, room_id) = session_with_cached_pins(&server, Vec::new()).await;
    mock_server_pins(&server, vec![existing.clone(), target.clone()]).await;
    server
        .mock_set_room_pinned_events()
        .body_json(json!({ "pinned": [existing] }))
        .ok(event_id!("$pins:example.invalid").to_owned())
        .mock_once()
        .mount()
        .await;

    let outcome = unpin_event(&session, room_id.as_str(), target.as_str())
        .await
        .expect("unpin should reach the server");

    assert_eq!(outcome, MatrixPinnedEventOutcome::Written);
}

#[tokio::test]
async fn unpin_is_unchanged_when_the_server_does_not_have_the_target() {
    let server = MatrixMockServer::new().await;
    let target = owned_event_id!("$target:example.invalid");
    let (session, room_id) = session_with_cached_pins(&server, vec![target.clone()]).await;
    mock_server_pins(&server, Vec::new()).await;

    let outcome = unpin_event(&session, room_id.as_str(), target.as_str())
        .await
        .expect("an unpinned target is not an error");

    assert_eq!(outcome, MatrixPinnedEventOutcome::Unchanged);
}

#[tokio::test]
async fn a_failed_pin_write_is_an_error() {
    let server = MatrixMockServer::new().await;
    let target = owned_event_id!("$target:example.invalid");
    let (session, room_id) = session_with_cached_pins(&server, Vec::new()).await;
    mock_server_pins(&server, Vec::new()).await;
    server
        .mock_set_room_pinned_events()
        .unauthorized()
        .mock_once()
        .mount()
        .await;

    let result = pin_event(&session, room_id.as_str(), target.as_str()).await;

    assert!(
        result.is_err(),
        "a rejected state write must not report success"
    );
}

async fn assert_read_failure_reports_error_and_writes_nothing(
    status: u16,
    body: serde_json::Value,
) {
    let server = MatrixMockServer::new().await;
    let target = owned_event_id!("$target:example.invalid");
    let (session, room_id) = session_with_cached_pins(&server, vec![target.clone()]).await;
    server
        .mock_get_room_state_event(&StateEventType::RoomPinnedEvents, "")
        .respond_with_code_and_json(status, body)
        .expect(2)
        .mount()
        .await;
    server
        .mock_set_room_pinned_events()
        .ok(event_id!("$pins:example.invalid").to_owned())
        .never()
        .mount()
        .await;

    let pin_result = pin_event(&session, room_id.as_str(), target.as_str()).await;
    assert!(
        pin_result.is_err(),
        "a failed read must fail pin without reporting success"
    );
    let unpin_result = unpin_event(&session, room_id.as_str(), target.as_str()).await;
    assert!(
        unpin_result.is_err(),
        "a failed read must fail unpin without reporting success"
    );
    server.verify().await;
}

#[tokio::test]
async fn forbidden_read_error_reports_failure_and_writes_nothing() {
    assert_read_failure_reports_error_and_writes_nothing(
        403,
        json!({ "errcode": "M_FORBIDDEN", "error": "forbidden" }),
    )
    .await;
}

#[tokio::test]
async fn server_read_error_reports_failure_and_writes_nothing() {
    assert_read_failure_reports_error_and_writes_nothing(
        500,
        json!({ "errcode": "M_UNKNOWN", "error": "boom" }),
    )
    .await;
}

#[tokio::test]
async fn non_not_found_404_read_error_reports_failure_and_writes_nothing() {
    assert_read_failure_reports_error_and_writes_nothing(
        404,
        json!({ "errcode": "M_UNRECOGNIZED", "error": "unrecognized" }),
    )
    .await;
}

#[tokio::test]
async fn pin_writes_when_the_server_has_no_pinned_state() {
    let server = MatrixMockServer::new().await;
    let target = owned_event_id!("$target:example.invalid");
    let (session, room_id) = session_with_cached_pins(&server, Vec::new()).await;
    server
        .mock_get_room_state_event(&StateEventType::RoomPinnedEvents, "")
        .error_not_found()
        .mock_once()
        .mount()
        .await;
    server
        .mock_set_room_pinned_events()
        .body_json(json!({ "pinned": [target] }))
        .ok(event_id!("$pins:example.invalid").to_owned())
        .mock_once()
        .mount()
        .await;

    let outcome = pin_event(&session, room_id.as_str(), target.as_str())
        .await
        .expect("M_NOT_FOUND means the room has no pinned events yet");

    assert_eq!(outcome, MatrixPinnedEventOutcome::Written);
}

/// Reproduces #2829 against the disposable local homeserver: the SDK's cached
/// room state says the target is pinned while the server's current state does
/// not. Before the fix the write was skipped; the second client must see it.
///
///   node scripts/sandbox.mjs serve --root=ROOT
///   KOUSHI_GPUI_SANDBOX=ROOT cargo test -p koushi-sdk --test sdk \
///       pin_writes_server_state_against_local_homeserver -- --ignored
#[tokio::test]
#[ignore = "needs scripts/sandbox.mjs"]
async fn pin_writes_server_state_against_local_homeserver() {
    use std::process::Command;

    use koushi_sdk::{MatrixCreateRoomOptions, MatrixCreateRoomVisibility};
    use koushi_state::{AuthSecret, LoginRequest};
    use matrix_sdk::ruma::api::client::sync::sync_events::msc4186 as sliding;

    let root = std::env::var("KOUSHI_GPUI_SANDBOX").expect("set KOUSHI_GPUI_SANDBOX");
    let manifest_dir =
        std::env::var_os("CARGO_MANIFEST_DIR").expect("cargo test sets CARGO_MANIFEST_DIR");
    let repo = std::path::Path::new(&manifest_dir).join("../..");
    let name = format!("pin-sdk-{}", std::process::id());
    let output = Command::new("node")
        .current_dir(&repo)
        .args([
            "spikes/gpui-client/scripts/sandbox.mjs",
            "viewer",
            &name,
            &format!("--root={root}"),
        ])
        .output()
        .expect("node is needed to create a viewer");
    assert!(
        output.status.success(),
        "sandbox viewer failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let login: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(std::path::Path::new(&root).join(format!("{name}.json")))
            .expect("viewer login"),
    )
    .expect("viewer login json");
    let request = LoginRequest {
        homeserver: login["homeserver"].as_str().unwrap().to_owned(),
        username: login["username"].as_str().unwrap().to_owned(),
        password: AuthSecret::new(login["password"].as_str().unwrap()),
        device_display_name: None,
    };
    let session = koushi_sdk::login_with_password(&request)
        .await
        .expect("login");
    let room_id = koushi_sdk::create_room(
        &session,
        MatrixCreateRoomOptions {
            name: "Pin stale cache".to_owned(),
            topic: None,
            alias_localpart: None,
            encrypted: false,
            invited_only: true,
            visibility: MatrixCreateRoomVisibility::Private,
            parent_space: None,
            access_policy: None,
            history: None,
        },
    )
    .await
    .expect("create room");
    let parsed_room_id = matrix_sdk::ruma::RoomId::parse(&room_id)
        .unwrap()
        .to_owned();
    let target = owned_event_id!("$target:localhost");

    // Inject a synthetic sync state saying the target is already pinned; the
    // real server has no pinned state for the new room.
    let own = session.client().user_id().unwrap().to_owned();
    let factory = EventFactory::new().room(&parsed_room_id).sender(&own);
    let mut response = sliding::Response::new("synthetic-stale-pin".to_owned());
    let mut update = sliding::response::Room::new();
    update.required_state.push(
        factory
            .room_pinned_events(vec![target.clone()])
            .event_id(event_id!("$stale-pin-state:localhost"))
            .into_raw_sync_state(),
    );
    response.rooms.insert(parsed_room_id.clone(), update);
    session
        .client()
        .process_sliding_sync_test_helper(&response, &Default::default())
        .await
        .expect("inject stale cached pinned state");

    let outcome = pin_event(&session, &room_id, target.as_str())
        .await
        .expect("pin against the local homeserver");
    assert_eq!(outcome, MatrixPinnedEventOutcome::Written);

    // A second login (another device) reads the authoritative server state.
    let second = koushi_sdk::login_with_password(&request)
        .await
        .expect("second login");
    let get = matrix_sdk::ruma::api::client::state::get_state_event_for_key::v3::Request::new(
        parsed_room_id,
        StateEventType::RoomPinnedEvents,
        String::new(),
    );
    let response = second
        .client()
        .send(get)
        .await
        .expect("second client reads pinned state");
    let content = response
        .into_content()
        .deserialize_as_unchecked::<
            matrix_sdk::ruma::events::room::pinned_events::RoomPinnedEventsEventContent,
        >()
        .expect("pinned state content");
    assert_eq!(
        content.pinned,
        vec![target],
        "the server must contain the pin exactly once"
    );
}
