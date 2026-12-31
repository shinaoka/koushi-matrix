use super::actor::RoomActor;
use super::actor::RoomMessage;
use super::list_observer::state_contains_pinned_events;
use super::operations::{
    classify_room_error, operation_failure_kind, room_failure_token, trace_room_operation,
};
use crate::executor;
use koushi_protocol::event::{CoreEvent, RoomEvent};
use koushi_protocol::failure::{CoreFailure, RoomFailureKind};
use koushi_protocol::ids::RequestId;
use koushi_sdk::{MatrixClientSession, MatrixPinnedEventOutcome};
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

#[derive(serde::Deserialize)]
struct TimelineEventRelation {
    content: EventContentRelation,
}

#[derive(serde::Deserialize)]
struct EventContentRelation {
    #[serde(rename = "m.relates_to")]
    relates_to: Option<ReplacementRelation>,
}

#[derive(serde::Deserialize)]
struct ReplacementRelation {
    rel_type: Option<String>,
    event_id: Option<String>,
}

pub(super) fn replaced_event_ids(
    updates: &matrix_sdk_base::sync::RoomUpdates,
) -> std::collections::BTreeMap<String, BTreeSet<String>> {
    let mut replaced = std::collections::BTreeMap::new();
    for (room_id, update) in &updates.joined {
        for event in &update.timeline.events {
            let Ok(parsed) =
                serde_json::from_str::<TimelineEventRelation>(event.raw().json().get())
            else {
                continue;
            };
            let Some(relation) = parsed.content.relates_to else {
                continue;
            };
            if relation.rel_type.as_deref() != Some("m.replace") {
                continue;
            }
            let Some(target) = relation.event_id else {
                continue;
            };
            replaced
                .entry(room_id.to_string())
                .or_insert_with(BTreeSet::new)
                .insert(target);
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
                let edit = match latest_cached_edit(&room, &event).await {
                    Some(edit) => Some(edit),
                    None => latest_bundled_edit(&event),
                };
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
    latest_usable_pinned_edit(event, &relations).cloned()
}

/// A replacement bundled by the homeserver in `unsigned.m.relations.m.replace`.
///
/// #2514: a fetched pinned event (or one fetched after a limited-sync gap) is
/// not in the event cache, so its bundled replacement is the same edit the SDK
/// timeline applies. It goes through the same validity and usable-body checks.
fn latest_bundled_edit(
    target: &matrix_sdk::deserialized_responses::TimelineEvent,
) -> Option<matrix_sdk::deserialized_responses::TimelineEvent> {
    use matrix_sdk::deserialized_responses::TimelineEvent;
    use matrix_sdk::ruma::events::AnySyncTimelineEvent;
    use matrix_sdk::ruma::serde::Raw;

    let raw_unsigned: Raw<serde_json::Value> = target.raw().get_field("unsigned").ok()??;
    let raw_relations: Raw<serde_json::Value> = raw_unsigned.get_field("m.relations").ok()??;
    let raw_replace: Raw<AnySyncTimelineEvent> = raw_relations.get_field("m.replace").ok()??;
    let bundled = TimelineEvent::from_plaintext(raw_replace);
    latest_usable_pinned_edit(target, std::slice::from_ref(&bundled)).cloned()
}

/// The replacement a pinned row can display, ranked only among usable edits.
fn latest_usable_pinned_edit<'a>(
    target: &matrix_sdk::deserialized_responses::TimelineEvent,
    relations: &'a [matrix_sdk::deserialized_responses::TimelineEvent],
) -> Option<&'a matrix_sdk::deserialized_responses::TimelineEvent> {
    crate::timeline::latest_valid_edit_matching(target, relations, |relation| {
        replacement_body_from_raw(relation.raw().json().get()).is_some()
    })
}

/// The text a pinned row can display from a replacement, if it carries one.
///
/// The SDK validator accepts a plaintext replacement without `m.new_content`
/// (or with a non-string body), which would make the row fall back to the
/// original text. The pinned selector filters on this before ranking.
fn replacement_body_from_raw(edit_raw_json: &str) -> Option<String> {
    serde_json::from_str::<serde_json::Value>(edit_raw_json)
        .ok()?
        .get("content")?
        .get("m.new_content")?
        .get("body")?
        .as_str()
        .map(str::to_owned)
}

fn pinned_event_unavailable(event_id: String) -> PinnedEvent {
    PinnedEvent {
        preview_formulas: Vec::new(),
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
    let replacement_content = edit_raw_json
        .and_then(|edit| serde_json::from_str::<serde_json::Value>(edit).ok())
        .and_then(|edit| edit.get("content")?.get("m.new_content").cloned())
        .filter(|content| {
            content
                .get("body")
                .and_then(serde_json::Value::as_str)
                .is_some()
        });
    let shown = replacement_content.as_ref().unwrap_or(content);
    let body_preview = if redacted {
        None
    } else {
        crate::timeline::raw_content_spoiler_preview(shown)
    };
    let preview_formulas = body_preview
        .as_deref()
        .map(|preview| {
            crate::timeline::preview_formulas(
                preview,
                crate::timeline::raw_content_formatted_body(shown),
            )
        })
        .unwrap_or_default();
    PinnedEvent {
        preview_formulas,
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

fn pinned_event_stage(outcome: MatrixPinnedEventOutcome) -> &'static str {
    match outcome {
        MatrixPinnedEventOutcome::Written => "written",
        MatrixPinnedEventOutcome::Unchanged => "unchanged",
    }
}

impl RoomActor {
    pub(super) async fn handle_pin_event(
        &mut self,
        request_id: RequestId,
        room_id: String,
        event_id: String,
    ) {
        trace_room_operation("pin_event", "submitted", request_id);
        let Some(session) = &self.session else {
            trace_room_operation("pin_event", "session_required", request_id);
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
            trace_room_operation("pin_event", "failed_not_found", request_id);
            self.reduce_reliable(vec![AppAction::PinEventFailed {
                request_id: request_id.sequence,
                room_id,
                kind: operation_failure_kind(RoomFailureKind::NotFound),
            }])
            .await;
            return;
        }
        match koushi_sdk::pin_event(session, &room_id, &event_id).await {
            Ok(outcome) => {
                trace_room_operation("pin_event", pinned_event_stage(outcome), request_id);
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
                trace_room_operation("pin_event", room_failure_token(kind), request_id);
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
        trace_room_operation("unpin_event", "submitted", request_id);
        let Some(session) = &self.session else {
            trace_room_operation("unpin_event", "session_required", request_id);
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
            trace_room_operation("unpin_event", "failed_not_found", request_id);
            self.reduce_reliable(vec![AppAction::UnpinEventFailed {
                request_id: request_id.sequence,
                room_id,
                kind: operation_failure_kind(RoomFailureKind::NotFound),
            }])
            .await;
            return;
        }
        match koushi_sdk::unpin_event(session, &room_id, &event_id).await {
            Ok(outcome) => {
                trace_room_operation("unpin_event", pinned_event_stage(outcome), request_id);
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
                trace_room_operation("unpin_event", room_failure_token(kind), request_id);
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
                if let Some(request_id) = request_id {
                    trace_room_operation("pinned_events_refresh", "succeeded", request_id);
                }
                self.project_pinned_events(room_id, pinned, request_id)
                    .await
            }
            Err(kind) => {
                if let Some(request_id) = request_id {
                    trace_room_operation(
                        "pinned_events_refresh",
                        room_failure_token(kind),
                        request_id,
                    );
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
mod tests;
