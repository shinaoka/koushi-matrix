use super::actor::RoomActor;
use super::actor::RoomMessage;
use super::list_observer::state_contains_pinned_events;
use super::operations::{classify_room_error, operation_failure_kind};
use crate::executor;
use koushi_protocol::event::{CoreEvent, RoomEvent};
use koushi_protocol::failure::{CoreFailure, RoomFailureKind};
use koushi_protocol::ids::RequestId;
use koushi_sdk::MatrixClientSession;
use koushi_state::{AppAction, PinnedEvent, PinnedEventState};
use std::collections::{BTreeSet, HashSet};

pub(super) fn pinned_event_room_ids(
    session: &MatrixClientSession,
    updates: &matrix_sdk_base::sync::RoomUpdates,
) -> BTreeSet<String> {
    let mut room_ids: BTreeSet<String> = updates
        .joined
        .iter()
        .filter(|(_, update)| state_contains_pinned_events(&update.state))
        .map(|(room_id, _)| room_id.to_string())
        .collect();
    // #2514: an edit reaches the room as a timeline event, not as state, so the
    // pinned projection must be rebuilt when a replacement targets a pinned
    // message; otherwise the panel keeps the text from before the edit.
    for (room_id, replaced_event_ids) in replaced_event_ids(updates) {
        let Some(room) = matrix_sdk::ruma::RoomId::parse(&room_id)
            .ok()
            .and_then(|room_id| session.client().get_room(&room_id))
        else {
            continue;
        };
        let pinned_event_ids: BTreeSet<String> = room
            .pinned_event_ids()
            .unwrap_or_default()
            .into_iter()
            .map(|event_id| event_id.to_string())
            .collect();
        if replaced_event_ids
            .iter()
            .any(|event_id| pinned_event_ids.contains(event_id))
        {
            room_ids.insert(room_id);
        }
    }
    room_ids
}

pub(super) fn replaced_event_ids(
    updates: &matrix_sdk_base::sync::RoomUpdates,
) -> std::collections::BTreeMap<String, BTreeSet<String>> {
    let mut replaced = std::collections::BTreeMap::new();
    for (room_id, update) in &updates.joined {
        for event in &update.timeline.events {
            let Ok(json) = serde_json::from_str::<serde_json::Value>(event.raw().json().get())
            else {
                continue;
            };
            let relation = json
                .get("content")
                .and_then(|content| content.get("m.relates_to"));
            if relation
                .and_then(|relation| relation.get("rel_type"))
                .and_then(serde_json::Value::as_str)
                != Some("m.replace")
            {
                continue;
            }
            let Some(target) = relation
                .and_then(|relation| relation.get("event_id"))
                .and_then(serde_json::Value::as_str)
            else {
                continue;
            };
            replaced
                .entry(room_id.to_string())
                .or_insert_with(BTreeSet::new)
                .insert(target.to_owned());
        }
    }
    replaced
}

async fn load_pinned_events_for_room(
    session: &MatrixClientSession,
    room_id: &str,
) -> Result<Vec<PinnedEvent>, RoomFailureKind> {
    let event_ids = koushi_sdk::load_pinned_event_ids(session, room_id)
        .await
        .map_err(|error| classify_room_error(&error))?;
    Ok(load_pinned_events(session, room_id, event_ids).await)
}

async fn load_pinned_events(
    session: &MatrixClientSession,
    room_id: &str,
    event_ids: Vec<String>,
) -> Vec<PinnedEvent> {
    let Ok(parsed_room_id) = matrix_sdk::ruma::RoomId::parse(room_id) else {
        return event_ids
            .into_iter()
            .map(pinned_event_unavailable)
            .collect();
    };
    let Some(room) = session.client().get_room(&parsed_room_id) else {
        return event_ids
            .into_iter()
            .map(pinned_event_unavailable)
            .collect();
    };

    let mut seen = HashSet::new();
    let mut projected = Vec::new();
    for event_id in event_ids {
        if !seen.insert(event_id.clone()) {
            continue;
        }
        let Ok(parsed_event_id) = matrix_sdk::ruma::EventId::parse(&event_id) else {
            projected.push(pinned_event_unavailable(event_id));
            continue;
        };
        let pinned = match room.load_or_fetch_event(&parsed_event_id, None).await {
            Ok(event) => {
                let edit = latest_cached_edit(&room, &event).await;
                pinned_event_from_raw(
                    event_id.clone(),
                    event.raw().json().get(),
                    edit.as_ref().map(|edit| edit.raw().json().get()),
                )
            }
            Err(_) => pinned_event_unavailable(event_id),
        };
        projected.push(pinned);
    }
    projected
}

/// The edit that applies to a pinned message, from the local event cache.
///
/// #2514: the panel kept showing the text a pinned message had before it was
/// edited. The fetched event carries its original content; the replacement
/// reaches this device only as a related event, so the row has to fold it in
/// the same way the thread root read does (#2205). An edit this device never
/// received is not in the cache and cannot be picked up here.
async fn latest_cached_edit(
    room: &matrix_sdk::Room,
    event: &matrix_sdk::deserialized_responses::TimelineEvent,
) -> Option<matrix_sdk::deserialized_responses::TimelineEvent> {
    let client = room.client();
    let event_cache = client.event_cache()?;
    let (room_cache, _drop_handles) = event_cache.room(room.room_id()).await.ok()?;
    let event_id = event.event_id()?;
    let relations = room_cache
        .find_event_relations(
            event_id,
            Some(vec![
                matrix_sdk::ruma::events::relation::RelationType::Replacement,
            ]),
        )
        .await
        .ok()?;
    crate::timeline::latest_valid_edit(event, &relations).cloned()
}

fn pinned_event_unavailable(event_id: String) -> PinnedEvent {
    PinnedEvent {
        event_id,
        sender: None,
        sender_label: None,
        body_preview: None,
        redacted: false,
        timestamp_ms: None,
        state: PinnedEventState::Unavailable,
        thread_root_event_id: None,
    }
}

fn pinned_event_from_raw(
    event_id: String,
    raw_json: &str,
    edit_raw_json: Option<&str>,
) -> PinnedEvent {
    let Ok(raw) = serde_json::from_str::<serde_json::Value>(raw_json) else {
        return pinned_event_unavailable(event_id);
    };
    let event_id = raw
        .get("event_id")
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned)
        .unwrap_or(event_id);
    let sender = raw
        .get("sender")
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned);
    let timestamp_ms = raw
        .get("origin_server_ts")
        .and_then(serde_json::Value::as_u64);
    let redacted = raw
        .get("unsigned")
        .and_then(|unsigned| unsigned.get("redacted_because"))
        .is_some();
    let content = raw.get("content").unwrap_or(&serde_json::Value::Null);
    let thread_root_event_id = content
        .get("m.relates_to")
        .and_then(|relation| relation.get("rel_type"))
        .and_then(serde_json::Value::as_str)
        .filter(|rel_type| *rel_type == "m.thread")
        .and_then(|_| content.get("m.relates_to"))
        .and_then(|relation| relation.get("event_id"))
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned);
    let is_encrypted =
        raw.get("type").and_then(serde_json::Value::as_str) == Some("m.room.encrypted");
    let body_preview = edit_raw_json
        .and_then(|edit_raw_json| serde_json::from_str::<serde_json::Value>(edit_raw_json).ok())
        .and_then(|edit| {
            edit.get("content")?
                .get("m.new_content")?
                .get("body")?
                .as_str()
                .map(str::to_owned)
        })
        .or_else(|| {
            content
                .get("body")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned)
        });
    PinnedEvent {
        event_id,
        sender,
        sender_label: None,
        body_preview,
        redacted,
        timestamp_ms,
        state: if is_encrypted {
            PinnedEventState::UnableToDecrypt
        } else {
            PinnedEventState::Ready
        },
        thread_root_event_id,
    }
}

impl RoomActor {
    pub(super) async fn handle_pin_event(
        &mut self,
        request_id: RequestId,
        room_id: String,
        event_id: String,
    ) {
        let Some(session) = &self.session else {
            self.emit_failure(request_id, CoreFailure::SessionRequired);
            return;
        };

        self.reduce_reliable(vec![AppAction::PinEventRequested {
            request_id: request_id.sequence,
            room_id: room_id.clone(),
            event_id: event_id.clone(),
        }])
        .await;
        if !self.ensure_known_room_for_message_interaction(request_id, &room_id) {
            return;
        }
        match koushi_sdk::pin_event(session, &room_id, &event_id).await {
            Ok(()) => {
                self.reduce_reliable(vec![AppAction::PinEventCompleted {
                    request_id: request_id.sequence,
                    room_id: room_id.clone(),
                }])
                .await;
                self.emit(CoreEvent::Room(RoomEvent::PinEventCompleted {
                    request_id,
                    room_id: room_id.clone(),
                    event_id,
                }));
                self.start_pinned_refresh(room_id, Some(request_id));
            }
            Err(error) => {
                let kind = classify_room_error(&error);
                self.reduce_reliable(vec![AppAction::PinEventFailed {
                    request_id: request_id.sequence,
                    room_id,
                    kind: operation_failure_kind(kind),
                }])
                .await;
                self.emit_failure(request_id, CoreFailure::RoomOperationFailed { kind });
            }
        }
    }

    pub(super) async fn handle_unpin_event(
        &mut self,
        request_id: RequestId,
        room_id: String,
        event_id: String,
    ) {
        let Some(session) = &self.session else {
            self.emit_failure(request_id, CoreFailure::SessionRequired);
            return;
        };

        self.reduce_reliable(vec![AppAction::UnpinEventRequested {
            request_id: request_id.sequence,
            room_id: room_id.clone(),
            event_id: event_id.clone(),
        }])
        .await;
        if !self.ensure_known_room_for_message_interaction(request_id, &room_id) {
            return;
        }
        match koushi_sdk::unpin_event(session, &room_id, &event_id).await {
            Ok(()) => {
                self.reduce_reliable(vec![AppAction::UnpinEventCompleted {
                    request_id: request_id.sequence,
                    room_id: room_id.clone(),
                }])
                .await;
                self.emit(CoreEvent::Room(RoomEvent::UnpinEventCompleted {
                    request_id,
                    room_id: room_id.clone(),
                    event_id,
                }));
                self.start_pinned_refresh(room_id, Some(request_id));
            }
            Err(error) => {
                let kind = classify_room_error(&error);
                self.reduce_reliable(vec![AppAction::UnpinEventFailed {
                    request_id: request_id.sequence,
                    room_id,
                    kind: operation_failure_kind(kind),
                }])
                .await;
                self.emit_failure(request_id, CoreFailure::RoomOperationFailed { kind });
            }
        }
    }

    pub(super) fn handle_pinned_events_changed(&mut self, room_ids: BTreeSet<String>) {
        for room_id in room_ids {
            self.start_pinned_refresh(room_id, None);
        }
    }

    pub(super) fn start_pinned_refresh(&mut self, room_id: String, request_id: Option<RequestId>) {
        let Some(session) = self.session.clone() else {
            return;
        };
        self.pinned_refresh_tasks.retain(|task| !task.is_finished());
        let generation = self.pinned_generation;
        self.pinned_refresh_sequence = self.pinned_refresh_sequence.wrapping_add(1).max(1);
        let sequence = self.pinned_refresh_sequence;
        self.pinned_latest_refresh.insert(room_id.clone(), sequence);
        let tx = self.self_tx.clone();
        self.pinned_refresh_tasks.push(executor::spawn(async move {
            let result = load_pinned_events_for_room(&session, &room_id).await;
            let _ = tx
                .send(RoomMessage::PinnedRefreshCompleted {
                    generation,
                    sequence,
                    request_id,
                    room_id,
                    result,
                })
                .await;
        }));
    }

    pub(super) async fn stop_pinned_refreshes(&mut self) {
        self.pinned_generation = self.pinned_generation.wrapping_add(1);
        self.pinned_latest_refresh.clear();
        for task in self.pinned_refresh_tasks.drain(..) {
            task.abort();
            let _ = task.await;
        }
    }

    pub(super) async fn handle_pinned_refresh_completed(
        &self,
        request_id: Option<RequestId>,
        room_id: String,
        result: Result<Vec<PinnedEvent>, RoomFailureKind>,
    ) {
        match result {
            Ok(pinned) => {
                self.project_pinned_events(room_id, pinned, request_id)
                    .await
            }
            Err(kind) => {
                if let Some(request_id) = request_id {
                    self.emit_failure(request_id, CoreFailure::RoomOperationFailed { kind });
                }
            }
        }
    }

    async fn project_pinned_events(
        &self,
        room_id: String,
        pinned: Vec<PinnedEvent>,
        request_id: Option<RequestId>,
    ) {
        self.reduce_reliable(vec![AppAction::RoomPinnedEventsUpdated {
            room_id: room_id.clone(),
            pinned: pinned.clone(),
        }])
        .await;
        self.emit(CoreEvent::Room(RoomEvent::PinnedEventsUpdated {
            request_id,
            room_id,
            pinned,
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::{pinned_event_from_raw, replaced_event_ids};

    use koushi_protocol::command::RoomCommand;

    use koushi_protocol::event::CoreEvent;

    use koushi_protocol::failure::CoreFailure;

    use crate::room::actor::make_request_id;
    use crate::room::actor::{RoomActor, RoomMessage};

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
}
