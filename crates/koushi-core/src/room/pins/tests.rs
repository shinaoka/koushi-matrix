use super::{pinned_event_from_raw, replaced_event_ids};

use koushi_protocol::command::RoomCommand;

use koushi_protocol::event::CoreEvent;

use koushi_protocol::failure::CoreFailure;

use crate::room::actor::make_request_id;
use crate::room::actor::{RoomActor, RoomActorHandle, RoomMessage};

use koushi_state::PinnedEventState;

use tokio::sync::{broadcast, mpsc};

#[tokio::test]
async fn pin_event_without_session_emits_session_required() {
    let (action_tx, _action_rx) = mpsc::channel(16);
    let (event_tx, mut event_rx) = broadcast::channel(16);
    let handle = RoomActor::spawn(
        action_tx,
        event_tx,
        crate::SlidingSyncDiagnostics::default(),
    );

    let request_id = make_request_id(8);
    handle
        .send(RoomMessage::Command(RoomCommand::PinEvent {
            request_id,
            room_id: "!room:example.test".to_owned(),
            event_id: "$event:example.test".to_owned(),
        }))
        .await;

    let event = tokio::time::timeout(std::time::Duration::from_secs(5), event_rx.recv())
        .await
        .expect("timeout")
        .expect("event");

    match event {
        CoreEvent::OperationFailed {
            request_id: ev_id,
            failure,
        } => {
            assert_eq!(ev_id, request_id);
            assert_eq!(failure, CoreFailure::SessionRequired);
        }
        other => panic!("expected OperationFailed, got {other:?}"),
    }
}

#[tokio::test]
async fn unpin_event_without_session_emits_session_required() {
    let (action_tx, _action_rx) = mpsc::channel(16);
    let (event_tx, mut event_rx) = broadcast::channel(16);
    let handle = RoomActor::spawn(
        action_tx,
        event_tx,
        crate::SlidingSyncDiagnostics::default(),
    );

    let request_id = make_request_id(9);
    handle
        .send(RoomMessage::Command(RoomCommand::UnpinEvent {
            request_id,
            room_id: "!room:example.test".to_owned(),
            event_id: "$event:example.test".to_owned(),
        }))
        .await;

    let event = tokio::time::timeout(std::time::Duration::from_secs(5), event_rx.recv())
        .await
        .expect("timeout")
        .expect("event");

    match event {
        CoreEvent::OperationFailed {
            request_id: ev_id,
            failure,
        } => {
            assert_eq!(ev_id, request_id);
            assert_eq!(failure, CoreFailure::SessionRequired);
        }
        other => panic!("expected OperationFailed, got {other:?}"),
    }
}

const PINNED_EVENT: &str = r#"{
    "event_id":"$pinned:example.invalid",
    "sender":"@alice:example.invalid",
    "origin_server_ts":1800000000000,
    "type":"m.room.message",
    "content":{"msgtype":"m.text","body":"The meeting is at nine."}
}"#;

fn replacement(body: &str, timestamp_ms: u64) -> String {
    serde_json::json!({
        "event_id": format!("$edit-{timestamp_ms}:example.invalid"),
        "sender": "@alice:example.invalid",
        "origin_server_ts": timestamp_ms,
        "type": "m.room.message",
        "content": {
            "msgtype": "m.text",
            "body": format!("* {body}"),
            "m.new_content": {"msgtype":"m.text","body": body},
            "m.relates_to": {
                "rel_type": "m.replace",
                "event_id": "$pinned:example.invalid"
            }
        }
    })
    .to_string()
}

#[test]
fn pinned_preview_hides_spoiler() {
    let raw = r#"{"type":"m.room.message","content":{"body":"🦀 Winner: Team Blue.","format":"org.matrix.custom.html","formatted_body":"🦀 Winner: <span data-mx-spoiler>Team Blue</span>."}}"#;
    let pin = pinned_event_from_raw("$winner".to_owned(), raw, None);
    assert_eq!(pin.body_preview.as_deref(), Some("🦀 Winner: █████."));

    let raw = r#"{"type":"m.room.message","content":{"body":"Winner: ||Team Blue||.","msgtype":"m.text"}}"#;
    let pin = pinned_event_from_raw("$plain".to_owned(), raw, None);
    assert_eq!(pin.body_preview.as_deref(), Some("Winner: █████."));
}

#[test]
fn pinned_preview_says_where_its_formula_is() {
    let raw = r#"{"type":"m.room.message","content":{"body":"see $A$","format":"org.matrix.custom.html","formatted_body":"see <span data-mx-maths=\"A\">A</span>"}}"#;
    let pin = pinned_event_from_raw("$formula".to_owned(), raw, None);
    assert_eq!(pin.preview_formulas.len(), 1);
    assert_eq!(pin.preview_formulas[0].range, 4..7);
}

/// #2514: the panel kept the text a pinned message had before it was
/// edited. The pinned row must carry the replacement's current text.
#[test]
fn pinned_row_shows_the_message_text_after_an_edit() {
    let edit = replacement("The meeting is at ten.", 1_800_000_100_000);
    let event = pinned_event_from_raw(
        "$pinned:example.invalid".to_owned(),
        PINNED_EVENT,
        Some(&edit),
    );

    assert_eq!(
        event.body_preview.as_deref(),
        Some("The meeting is at ten.")
    );
    assert_eq!(event.state, PinnedEventState::Ready);
}

/// A replacement the projection cannot read, or a relation that is not a
/// replacement at all, leaves the original text in place: no panic and no
/// invented body.
#[test]
fn pinned_row_keeps_the_original_text_when_an_edit_is_unusable() {
    let mut without_new_content = serde_json::from_str::<serde_json::Value>(&replacement(
        "The meeting is at ten.",
        1_800_000_200_000,
    ))
    .expect("replacement json");
    without_new_content["content"]
        .as_object_mut()
        .unwrap()
        .remove("m.new_content");

    for edit in ["not json".to_owned(), without_new_content.to_string()] {
        let event = pinned_event_from_raw(
            "$pinned:example.invalid".to_owned(),
            PINNED_EVENT,
            Some(&edit),
        );

        assert_eq!(
            event.body_preview.as_deref(),
            Some("The meeting is at nine."),
            "unusable edit {edit}"
        );
    }
}

#[test]
fn a_room_update_reports_the_events_its_timeline_replaces() {
    use matrix_sdk_base::sync::{JoinedRoomUpdate, RoomUpdates};

    let raw: matrix_sdk::ruma::serde::Raw<matrix_sdk::ruma::events::AnySyncTimelineEvent> =
        serde_json::from_str(&replacement("The meeting is at ten.", 1_800_000_200_000))
            .expect("raw replacement");
    let mut joined = JoinedRoomUpdate::default();
    joined
        .timeline
        .events
        .push(matrix_sdk::deserialized_responses::TimelineEvent::from_plaintext(raw));
    let mut updates = RoomUpdates::default();
    updates.joined.insert(
        matrix_sdk::ruma::owned_room_id!("!room:example.invalid"),
        joined,
    );

    let replaced = replaced_event_ids(&updates);

    assert_eq!(
        replaced
            .get("!room:example.invalid")
            .map(|targets| targets.iter().cloned().collect::<Vec<_>>()),
        Some(vec!["$pinned:example.invalid".to_owned()])
    );
}

/// The whole way: the pin is in room state, the edit arrives as a sync
/// timeline event, and the pinned projection must carry the edited text.
#[tokio::test]
async fn pinned_projection_shows_the_edit_that_arrived_through_sync() {
    use matrix_sdk::ruma::events::{AnySyncStateEvent, AnySyncTimelineEvent};
    use matrix_sdk::ruma::serde::Raw;
    use matrix_sdk::test_utils::mocks::MatrixMockServer;
    use matrix_sdk_test::JoinedRoomBuilder;
    use wiremock::{
        Mock, ResponseTemplate,
        matchers::{method, path_regex},
    };

    let server = MatrixMockServer::new().await;
    let client = server.client_builder().build().await;
    let room_id = matrix_sdk::ruma::room_id!("!pinned-edit:example.invalid");
    server.sync_joined_room(&client, room_id).await;

    let raw_event = |value: serde_json::Value| {
        serde_json::from_value::<Raw<AnySyncTimelineEvent>>(value).expect("raw event")
    };
    let raw_state_event = |value: serde_json::Value| {
        serde_json::from_value::<Raw<AnySyncStateEvent>>(value).expect("raw state event")
    };

    server
        .mock_sync()
        .ok_and_run(&client, |builder| {
            builder.add_joined_room(
                JoinedRoomBuilder::new(room_id)
                    .add_state_event(raw_state_event(serde_json::json!({
                        "type": "m.room.pinned_events",
                        "state_key": "",
                        "event_id": "$pins:example.invalid",
                        "sender": "@alice:example.invalid",
                        "origin_server_ts": 1_800_000_050_000u64,
                        "content": {"pinned": ["$pinned:example.invalid"]}
                    })))
                    .add_timeline_event(raw_event(
                        serde_json::from_str::<serde_json::Value>(PINNED_EVENT)
                            .expect("pinned event json"),
                    )),
            );
        })
        .await;

    server
        .mock_sync()
        .ok_and_run(&client, |builder| {
            builder.add_joined_room(
                JoinedRoomBuilder::new(room_id).add_timeline_event(raw_event(
                    serde_json::from_str::<serde_json::Value>(&replacement(
                        "The meeting is at ten.",
                        1_800_000_100_000,
                    ))
                    .expect("replacement json"),
                )),
            );
        })
        .await;

    Mock::given(method("GET"))
        .and(path_regex(
            r"^/_matrix/client/v3/rooms/.*/state/m.room.pinned_events/?$",
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "pinned": ["$pinned:example.invalid"]
        })))
        .mount(&server)
        .await;

    let session = koushi_sdk::MatrixClientSession::from_client_for_testing(
        client,
        koushi_state::SessionInfo {
            homeserver: server.uri(),
            user_id: "@alice:example.invalid".to_owned(),
            device_id: "ALICE".to_owned(),
            authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
        },
    );

    let pinned = super::load_pinned_events_for_room(&session, room_id.as_str())
        .await
        .expect("pinned projection");

    assert_eq!(pinned.len(), 1);
    assert_eq!(
        pinned[0].body_preview.as_deref(),
        Some("The meeting is at ten.")
    );
}

/// #2514: a pinned event fetched via /event is not in the event cache; the
/// homeserver bundles the edit in `unsigned.m.relations.m.replace`. The row
/// must show the edited text the SDK timeline shows.
#[tokio::test]
async fn pinned_projection_applies_the_bundled_edit_from_a_fetched_event() {
    use matrix_sdk::deserialized_responses::TimelineEvent;
    use matrix_sdk::ruma::events::{AnySyncStateEvent, AnySyncTimelineEvent};
    use matrix_sdk::ruma::serde::Raw;
    use matrix_sdk::test_utils::mocks::MatrixMockServer;
    use matrix_sdk_test::JoinedRoomBuilder;
    use wiremock::{
        Mock, ResponseTemplate,
        matchers::{method, path_regex},
    };

    let server = MatrixMockServer::new().await;
    let client = server.client_builder().build().await;
    let room_id = matrix_sdk::ruma::room_id!("!pinned-fetch-edit:example.invalid");
    server.sync_joined_room(&client, room_id).await;

    let pinned_state = serde_json::json!({
        "type": "m.room.pinned_events",
        "state_key": "",
        "event_id": "$pins:example.invalid",
        "sender": "@alice:example.invalid",
        "origin_server_ts": 1_800_000_050_000u64,
        "content": {"pinned": ["$pinned:example.invalid"]}
    });
    server
        .mock_sync()
        .ok_and_run(&client, |builder| {
            builder.add_joined_room(
                JoinedRoomBuilder::new(room_id).add_state_event(
                    serde_json::from_value::<Raw<AnySyncStateEvent>>(pinned_state)
                        .expect("raw pinned state"),
                ),
            );
        })
        .await;

    // The pinned message is absent from the local cache: it is only available
    // through GET /event, whose response carries the bundled replacement.
    let fetched = serde_json::json!({
        "event_id": "$pinned:example.invalid",
        "sender": "@alice:example.invalid",
        "origin_server_ts": 1_800_000_000_000u64,
        "type": "m.room.message",
        "content": {"msgtype": "m.text", "body": "The meeting is at nine."},
        "unsigned": {
            "m.relations": {
                "m.replace": serde_json::from_str::<serde_json::Value>(&replacement(
                    "The meeting is at ten.",
                    1_800_000_100_000,
                ))
                .expect("replacement json")
            }
        }
    });
    let fetched_raw =
        serde_json::from_value::<Raw<AnySyncTimelineEvent>>(fetched).expect("raw fetched event");
    server
        .mock_room_event()
        .ok(TimelineEvent::from_plaintext(fetched_raw))
        .mock_once()
        .mount()
        .await;

    Mock::given(method("GET"))
        .and(path_regex(
            r"^/_matrix/client/v3/rooms/.*/state/m.room.pinned_events/?$",
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "pinned": ["$pinned:example.invalid"]
        })))
        .mount(&server)
        .await;

    let session = koushi_sdk::MatrixClientSession::from_client_for_testing(
        client,
        koushi_state::SessionInfo {
            homeserver: server.uri(),
            user_id: "@alice:example.invalid".to_owned(),
            device_id: "ALICE".to_owned(),
            authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
        },
    );

    let pinned = super::load_pinned_events_for_room(&session, room_id.as_str())
        .await
        .expect("pinned projection");

    assert_eq!(pinned.len(), 1);
    assert_eq!(
        pinned[0].body_preview.as_deref(),
        Some("The meeting is at ten.")
    );
}

/// A redacted pinned event must not show edited text, even when a replacement
/// is supplied alongside it.
#[test]
fn a_redacted_pinned_row_does_not_leak_edited_text() {
    let redacted = r#"{
        "event_id":"$pinned:example.invalid",
        "sender":"@alice:example.invalid",
        "origin_server_ts":1800000000000,
        "type":"m.room.message",
        "content":{"msgtype":"m.text","body":"The meeting is at nine."},
        "unsigned":{"redacted_because":{
            "event_id":"$redaction:example.invalid",
            "sender":"@moderator:example.invalid",
            "origin_server_ts":1800000002000,
            "type":"m.room.message",
            "content":{}
        }}
    }"#;
    let edit = replacement("The meeting is at ten.", 1_800_000_100_000);
    let event = pinned_event_from_raw("$pinned:example.invalid".to_owned(), redacted, Some(&edit));

    assert!(event.redacted);
    assert_eq!(event.body_preview, None);
}

#[test]
fn pinned_raw_projection_preserves_event_order_metadata_and_thread_relation() {
    let event = pinned_event_from_raw(
        "$fallback:example.invalid".to_owned(),
        r#"{
            "event_id":"$reply:example.invalid",
            "sender":"@bob:example.invalid",
            "origin_server_ts":1800000000000,
            "type":"m.room.message",
            "content":{
                "msgtype":"m.text",
                "body":"Pinned reply",
                "m.relates_to":{"rel_type":"m.thread","event_id":"$root:example.invalid"}
            }
        }"#,
        None,
    );

    assert_eq!(event.event_id, "$reply:example.invalid");
    assert_eq!(event.sender.as_deref(), Some("@bob:example.invalid"));
    assert_eq!(event.timestamp_ms, Some(1_800_000_000_000));
    assert_eq!(event.body_preview.as_deref(), Some("Pinned reply"));
    assert_eq!(
        event.thread_root_event_id.as_deref(),
        Some("$root:example.invalid")
    );
    assert_eq!(event.state, PinnedEventState::Ready);
}

/// #2514 review: a newer replacement whose text the row cannot use must not
/// hide an older usable one. The selector filters before it ranks; when no
/// replacement is usable, the row keeps the original text.
#[test]
fn an_older_usable_edit_beats_a_newer_unusable_one() {
    use matrix_sdk::deserialized_responses::TimelineEvent;
    use matrix_sdk::ruma::events::AnySyncTimelineEvent;
    use matrix_sdk::ruma::serde::Raw;

    let timeline_event = |raw: &str| {
        let raw = serde_json::from_str::<Raw<AnySyncTimelineEvent>>(raw).expect("raw event");
        TimelineEvent::from_plaintext(raw)
    };

    let target = timeline_event(PINNED_EVENT);
    let usable = timeline_event(&replacement("The meeting is at ten.", 1_800_000_100_000));
    let mut newer_unusable = serde_json::from_str::<serde_json::Value>(&replacement(
        "The meeting is at eleven.",
        1_800_000_300_000,
    ))
    .expect("replacement json");
    newer_unusable["content"]
        .as_object_mut()
        .unwrap()
        .remove("m.new_content");
    let newer_unusable = timeline_event(&newer_unusable.to_string());

    let relations = [newer_unusable.clone(), usable];
    let selected = super::latest_usable_pinned_edit(&target, &relations)
        .expect("the older usable edit is still selected");
    assert_eq!(
        super::replacement_body_from_raw(selected.raw().json().get()).as_deref(),
        Some("The meeting is at ten.")
    );

    let only_unusable = [newer_unusable];
    let none = super::latest_usable_pinned_edit(&target, &only_unusable);
    assert!(none.is_none(), "no usable replacement means no edit");
    let row = pinned_event_from_raw("$pinned:example.invalid".to_owned(), PINNED_EVENT, None);
    assert_eq!(
        row.body_preview.as_deref(),
        Some("The meeting is at nine."),
        "the original text survives when no replacement is usable"
    );
}

async fn actor_with_pinned_room(
    server: &matrix_sdk::test_utils::mocks::MatrixMockServer,
) -> (
    RoomActorHandle,
    mpsc::Receiver<Vec<koushi_state::AppAction>>,
    broadcast::Receiver<CoreEvent>,
    String,
) {
    let client = server.client_builder().build().await;
    let room_id = matrix_sdk::ruma::room_id!("!pins:example.invalid").to_owned();
    server.sync_joined_room(&client, &room_id).await;
    let session = std::sync::Arc::new(koushi_sdk::MatrixClientSession::from_client_for_testing(
        client.clone(),
        koushi_state::SessionInfo {
            homeserver: server.uri(),
            user_id: client.user_id().expect("user id").to_string(),
            device_id: client.device_id().expect("device id").to_string(),
            authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
        },
    ));
    let (action_tx, action_rx) = mpsc::channel(32);
    let (event_tx, event_rx) = broadcast::channel(32);
    let handle = RoomActor::spawn(
        action_tx,
        event_tx,
        crate::SlidingSyncDiagnostics::default(),
    );
    assert!(
        handle
            .send(RoomMessage::SessionEstablished {
                account_epoch: 0,
                session,
            })
            .await
    );
    assert!(
        handle.test_set_known_rooms([room_id.to_string()]).await,
        "test actor accepts the known room"
    );
    (handle, action_rx, event_rx, room_id.to_string())
}

async fn next_action(
    actions: &mut mpsc::Receiver<Vec<koushi_state::AppAction>>,
) -> Vec<koushi_state::AppAction> {
    tokio::time::timeout(std::time::Duration::from_secs(5), actions.recv())
        .await
        .expect("action timeout")
        .expect("action channel")
}

fn has_diagnostic(
    records: &[koushi_diagnostics::DiagnosticRecord],
    operation: &'static str,
    stage: &'static str,
) -> bool {
    records.iter().any(|record| {
        record.event.source == "core.room"
            && record.event.stage == stage
            && record.event.fields.iter().any(|field| {
                field.key == "operation"
                    && field.value == koushi_diagnostics::DiagnosticValue::Token(operation)
            })
    })
}

#[tokio::test]
async fn pin_writes_server_state_and_records_write_and_refresh_outcomes() {
    use koushi_protocol::command::RoomCommand;
    use matrix_sdk::test_utils::mocks::MatrixMockServer;
    use serde_json::json;

    let _diagnostic_lock = koushi_diagnostics::test_support::lock_async().await;
    let server = MatrixMockServer::new().await;
    let (handle, mut actions, mut events, room_id) = actor_with_pinned_room(&server).await;
    let existing = matrix_sdk::ruma::owned_event_id!("$existing:example.invalid");
    let target = matrix_sdk::ruma::owned_event_id!("$target:example.invalid");
    server
        .mock_get_room_state_event(
            &matrix_sdk::ruma::events::StateEventType::RoomPinnedEvents,
            "",
        )
        .ok_json(json!({ "pinned": [existing] }))
        .mock_once()
        .mount()
        .await;
    server
        .mock_set_room_pinned_events()
        .body_json(json!({ "pinned": [existing, target] }))
        .ok(matrix_sdk::ruma::event_id!("$pins:example.invalid").to_owned())
        .mock_once()
        .mount()
        .await;
    server
        .mock_get_room_state_event(
            &matrix_sdk::ruma::events::StateEventType::RoomPinnedEvents,
            "",
        )
        .ok_json(json!({ "pinned": [existing, target] }))
        .mount()
        .await;

    let cursor = koushi_diagnostics::test_support::detail_cursor();
    let request_id = make_request_id(2829);
    assert!(
        handle
            .send(RoomMessage::Command(RoomCommand::PinEvent {
                request_id,
                room_id: room_id.clone(),
                event_id: target.to_string(),
            }))
            .await
    );

    let mut saw_requested = false;
    let mut saw_completed = false;
    while !(saw_requested && saw_completed) {
        for action in next_action(&mut actions).await {
            match action {
                koushi_state::AppAction::PinEventRequested { .. } => saw_requested = true,
                koushi_state::AppAction::PinEventCompleted { .. } => saw_completed = true,
                _ => {}
            }
        }
    }
    let event = tokio::time::timeout(std::time::Duration::from_secs(5), events.recv())
        .await
        .expect("event timeout")
        .expect("event");
    assert!(matches!(
        event,
        CoreEvent::Room(koushi_protocol::event::RoomEvent::PinEventCompleted { request_id: id, .. })
            if id == request_id
    ));
    let updated = next_action(&mut actions).await;
    assert!(
        updated.iter().any(|action| matches!(
            action,
            koushi_state::AppAction::RoomPinnedEventsUpdated { room_id: id, pinned }
                if id == &room_id
                    && pinned.iter().any(|event| event.event_id.as_str() == existing.as_str())
                    && pinned.iter().any(|event| event.event_id.as_str() == target.as_str())
        )),
        "the refresh must project the server's updated pinned list: {updated:?}"
    );

    let records = koushi_diagnostics::test_support::detail_records_since(cursor);
    assert!(has_diagnostic(&records, "pin_event", "submitted"));
    assert!(has_diagnostic(&records, "pin_event", "written"));
    assert!(has_diagnostic(
        &records,
        "pinned_events_refresh",
        "succeeded"
    ));
    let serialized = serde_json::to_string(&records).expect("diagnostics json");
    assert!(
        !serialized.contains(room_id.as_str()) && !serialized.contains(target.as_str()),
        "pin diagnostics must not carry room or event ids"
    );

    assert!(handle.send(RoomMessage::Shutdown).await);
    let _ = tokio::time::timeout(std::time::Duration::from_secs(5), handle.join()).await;
}

#[tokio::test]
async fn failed_pin_write_emits_failure_and_never_updates_the_count() {
    use koushi_protocol::command::RoomCommand;
    use koushi_protocol::event::RoomEvent;
    use matrix_sdk::test_utils::mocks::MatrixMockServer;
    use serde_json::json;

    let _diagnostic_lock = koushi_diagnostics::test_support::lock_async().await;
    let server = MatrixMockServer::new().await;
    let (handle, mut actions, mut events, room_id) = actor_with_pinned_room(&server).await;
    let target = matrix_sdk::ruma::owned_event_id!("$target:example.invalid");
    server
        .mock_get_room_state_event(
            &matrix_sdk::ruma::events::StateEventType::RoomPinnedEvents,
            "",
        )
        .ok_json(json!({ "pinned": [] }))
        .mock_once()
        .mount()
        .await;
    server
        .mock_set_room_pinned_events()
        .unauthorized()
        .mock_once()
        .mount()
        .await;

    let cursor = koushi_diagnostics::test_support::detail_cursor();
    let request_id = make_request_id(2830);
    assert!(
        handle
            .send(RoomMessage::Command(RoomCommand::PinEvent {
                request_id,
                room_id: room_id.clone(),
                event_id: target.to_string(),
            }))
            .await
    );

    let mut saw_failed = false;
    while !saw_failed {
        for action in next_action(&mut actions).await {
            match action {
                koushi_state::AppAction::RoomPinnedEventsUpdated { .. } => {
                    panic!("a failed write must not project a pinned count increase")
                }
                koushi_state::AppAction::PinEventFailed { .. } => saw_failed = true,
                _ => {}
            }
        }
    }
    let event = tokio::time::timeout(std::time::Duration::from_secs(5), events.recv())
        .await
        .expect("event timeout")
        .expect("event");
    assert!(
        matches!(
            event,
            CoreEvent::OperationFailed { request_id: id, failure: CoreFailure::RoomOperationFailed { .. } }
                if id == request_id
        ),
        "a failed pin write must report OperationFailed, got {event:?}"
    );
    assert!(
        !matches!(
            events.try_recv(),
            Ok(CoreEvent::Room(RoomEvent::PinEventCompleted { .. }))
        ),
        "a failed write must not emit PinEventCompleted"
    );
    let records = koushi_diagnostics::test_support::detail_records_since(cursor);
    assert!(has_diagnostic(&records, "pin_event", "submitted"));
    assert!(!has_diagnostic(&records, "pin_event", "written"));

    assert!(handle.send(RoomMessage::Shutdown).await);
    let _ = tokio::time::timeout(std::time::Duration::from_secs(5), handle.join()).await;
}

#[tokio::test]
async fn failed_pin_read_reports_failure_and_never_updates_the_count() {
    use koushi_protocol::command::RoomCommand;
    use matrix_sdk::ruma::events::StateEventType;
    use matrix_sdk::test_utils::mocks::MatrixMockServer;
    use serde_json::json;

    let cases = [
        (
            403,
            json!({ "errcode": "M_FORBIDDEN", "error": "forbidden" }),
        ),
        (500, json!({ "errcode": "M_UNKNOWN", "error": "boom" })),
        (
            404,
            json!({ "errcode": "M_UNRECOGNIZED", "error": "unrecognized" }),
        ),
    ];
    for (index, (status, body)) in cases.into_iter().enumerate() {
        let _diagnostic_lock = koushi_diagnostics::test_support::lock_async().await;
        let server = MatrixMockServer::new().await;
        let (handle, mut actions, mut events, room_id) = actor_with_pinned_room(&server).await;
        let target = matrix_sdk::ruma::owned_event_id!("$target:example.invalid");
        server
            .mock_get_room_state_event(&StateEventType::RoomPinnedEvents, "")
            .respond_with_code_and_json(status, body)
            .mock_once()
            .mount()
            .await;
        server
            .mock_set_room_pinned_events()
            .ok(matrix_sdk::ruma::event_id!("$pins:example.invalid").to_owned())
            .never()
            .mount()
            .await;

        let request_id = make_request_id(2831 + index as u64);
        assert!(
            handle
                .send(RoomMessage::Command(RoomCommand::PinEvent {
                    request_id,
                    room_id: room_id.clone(),
                    event_id: target.to_string(),
                }))
                .await
        );

        let mut saw_failed = false;
        while !saw_failed {
            for action in next_action(&mut actions).await {
                match action {
                    koushi_state::AppAction::RoomPinnedEventsUpdated { .. } => {
                        panic!("a failed read must not project a pinned count change")
                    }
                    koushi_state::AppAction::PinEventFailed { .. } => saw_failed = true,
                    _ => {}
                }
            }
        }
        let event = tokio::time::timeout(std::time::Duration::from_secs(5), events.recv())
            .await
            .expect("event timeout")
            .expect("event");
        assert!(
            matches!(
                event,
                CoreEvent::OperationFailed { request_id: id, failure: CoreFailure::RoomOperationFailed { .. } }
                    if id == request_id
            ),
            "a failed pin read must report OperationFailed, got {event:?}"
        );
        server.verify().await;

        assert!(handle.send(RoomMessage::Shutdown).await);
        let _ = tokio::time::timeout(std::time::Duration::from_secs(5), handle.join()).await;
    }
}
