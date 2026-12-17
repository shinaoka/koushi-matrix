//! Session-owned lifetime of the heavy Room timeline projection.

use std::{
    collections::HashMap,
    future::{Future, pending},
    pin::Pin,
    sync::{Arc, Weak},
};

use koushi_protocol::event::{TimelineItem, TimelineItemId};
use koushi_protocol::ids::{AccountKey, TimelineKey, TimelineKind};
use tokio::sync::mpsc;

use super::{actor::TimelineActorMessage, manager::TimelineManagerActor};
use crate::read_state::{BoundaryWriter, confirmed_boundary_accepts};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ColdRoomFence {
    pub(super) selection: u64,
    pub(super) actor_generation: u64,
    pub(super) activity: u64,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct ColdRoomReadBoundary {
    pub(super) confirmed: Option<String>,
    pub(super) viewed: Option<String>,
}

/// Only work holding a particular actor's SDK resources pins that actor.
#[derive(Default)]
pub(super) struct TimelineWorkLeases(HashMap<TimelineKey, Weak<()>>);

impl TimelineWorkLeases {
    pub(super) fn acquire(&mut self, key: &TimelineKey) -> Arc<()> {
        self.0.retain(|_, lease| lease.strong_count() > 0);
        if let Some(lease) = self.0.get(key).and_then(Weak::upgrade) {
            return lease;
        }
        let lease = Arc::new(());
        self.0.insert(key.clone(), Arc::downgrade(&lease));
        lease
    }

    pub(super) fn is_held(&self, key: &TimelineKey) -> bool {
        self.0
            .get(key)
            .is_some_and(|lease| lease.strong_count() > 0)
    }
}

pub(super) fn resume_read_marker(
    items: &[TimelineItem],
    confirmed: Option<String>,
    observed: Option<String>,
) -> Option<String> {
    let (Some(confirmed), Some(observed)) = (&confirmed, &observed) else {
        return confirmed.or(observed);
    };
    let position = |event_id: &str| {
        items.iter().position(
            |item| matches!(&item.id, TimelineItemId::Event { event_id: id } if id == event_id),
        )
    };
    if matches!((position(confirmed), position(observed)), (Some(a), Some(b)) if b > a) {
        Some(observed.clone())
    } else {
        Some(confirmed.clone())
    }
}

struct Candidate {
    selection: u64,
    probed: Option<ColdRoomFence>,
    ready: Option<(u64, ColdRoomFence, ColdRoomReadBoundary)>,
}

#[derive(Default)]
pub(super) struct ColdRooms {
    foreground: Option<TimelineKey>,
    candidates: HashMap<TimelineKey, Candidate>,
    read_boundaries: HashMap<TimelineKey, ColdRoomReadBoundary>,
    retiring: Option<RoomRetirement>,
}

struct RoomRetirement {
    key: TimelineKey,
    cleanup: Pin<Box<dyn Future<Output = ()> + Send>>,
}

impl ColdRooms {
    pub(super) async fn poll_cleanup(&mut self) {
        let Some(retiring) = self.retiring.as_mut() else {
            return pending().await;
        };
        retiring.cleanup.as_mut().await;
        self.retiring = None;
    }

    pub(super) async fn finish_room_cleanup(&mut self, room_id: &str) {
        if self
            .retiring
            .as_ref()
            .is_some_and(|retiring| retiring.key.room_id() == room_id)
        {
            self.poll_cleanup().await;
        }
    }

    pub(super) async fn finish_cleanup(&mut self) {
        if self.retiring.is_some() {
            self.poll_cleanup().await;
        }
    }

    pub(super) fn select(&mut self, key: TimelineKey, selection: u64) {
        self.candidates.remove(&key);
        if let Some(previous) = self.foreground.replace(key.clone())
            && previous != key
        {
            self.candidates.insert(
                previous,
                Candidate {
                    selection,
                    probed: None,
                    ready: None,
                },
            );
        }
    }

    pub(super) fn forget(&mut self, key: &TimelineKey) {
        self.candidates.remove(key);
        self.read_boundaries.remove(key);
        if self.foreground.as_ref() == Some(key) {
            self.foreground = None;
        }
    }

    pub(super) fn forget_read_boundary(&mut self, room_id: &str) {
        self.read_boundaries
            .retain(|key, _| key.room_id() != room_id);
    }

    pub(super) fn read_boundary(&self, key: &TimelineKey) -> ColdRoomReadBoundary {
        self.read_boundaries.get(key).cloned().unwrap_or_default()
    }

    #[cfg(test)]
    pub(super) fn has_ready_candidate(&self, key: &TimelineKey) -> bool {
        self.candidates
            .get(key)
            .is_some_and(|candidate| candidate.ready.is_some())
    }
}

pub(super) type ColdRoomProbe = (
    TimelineKey,
    ColdRoomFence,
    mpsc::Sender<TimelineActorMessage>,
);

pub(super) async fn reserve_cold_room_probe(
    probe: Option<ColdRoomProbe>,
) -> (
    TimelineKey,
    ColdRoomFence,
    Option<mpsc::OwnedPermit<TimelineActorMessage>>,
) {
    let Some((key, fence, tx)) = probe else {
        return pending().await;
    };
    let permit = tx.reserve_owned().await.ok();
    (key, fence, permit)
}

impl TimelineManagerActor {
    pub(super) fn record_room_read_acknowledgement(&mut self, room_id: String, event_id: String) {
        let Some(session) = &self.session else {
            return;
        };
        let key = TimelineKey::room(AccountKey(session.info.user_id.clone()), room_id);
        let index = self
            .timelines
            .get(&key)
            .and_then(|actor| actor.read_position_index());
        let evidence = |id: &str| index.as_deref().and_then(|index| index.evidence(id));
        let boundary = self.cold_rooms.read_boundaries.entry(key).or_default();
        if confirmed_boundary_accepts(
            BoundaryWriter::Acknowledged,
            boundary.confirmed.as_deref().map(|id| (id, evidence(id))),
            (&event_id, evidence(&event_id)),
        ) {
            boundary.confirmed = Some(event_id);
        }
    }

    pub(super) fn next_cold_room_probe(&self) -> Option<ColdRoomProbe> {
        self.cold_rooms
            .candidates
            .iter()
            .find_map(|(key, candidate)| {
                let handle = self.timelines.get(key)?;
                let fence = ColdRoomFence {
                    selection: candidate.selection,
                    actor_generation: handle.read_position_index()?.actor_generation(),
                    activity: handle.cold_room_activity()?,
                };
                (candidate.probed != Some(fence)).then(|| (key.clone(), fence, handle.tx.clone()))
            })
    }

    pub(super) fn send_cold_room_probe(
        &mut self,
        key: TimelineKey,
        fence: ColdRoomFence,
        permit: Option<mpsc::OwnedPermit<TimelineActorMessage>>,
    ) {
        if let Some(candidate) = self.cold_rooms.candidates.get_mut(&key) {
            candidate.probed = Some(fence);
            candidate.ready = None;
            if let Some(permit) = permit {
                permit.send(TimelineActorMessage::PrepareColdRoomRelease(fence));
            } else {
                let boundary = self
                    .cold_rooms
                    .read_boundaries
                    .get(&key)
                    .cloned()
                    .unwrap_or_default();
                candidate.ready = Some((fence.actor_generation, fence, boundary));
            }
        }
    }

    pub(super) fn record_cold_room_ready(
        &mut self,
        key: TimelineKey,
        actor_generation: u64,
        fence: ColdRoomFence,
        read_boundary: ColdRoomReadBoundary,
    ) {
        if let Some(candidate) = self.cold_rooms.candidates.get_mut(&key)
            && candidate.probed == Some(fence)
        {
            candidate.ready = Some((actor_generation, fence, read_boundary));
        }
    }

    pub(super) fn next_releasable_cold_room(&self) -> Option<TimelineKey> {
        if self.cold_rooms.retiring.is_some() {
            return None;
        }
        self.cold_rooms
            .candidates
            .iter()
            .find_map(|(key, candidate)| {
                let (actor_generation, fence, _) = candidate.ready.as_ref()?;
                let handle = self.timelines.get(key)?;
                (self.live_tail_refreshes.active_key() != Some(key)
                    && self.navigation_projection_rx.as_ref().is_none_or(|rx| {
                        rx.borrow()
                            .room
                            .as_ref()
                            .is_none_or(|room| &room.key != key)
                    })
                    && handle.cold_room_activity() == Some(fence.activity)
                    && handle.read_position_index()?.actor_generation() == *actor_generation
                    && !self.mutation_lane.has_timeline_work(key)
                    && !self.send_enqueue_workers.has_timeline_work(key)
                    && !self.read_workers.has_cold_room_read_work(key))
                .then(|| key.clone())
            })
    }

    pub(super) async fn release_cold_room(&mut self, key: TimelineKey) {
        // All mutable admission lanes belong to this manager. Take the
        // handle before awaiting shutdown, after checking the retained
        // (possibly newer) foreground demand one last time.
        let (actor_generation, boundary, handle) = {
            let retained_demand = self.navigation_projection_rx.as_ref().map(|rx| rx.borrow());
            if retained_demand
                .as_ref()
                .is_some_and(|demand| demand.room.as_ref().is_some_and(|room| room.key == key))
            {
                return;
            }
            let Some(candidate) = self.cold_rooms.candidates.remove(&key) else {
                return;
            };
            let Some((actor_generation, fence, boundary)) = candidate.ready else {
                return;
            };
            let Some(handle) = self.timelines.get(&key) else {
                return;
            };
            if handle.cold_room_activity() != Some(fence.activity)
                || !self
                    .timeline_actor_generations
                    .fence_cold_room(&key, actor_generation)
            {
                self.cold_rooms.candidates.insert(
                    key,
                    Candidate {
                        probed: None,
                        ready: None,
                        ..candidate
                    },
                );
                return;
            }
            let Some(handle) = self.timelines.remove(&key) else {
                return;
            };
            (actor_generation, boundary, handle)
        };
        // Retiring a cold actor leaves the selection claim as it was; only
        // the record of the claim this actor owned goes with it (#2328).
        self.installed_room_selection_claims.remove(&key);
        // Cancel any parked sync delivery immediately, as every other site that
        // drops an actor handle does: the retired actor must not receive a
        // deferred checkpoint or generation advance.
        self.sync_deliveries.clear_key(&key);
        self.read_workers.remove_local_read_correlation(&key);
        if boundary.confirmed.is_some() || boundary.viewed.is_some() {
            let stored = self
                .cold_rooms
                .read_boundaries
                .entry(key.clone())
                .or_default();
            let index = handle.read_position_index();
            let evidence = |id: &str| index.as_deref().and_then(|index| index.evidence(id));
            if let Some(confirmed) = boundary.confirmed
                && confirmed_boundary_accepts(
                    BoundaryWriter::Observed,
                    stored.confirmed.as_deref().map(|id| (id, evidence(id))),
                    (&confirmed, evidence(&confirmed)),
                )
            {
                stored.confirmed = Some(confirmed);
            }
            if boundary.viewed.is_some() {
                stored.viewed = boundary.viewed;
            }
        }
        if let Ok(room_id) = key.room_id().parse() {
            self.release_room_lease(&room_id);
        }
        let actions = self.live_tail_refreshes.forget_inactive(&key);
        let generations = self.timeline_actor_generations.clone();
        let action_tx = self.action_tx.clone();
        let retirement_key = key.clone();
        self.cold_rooms.retiring = Some(RoomRetirement {
            key,
            cleanup: Box::pin(async move {
                generations
                    .invalidate_generation_and_quiesce(&retirement_key, Some(actor_generation))
                    .await;
                if let TimelineKind::Room { room_id } = retirement_key.kind {
                    let _ = action_tx
                        .send(vec![
                            koushi_state::AppAction::CanonicalActivityWindowReleased {
                                room_id: room_id.clone(),
                            },
                            koushi_state::AppAction::SenderDeviceAdvisoriesCleared { room_id },
                        ])
                        .await;
                }
                handle.stop().await;
            }),
        });
        self.apply_live_tail_scheduler_actions(actions).await;
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use matrix_sdk::ruma::room_id;
    use tokio::sync::mpsc;

    use futures_util::{FutureExt, StreamExt};

    use super::super::actor::{
        ThreadSummaryProjectionIngress, TimelineActorCleanupIngress, TimelineActorHandle,
        TimelineActorMessage,
    };
    use super::super::gap_repair::{GlobalResponseCommit, SyncActorDelivery};
    use super::super::outbound_send::TimelineSendEnqueueContext;
    use super::super::test_support::live_tail_test_manager;
    use super::*;

    /// #2398: retiring a cold room must cancel its parked sync delivery, exactly
    /// like every other site that drops an actor handle.
    #[tokio::test]
    async fn retiring_a_cold_room_cancels_its_parked_sync_delivery() {
        let room_id = room_id!("!cold-room-parked-sync:example.invalid");
        let key = TimelineKey::room(
            AccountKey("@alice:example.invalid".to_owned()),
            room_id.as_str(),
        );

        let (tx, mut rx) = mpsc::channel(1);
        tx.try_send(TimelineActorMessage::OwnReadReceiptChanged)
            .expect("prefill capacity-1 mailbox");
        let (cleanup, _cleanup_rx) = TimelineActorCleanupIngress::channel();
        let handle = TimelineActorHandle {
            tx,
            control_tx: None,
            thread_summary_projection: ThreadSummaryProjectionIngress::channel().0,
            position_rx: None,
            task: None,
            auxiliary_tasks: Vec::new(),
            subscription_generation: Some(1),
            enqueue_context: Some(TimelineSendEnqueueContext::CleanupProbe { cleanup }),
        };
        handle.note_cold_room_activity();
        let activity = handle
            .cold_room_activity()
            .expect("cleanup probe reports actor activity");

        let mut manager = live_tail_test_manager(HashMap::from([(key.clone(), handle)]));
        let activation = manager
            .timeline_actor_generations
            .activate_after_quiescence(&key)
            .await;
        manager.cold_rooms.candidates.insert(
            key.clone(),
            Candidate {
                selection: 1,
                probed: None,
                ready: Some((
                    activation.generation,
                    ColdRoomFence {
                        selection: 1,
                        actor_generation: activation.generation,
                        activity,
                    },
                    ColdRoomReadBoundary::default(),
                )),
            },
        );

        manager.deliver_sync_update_to_actor(
            &key,
            SyncActorDelivery::GlobalResponseCommitted(GlobalResponseCommit::new(1, 1)),
        );
        assert!(
            manager.sync_deliveries.has_pending(&key),
            "a full mailbox parks the sync delivery on the supervisor"
        );
        assert_eq!(manager.sync_deliveries.tasks.len(), 1);

        manager.release_cold_room(key.clone()).await;

        assert!(!manager.timelines.contains_key(&key));
        assert!(
            !manager.sync_deliveries.has_pending(&key),
            "cold-room retirement must drop the parked coalesced delivery"
        );
        let cancelled = manager
            .sync_deliveries
            .tasks
            .next()
            .now_or_never()
            .flatten()
            .expect("cold-room retirement must cancel the parked permit waiter immediately");
        manager.handle_sync_delivery_permit(cancelled);
        assert!(manager.sync_deliveries.tasks.is_empty());
        assert!(matches!(
            rx.try_recv(),
            Ok(TimelineActorMessage::OwnReadReceiptChanged)
        ));
        assert!(
            rx.try_recv().is_err(),
            "the retired actor must not receive the deferred delivery"
        );
    }
}
