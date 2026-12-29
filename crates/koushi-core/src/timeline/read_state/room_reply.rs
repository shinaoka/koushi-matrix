use super::{
    ReadTarget, TimelineActor, TimelineActorControl, TimelineManagerActor, TimelineMessage,
    TimelinePositionIndex, is_attention_eligible_event, timeline_item_event_id,
};
use crate::read_state::{ReadAdmissionStatus, ReadStateKey};
use koushi_protocol::event::{TimelineItem, TimelineViewportObservation};
use koushi_protocol::ids::{TimelineGeneration, TimelineKey, TimelineKind};
use std::collections::HashSet;

/// Only remote, renderable replies in the precise displayed range can carry
/// thread read evidence. Historical room positions are valid too.
pub(super) fn settled_room_reply_targets(
    rows: &[TimelineItem],
    window_revision: u64,
    generation: TimelineGeneration,
    index: &TimelinePositionIndex,
    observation: &TimelineViewportObservation,
) -> Vec<(String, ReadTarget)> {
    if observation.settled_thread_reply_event_ids.is_empty()
        || !observation.visible_gap_ids.is_empty()
        || observation.settled_thread_reply_generation != Some(generation.0)
        || observation.settled_thread_reply_actor_generation != Some(index.actor_generation())
        || observation.display_window_revision != Some(window_revision)
        || observation.settled_thread_reply_event_ids.len() > rows.len()
    {
        return Vec::new();
    }
    let row_index = |id: Option<&str>| {
        let id = id?;
        rows.iter()
            .position(|row| !row.is_hidden && timeline_item_event_id(row) == Some(id))
    };
    let (Some(first), Some(last)) = (
        row_index(observation.first_visible_event_id.as_deref()),
        row_index(observation.last_visible_event_id.as_deref()),
    ) else {
        return Vec::new();
    };
    let Some(span) = rows.get(first..=last) else {
        return Vec::new();
    };
    let requested: HashSet<&str> = observation
        .settled_thread_reply_event_ids
        .iter()
        .map(String::as_str)
        .collect();
    span.iter()
        .filter_map(|row| {
            let root = row.thread_root.as_ref()?;
            let id = timeline_item_event_id(row)?;
            if !requested.contains(id)
                || root == id
                || row.unable_to_decrypt.is_some()
                || !is_attention_eligible_event(row)
            {
                return None;
            }
            Some((
                root.clone(),
                ReadTarget::with_position(id.to_owned(), index.evidence(id)?),
            ))
        })
        .collect()
}

impl TimelineActor {
    pub(in crate::timeline) async fn observe_settled_room_replies(
        &self,
        observation: &TimelineViewportObservation,
    ) {
        if !matches!(self.key.kind, TimelineKind::Room { .. })
            || !self.send_read_receipts
            || observation.settled_thread_reply_event_ids.is_empty()
        {
            return;
        }
        let targets = settled_room_reply_targets(
            self.display_projection.display_items(),
            self.display_projection.window_revision,
            self.generation,
            &self.position_tx.borrow(),
            observation,
        );
        if !targets.is_empty() {
            let _ = self
                .manager_tx
                .send(TimelineMessage::SettledRoomRepliesObserved {
                    key: self.key.clone(),
                    actor_generation: self.actor_generation,
                    targets,
                })
                .await;
        }
    }
}

impl TimelineManagerActor {
    /// A room row and an open thread share a receipt key, but their rank
    /// spaces differ. Compare two ids only inside one open index (this
    /// timeline's, or the sibling room/thread of the same root) that places
    /// both. If some open index places the known boundary but none orders it
    /// against the candidate, the existing boundary wins. A known boundary no
    /// open index places has aged out of every loaded window; a placed candidate
    /// then advances instead of wedging behind it. An unplaced candidate never
    /// displaces anything.
    pub(super) fn covered_thread_receipt(
        &self,
        key: &TimelineKey,
        read_key: &ReadStateKey,
        candidate: &str,
    ) -> Option<(ReadTarget, bool)> {
        let ReadStateKey::ThreadRead {
            room_id,
            root_event_id,
        } = read_key
        else {
            return None;
        };
        let service = self
            .thread_root_projection_service
            .lock()
            .expect("thread-root projection lock");
        let receipt = service.acknowledged_thread_reply(room_id, root_event_id);
        let sibling = TimelineKey {
            account_key: key.account_key.clone(),
            kind: match &key.kind {
                TimelineKind::Room { .. } => TimelineKind::Thread {
                    room_id: room_id.clone(),
                    root_event_id: root_event_id.clone(),
                },
                _ => TimelineKind::Room {
                    room_id: room_id.clone(),
                },
            },
        };
        let indices = [key, &sibling]
            .into_iter()
            .filter_map(|key| self.timelines.get(key)?.read_position_index())
            .collect::<Vec<_>>();
        let covers = |known: &str| {
            if known == candidate
                || indices
                    .iter()
                    .all(|index| index.evidence(candidate).is_none())
            {
                return true;
            }
            for index in &indices {
                if let (Some(old), Some(new)) = (index.evidence(known), index.evidence(candidate)) {
                    return old.rank >= new.rank;
                }
            }
            indices.iter().any(|index| index.evidence(known).is_some())
        };
        if let Some(pending) = self.read_workers.state.desired_target(read_key)
            && covers(pending.event_id())
        {
            return Some((pending.clone(), false));
        }
        receipt
            .filter(|id| covers(id))
            .map(|id| (ReadTarget::new(id.to_owned()), true))
    }

    pub(in crate::timeline) async fn handle_settled_room_replies(
        &mut self,
        key: &TimelineKey,
        actor_generation: u64,
        targets: Vec<(String, ReadTarget)>,
    ) {
        let TimelineKind::Room { room_id } = &key.kind else {
            return;
        };
        if !self.read_workers.send_read_receipts {
            return;
        }
        let Some(index) = self
            .timelines
            .get(key)
            .and_then(|handle| handle.read_position_index())
        else {
            return;
        };
        if index.actor_generation() != actor_generation {
            return;
        }
        let mut admitted = Vec::new();
        for (root_event_id, target) in targets {
            let event_id = target.event_id();
            if target.position().is_none()
                || index.evidence(event_id) != target.position()
                || !self
                    .thread_root_projection_service
                    .lock()
                    .expect("thread-root projection lock")
                    .can_observe_latest_reply(room_id, &root_event_id, event_id)
            {
                continue;
            }
            let read_key = ReadStateKey::ThreadRead {
                room_id: room_id.clone(),
                root_event_id,
            };
            if self
                .covered_thread_receipt(key, &read_key, event_id)
                .is_some()
            {
                continue;
            }
            let admission = self.read_workers.state.admit_background(
                self.read_workers.state.session_generation(),
                read_key.clone(),
                target,
            );
            super::record_read_admission(&read_key, admission.diagnostic());
            if let Some(superseded) = admission.superseded_operation() {
                self.read_workers.cancel(superseded);
            }
            if !matches!(admission.status(), ReadAdmissionStatus::Rejected(_)) {
                admitted.push(read_key);
            }
        }
        if !admitted.is_empty() {
            self.read_workers.publish_persistence();
            for read_key in admitted {
                self.wake_read_operation(&read_key).await;
            }
        }
    }

    /// A thread receipt can originate in the room timeline. Refresh the room's
    /// SDK-owned attention on success, even when no thread pane is mounted.
    pub(super) async fn refresh_room_after_thread_read(
        &mut self,
        room_id: &str,
        root_event_id: &str,
    ) {
        if let Some((_, handle)) = self.timelines.iter().find(
            |(key, _)| matches!(&key.kind, TimelineKind::Room { room_id: id } if id == room_id),
        ) {
            let _ = handle
                .send_control(TimelineActorControl::RefreshThreadUnreadRoot {
                    root_event_id: root_event_id.to_owned(),
                })
                .await;
        }
    }
}
