//! The Room actor's incremental canonical Activity window (#2795).
//!
//! The runtime keeps only the newest [`CANONICAL_ACTIVITY_WINDOW_MAX_ROWS`]
//! Activity rows of a room, so it cannot say which older row takes the place of
//! one that leaves. This index can: it orders every eligible row of the retained
//! timeline by identity and timestamp, and holds the published rows themselves.
//! It is fed the replaced and added rows of each committed batch
//! (`BatchDelta`), and answers with the difference between two published
//! windows. A row the batch does not name is never looked at, except the one
//! promoted from the reserve into the window.
//!
//! The reserve holds identities only. A preview is formatted when its row
//! enters the window or changes inside it.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, HashMap};

use koushi_protocol::event::{TimelineItem, TimelineItemId};
use koushi_protocol::ids::{TimelineKey, TimelineKind};
use koushi_state::{ActivityRow, AppAction};

use super::item_projection::{is_attention_eligible_event, timeline_item_event_id};
use super::navigation::activity_row_from_timeline_item_cached;
use super::preview_projection::PreviewProjectionCache;

/// Activity rows, and separately hidden event ids, published per room.
pub(crate) const CANONICAL_ACTIVITY_WINDOW_MAX_ROWS: usize = 120;

/// Newest first, then by event id: the order of the runtime's window.
type RowKey = (Reverse<u64>, String);

/// The newest `CANONICAL_ACTIVITY_WINDOW_MAX_ROWS` keys and the rest, in order.
/// Every key in `window` sorts before every key in `reserve`.
#[derive(Default)]
struct RankedKeys {
    window: BTreeSet<RowKey>,
    reserve: BTreeSet<RowKey>,
}

impl RankedKeys {
    /// `moved` collects the ids whose membership of the window may differ from
    /// what it was before the batch.
    fn insert(&mut self, key: RowKey, moved: &mut BTreeSet<String>) {
        if self.reserve.first().is_some_and(|first| *first < key) {
            self.reserve.insert(key);
            return;
        }
        moved.insert(key.1.clone());
        self.window.insert(key);
        if self.window.len() > CANONICAL_ACTIVITY_WINDOW_MAX_ROWS
            && let Some(last) = self.window.pop_last()
        {
            moved.insert(last.1.clone());
            self.reserve.insert(last);
        }
    }

    fn remove(&mut self, key: &RowKey, moved: &mut BTreeSet<String>) {
        if self.window.remove(key) {
            moved.insert(key.1.clone());
        } else {
            self.reserve.remove(key);
        }
    }

    /// Fill the places that removals left, newest reserve rows first.
    fn promote(&mut self, moved: &mut BTreeSet<String>) {
        while self.window.len() < CANONICAL_ACTIVITY_WINDOW_MAX_ROWS
            && let Some(next) = self.reserve.pop_first()
        {
            moved.insert(next.1.clone());
            self.window.insert(next);
        }
    }
}

/// What the index recorded about one retained event.
struct Entry {
    timestamp_ms: u64,
    eligible: bool,
    hidden: bool,
    redacted: bool,
}

impl Entry {
    fn key(&self, event_id: &str) -> RowKey {
        (Reverse(self.timestamp_ms), event_id.to_owned())
    }
}

/// The difference between two published windows of one room.
#[derive(Debug, Default, Eq, PartialEq)]
pub(super) struct CanonicalActivityDelta {
    /// Rows that entered the window or changed inside it.
    pub(super) rows: Vec<ActivityRow>,
    pub(super) removed_event_ids: Vec<String>,
    pub(super) redacted_event_ids: Vec<String>,
    pub(super) hidden_event_ids: Vec<String>,
    pub(super) unhidden_event_ids: Vec<String>,
}

impl CanonicalActivityDelta {
    fn is_empty(&self) -> bool {
        self.rows.is_empty()
            && self.removed_event_ids.is_empty()
            && self.redacted_event_ids.is_empty()
            && self.hidden_event_ids.is_empty()
            && self.unhidden_event_ids.is_empty()
    }
}

/// Work the index did, for the tests that hold it to the size of a batch.
#[cfg(test)]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) struct ActivityIndexWork {
    /// Timeline rows read: the ones the batch names, and promoted ones.
    pub(super) rows_visited: usize,
    /// Rows sent to the runtime.
    pub(super) rows_emitted: usize,
}

pub(super) struct CanonicalActivityIndex {
    room_id: String,
    entries: HashMap<String, Entry>,
    eligible: RankedKeys,
    hidden: RankedKeys,
    redacted: BTreeSet<RowKey>,
    /// The rows and hidden ids the runtime holds for this room.
    published_rows: BTreeMap<String, ActivityRow>,
    published_hidden: BTreeSet<String>,
    #[cfg(test)]
    work: ActivityIndexWork,
}

impl CanonicalActivityIndex {
    /// Index a whole window: initial load, a visibility-policy change, or
    /// recovery. `None` for a timeline that does not feed Activity.
    pub(super) fn from_items(
        key: &TimelineKey,
        items: &[TimelineItem],
        cache: &mut PreviewProjectionCache,
    ) -> Option<Self> {
        let TimelineKind::Room { room_id } = &key.kind else {
            return None;
        };
        let mut index = Self {
            room_id: room_id.clone(),
            entries: HashMap::with_capacity(items.len()),
            eligible: RankedKeys::default(),
            hidden: RankedKeys::default(),
            redacted: BTreeSet::new(),
            published_rows: BTreeMap::new(),
            published_hidden: BTreeSet::new(),
            #[cfg(test)]
            work: ActivityIndexWork::default(),
        };
        index.apply_batch([], items, items, &HashMap::new(), cache);
        Some(index)
    }

    /// Follow one committed batch. `items` and `ranks` are the timeline as it
    /// stands after the batch; they are read only for a promoted row.
    pub(super) fn apply_batch<'a>(
        &mut self,
        replaced: impl IntoIterator<Item = &'a TimelineItem>,
        added: impl IntoIterator<Item = &'a TimelineItem>,
        items: &'a [TimelineItem],
        ranks: &HashMap<String, u64>,
        cache: &mut PreviewProjectionCache,
    ) -> CanonicalActivityDelta {
        let mut delta = CanonicalActivityDelta::default();
        let mut moved = BTreeSet::new();
        let mut moved_hidden = BTreeSet::new();
        let mut redacted_before = BTreeSet::new();
        for item in replaced {
            let Some(event_id) = timeline_item_event_id(item) else {
                continue;
            };
            self.note_visit();
            if self.forget(event_id, &mut moved, &mut moved_hidden) {
                redacted_before.insert(event_id.to_owned());
            }
        }
        let mut brought = HashMap::new();
        for item in added {
            let TimelineItemId::Event { event_id } = &item.id else {
                continue;
            };
            self.note_visit();
            // The last row of a duplicate identity owns it.
            self.forget(event_id, &mut moved, &mut moved_hidden);
            let entry = Entry {
                timestamp_ms: item.timestamp_ms.unwrap_or(0),
                eligible: is_attention_eligible_event(item),
                hidden: item.is_hidden,
                redacted: item.is_redacted,
            };
            let key = entry.key(event_id);
            if entry.redacted {
                self.redacted.insert(key.clone());
                if !redacted_before.contains(event_id) {
                    delta.redacted_event_ids.push(event_id.clone());
                }
            }
            if entry.hidden {
                self.hidden.insert(key.clone(), &mut moved_hidden);
            }
            if entry.eligible {
                self.eligible.insert(key, &mut moved);
            }
            self.entries.insert(event_id.clone(), entry);
            brought.insert(event_id.as_str(), item);
        }

        self.settle_rows(moved, &brought, items, ranks, cache, &mut delta);
        self.hidden.promote(&mut moved_hidden);
        for event_id in moved_hidden {
            let hidden = self
                .entries
                .get(&event_id)
                .is_some_and(|entry| self.hidden.window.contains(&entry.key(&event_id)));
            if hidden && self.published_hidden.insert(event_id.clone()) {
                delta.hidden_event_ids.push(event_id);
            } else if !hidden && self.published_hidden.remove(&event_id) {
                delta.unhidden_event_ids.push(event_id);
            }
        }
        #[cfg(test)]
        {
            self.work.rows_emitted += delta.rows.len();
        }
        delta
    }

    /// Drop what the index knows about an event; whether it was redacted.
    fn forget(
        &mut self,
        event_id: &str,
        moved: &mut BTreeSet<String>,
        moved_hidden: &mut BTreeSet<String>,
    ) -> bool {
        let Some(entry) = self.entries.remove(event_id) else {
            return false;
        };
        let key = entry.key(event_id);
        if entry.eligible {
            self.eligible.remove(&key, moved);
        }
        if entry.hidden {
            self.hidden.remove(&key, moved_hidden);
        }
        entry.redacted && self.redacted.remove(&key)
    }

    /// Compare the rows that moved with the published ones, and fill the window
    /// from the reserve.
    fn settle_rows<'a>(
        &mut self,
        mut moved: BTreeSet<String>,
        brought: &HashMap<&str, &'a TimelineItem>,
        items: &'a [TimelineItem],
        ranks: &HashMap<String, u64>,
        cache: &mut PreviewProjectionCache,
        delta: &mut CanonicalActivityDelta,
    ) {
        self.eligible.promote(&mut moved);
        while let Some(event_id) = moved.pop_first() {
            let key = self
                .entries
                .get(&event_id)
                .filter(|entry| entry.eligible)
                .map(|entry| entry.key(&event_id))
                .filter(|key| self.eligible.window.contains(key));
            let Some(key) = key else {
                if self.published_rows.remove(&event_id).is_some() {
                    delta.removed_event_ids.push(event_id);
                }
                continue;
            };
            let item = match brought.get(event_id.as_str()) {
                Some(item) => Some(*item),
                // A row of the published window that no diff names is unchanged.
                None if self.published_rows.contains_key(&event_id) => continue,
                None => {
                    self.note_visit();
                    retained_item(&event_id, items, ranks)
                }
            };
            let row = item.and_then(|item| {
                activity_row_from_timeline_item_cached(&self.room_id, item, cache)
            });
            let Some(row) = row else {
                // Eligible by its content, but without a preview after all: the
                // next row takes the place.
                if let Some(entry) = self.entries.get_mut(&event_id) {
                    entry.eligible = false;
                }
                self.eligible.remove(&key, &mut moved);
                self.eligible.promote(&mut moved);
                continue;
            };
            if self.published_rows.get(&event_id) != Some(&row) {
                self.published_rows.insert(event_id, row.clone());
                delta.rows.push(row);
            }
        }
    }

    /// The action that brings the runtime from the last published window to this
    /// one; `None` when nothing it shows changed.
    pub(super) fn change_action(&self, delta: CanonicalActivityDelta) -> Option<AppAction> {
        (!delta.is_empty()).then(|| AppAction::CanonicalActivityWindowChanged {
            room_id: self.room_id.clone(),
            rows: delta.rows,
            removed_event_ids: delta.removed_event_ids,
            redacted_event_ids: delta.redacted_event_ids,
            hidden_event_ids: delta.hidden_event_ids,
            unhidden_event_ids: delta.unhidden_event_ids,
        })
    }

    /// The whole published window, for a runtime that may not hold it. No
    /// timeline row is read.
    pub(super) fn window_action(&self) -> AppAction {
        AppAction::CanonicalActivityWindowReconciled {
            room_id: self.room_id.clone(),
            rows: self.published_rows.values().cloned().collect(),
            // Oldest first: the runtime retires the oldest tombstones first.
            redacted_event_ids: self
                .redacted
                .iter()
                .rev()
                .map(|(_, event_id)| event_id.clone())
                .collect(),
            hidden_event_ids: self.published_hidden.iter().cloned().collect(),
        }
    }

    fn note_visit(&mut self) {
        #[cfg(test)]
        {
            self.work.rows_visited += 1;
        }
    }

    #[cfg(test)]
    pub(super) fn take_work(&mut self) -> ActivityIndexWork {
        std::mem::take(&mut self.work)
    }
}

/// The retained row of an event, through the committed rank map. The scan only
/// covers a rank that no longer names the event.
fn retained_item<'a>(
    event_id: &str,
    items: &'a [TimelineItem],
    ranks: &HashMap<String, u64>,
) -> Option<&'a TimelineItem> {
    ranks
        .get(event_id)
        .and_then(|rank| usize::try_from(*rank).ok())
        .and_then(|rank| items.get(rank))
        .filter(|item| timeline_item_event_id(item) == Some(event_id))
        .or_else(|| {
            items
                .iter()
                .rfind(|item| timeline_item_event_id(item) == Some(event_id))
        })
}

#[cfg(test)]
mod tests;
