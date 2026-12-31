//! Cheap per-account joined-room latest-event facts for sampled consumers.
//!
//! The MCP `wait_for_events` feed only needs each joined room's latest-event
//! facts, not the whole account state. Core owns that projection here so a
//! tick can read it without cloning `AppState` or rescanning an unchanged room
//! collection.
//!
//! Each immutable snapshot carries an account-lifetime `view_id` and a
//! monotonic `revision`. Partial room updates reuse the shared fact storage
//! and change tracking (`SharedMap`), so a consumer can ask which present rooms
//! changed since the snapshot it last sampled. A replacement runtime gets a new
//! `view_id`, so a coincidentally equal state generation or revision cannot be
//! mistaken for an unchanged view.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use koushi_protocol::state_update::StateDelta;
use koushi_state::{RoomSummary, SharedMap, SharedVec};
use tokio::sync::watch;

static NEXT_VIEW_ID: AtomicU64 = AtomicU64::new(1);

/// Facts the sampled room feed needs for one joined room.
#[derive(Clone, Eq, PartialEq)]
pub struct RoomEventFacts {
    pub room_id: String,
    pub display_label: String,
    pub event_id: Option<String>,
    pub sender_id: Option<String>,
    pub sender_label: Option<String>,
    pub unread_count: u64,
    pub highlight_count: u64,
    pub recency_stamp: Option<u64>,
}

impl RoomEventFacts {
    /// Project one room summary into the small fact set the sampled feed reads.
    pub fn from_summary(room: &RoomSummary) -> Self {
        #[cfg(any(test, feature = "test-hooks"))]
        counters::record_room_fact_visit();
        let latest = room.latest_event.as_ref();
        Self {
            room_id: room.room_id.clone(),
            display_label: room.display_label.clone(),
            event_id: latest.map(|latest| latest.event_id.clone()),
            sender_id: latest.and_then(|latest| latest.sender_id.clone()),
            sender_label: latest.and_then(|latest| latest.sender_label.clone()),
            unread_count: room.unread_count,
            highlight_count: room.highlight_count,
            recency_stamp: room.recency_stamp,
        }
    }
}

impl fmt::Debug for RoomEventFacts {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RoomEventFacts")
            .field("room_id", &"RoomId(..)")
            .field("display_label", &"DisplayLabel(..)")
            .field("event_id", &self.event_id.as_ref().map(|_| "EventId(..)"))
            .field("sender_id", &self.sender_id.as_ref().map(|_| "UserId(..)"))
            .field(
                "sender_label",
                &self.sender_label.as_ref().map(|_| "SenderLabel(..)"),
            )
            .field("unread_count", &self.unread_count)
            .field("highlight_count", &self.highlight_count)
            .field("has_recency_stamp", &self.recency_stamp.is_some())
            .finish()
    }
}

/// One immutable, cheap-to-read snapshot of joined-room latest-event facts.
pub struct RoomEventViewSnapshot {
    view_id: u64,
    revision: u64,
    order: Arc<Vec<String>>,
    order_index: Arc<HashMap<String, usize>>,
    facts: SharedMap<String, Arc<RoomEventFacts>>,
}

impl fmt::Debug for RoomEventViewSnapshot {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RoomEventViewSnapshot")
            .field("view_id", &self.view_id)
            .field("revision", &self.revision)
            .field("rooms", &self.order.len())
            .finish()
    }
}

impl RoomEventViewSnapshot {
    pub fn view_id(&self) -> u64 {
        self.view_id
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Every current joined room's facts, in room-list order.
    pub fn all_room_facts(&self) -> Vec<Arc<RoomEventFacts>> {
        self.order
            .iter()
            .filter_map(|room_id| self.facts.get(room_id).cloned())
            .collect()
    }

    /// Present rooms whose facts differ from `previous`, in current room-list
    /// order. A different `view_id` (a replacement runtime) means the whole
    /// current view is new to the caller.
    pub fn changed_room_facts_since(
        &self,
        previous: &RoomEventViewSnapshot,
    ) -> Vec<Arc<RoomEventFacts>> {
        if self.view_id != previous.view_id {
            return self.all_room_facts();
        }
        let Some(keys) = self.facts.changed_keys(&previous.facts) else {
            return self.changed_room_facts_by_comparison(previous);
        };
        let mut changed = keys
            .into_iter()
            .filter_map(|room_id| {
                let facts = self.facts.get(&room_id)?;
                let index = self.order_index.get(&room_id).copied()?;
                Some((index, Arc::clone(facts)))
            })
            .collect::<Vec<_>>();
        changed.sort_by_key(|(index, _)| *index);
        changed.into_iter().map(|(_, facts)| facts).collect()
    }

    fn changed_room_facts_by_comparison(
        &self,
        previous: &RoomEventViewSnapshot,
    ) -> Vec<Arc<RoomEventFacts>> {
        self.order
            .iter()
            .filter_map(|room_id| {
                let current = self.facts.get(room_id)?;
                (previous.facts.get(room_id) != Some(current)).then(|| Arc::clone(current))
            })
            .collect()
    }
}

/// Mutable owner of the current snapshot and its watch publisher.
pub(crate) struct RoomEventViewState {
    tx: watch::Sender<Arc<RoomEventViewSnapshot>>,
    snapshot: Arc<RoomEventViewSnapshot>,
}

impl RoomEventViewState {
    pub(crate) fn from_rooms(rooms: &SharedVec<RoomSummary>) -> Self {
        let view_id = NEXT_VIEW_ID.fetch_add(1, Ordering::Relaxed);
        let snapshot = Arc::new(build_snapshot(view_id, 0, rooms.iter(), None));
        let (tx, _) = watch::channel(Arc::clone(&snapshot));
        Self { tx, snapshot }
    }

    pub(crate) fn subscribe(&self) -> watch::Receiver<Arc<RoomEventViewSnapshot>> {
        self.tx.subscribe()
    }

    /// Fold a published state delta's room changes into the view.
    pub(crate) fn apply_delta(&mut self, delta: &StateDelta, state_rooms: &SharedVec<RoomSummary>) {
        if let Some(rooms) = &delta.changed.rooms {
            self.rebuild_from_rooms(rooms);
        } else if let Some(changes) = &delta.changed.rooms_by_id {
            self.apply_room_changes(changes, state_rooms);
        }
    }

    fn rebuild_from_rooms(&mut self, rooms: &[RoomSummary]) {
        if rooms.is_empty() {
            self.publish_empty();
            return;
        }
        let next = build_snapshot(
            self.snapshot.view_id,
            self.snapshot.revision + 1,
            rooms.iter(),
            Some(&self.snapshot),
        );
        self.publish_if_changed(next);
    }

    fn rebuild_from_shared_rooms(&mut self, rooms: &SharedVec<RoomSummary>) {
        if rooms.is_empty() {
            self.publish_empty();
            return;
        }
        let next = build_snapshot(
            self.snapshot.view_id,
            self.snapshot.revision + 1,
            rooms.iter(),
            Some(&self.snapshot),
        );
        self.publish_if_changed(next);
    }

    fn publish_empty(&mut self) {
        if self.snapshot.order.is_empty() && self.snapshot.facts.is_empty() {
            return;
        }
        self.publish(RoomEventViewSnapshot {
            view_id: self.snapshot.view_id,
            revision: self.snapshot.revision + 1,
            order: Arc::new(Vec::new()),
            order_index: Arc::new(HashMap::new()),
            facts: SharedMap::new(BTreeMap::new()),
        });
    }

    fn publish_if_changed(&mut self, next: RoomEventViewSnapshot) {
        if next.order == self.snapshot.order && next.facts == self.snapshot.facts {
            return;
        }
        self.publish(next);
    }

    fn publish(&mut self, next: RoomEventViewSnapshot) {
        let next = Arc::new(next);
        self.snapshot = Arc::clone(&next);
        let _ = self.tx.send_replace(next);
    }

    fn apply_room_changes(
        &mut self,
        changes: &BTreeMap<String, Option<RoomSummary>>,
        state_rooms: &SharedVec<RoomSummary>,
    ) {
        // `rooms_by_id` carries updates and removals when order is stable. An
        // unexpected addition (or duplicate/inconsistent order) falls back to a
        // full rebuild from the state's room list.
        if changes.iter().any(|(room_id, replacement)| {
            replacement.is_some() && !self.snapshot.order_index.contains_key(room_id)
        }) {
            self.rebuild_from_shared_rooms(state_rooms);
            return;
        }

        let mut facts = self.snapshot.facts.clone();
        let mut facts_changed = false;
        let mut removed_ids = Vec::new();
        for (room_id, replacement) in changes {
            match replacement {
                Some(room) => {
                    let next = RoomEventFacts::from_summary(room);
                    if self
                        .snapshot
                        .facts
                        .get(room_id)
                        .is_none_or(|current| current.as_ref() != &next)
                    {
                        facts.insert(room_id.clone(), Arc::new(next));
                        facts_changed = true;
                    }
                }
                None => {
                    if self.snapshot.order_index.contains_key(room_id) {
                        removed_ids.push(room_id.clone());
                    }
                }
            }
        }

        if removed_ids.is_empty() {
            if !facts_changed {
                return;
            }
            self.publish(RoomEventViewSnapshot {
                view_id: self.snapshot.view_id,
                revision: self.snapshot.revision + 1,
                order: Arc::clone(&self.snapshot.order),
                order_index: Arc::clone(&self.snapshot.order_index),
                facts,
            });
            return;
        }

        let removed: HashSet<&str> = removed_ids.iter().map(String::as_str).collect();
        let order: Vec<String> = self
            .snapshot
            .order
            .iter()
            .filter(|room_id| !removed.contains(room_id.as_str()))
            .cloned()
            .collect();
        if order.is_empty() {
            self.publish_empty();
            return;
        }
        for room_id in &removed_ids {
            if facts.remove(room_id).is_some() {
                facts_changed = true;
            }
        }
        if !facts_changed {
            return;
        }
        let order_index = index_for_order(&order);
        self.publish(RoomEventViewSnapshot {
            view_id: self.snapshot.view_id,
            revision: self.snapshot.revision + 1,
            order: Arc::new(order),
            order_index: Arc::new(order_index),
            facts,
        });
    }
}

fn build_snapshot<'a>(
    view_id: u64,
    revision: u64,
    rooms: impl Iterator<Item = &'a RoomSummary>,
    previous: Option<&RoomEventViewSnapshot>,
) -> RoomEventViewSnapshot {
    let mut order = Vec::new();
    let mut facts = BTreeMap::new();
    for room in rooms {
        order.push(room.room_id.clone());
        let next = RoomEventFacts::from_summary(room);
        let shared = previous
            .and_then(|previous| previous.facts.get(&room.room_id))
            .filter(|current| current.as_ref() == &next)
            .map(Arc::clone)
            .unwrap_or_else(|| Arc::new(next));
        facts.insert(room.room_id.clone(), shared);
    }
    let order_index = index_for_order(&order);
    RoomEventViewSnapshot {
        view_id,
        revision,
        order: Arc::new(order),
        order_index: Arc::new(order_index),
        facts: SharedMap::new(facts),
    }
}

fn index_for_order(order: &[String]) -> HashMap<String, usize> {
    order
        .iter()
        .enumerate()
        .map(|(index, room_id)| (room_id.clone(), index))
        .collect()
}

/// Test-only work counters for the room-event view path.
#[cfg(any(test, feature = "test-hooks"))]
pub mod counters {
    use std::cell::Cell;

    thread_local! {
        static WHOLE_STATE_SNAPSHOT_CLONES: Cell<u64> = const { Cell::new(0) };
        static ROOM_FACT_VISITS: Cell<u64> = const { Cell::new(0) };
    }

    pub fn reset() {
        WHOLE_STATE_SNAPSHOT_CLONES.with(|value| value.set(0));
        ROOM_FACT_VISITS.with(|value| value.set(0));
    }

    pub fn record_whole_state_snapshot_clone() {
        WHOLE_STATE_SNAPSHOT_CLONES.with(|value| value.set(value.get() + 1));
    }

    pub fn whole_state_snapshot_clones() -> u64 {
        WHOLE_STATE_SNAPSHOT_CLONES.with(Cell::get)
    }

    pub fn record_room_fact_visit() {
        ROOM_FACT_VISITS.with(|value| value.set(value.get() + 1));
    }

    pub fn room_fact_visits() -> u64 {
        ROOM_FACT_VISITS.with(Cell::get)
    }
}
