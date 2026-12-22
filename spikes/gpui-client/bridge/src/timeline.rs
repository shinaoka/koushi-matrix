//! Applies Core timeline events to an item list and reports each change as an
//! operation on a self-measuring virtual list.

use std::{collections::HashMap, ops::Range};

use koushi_protocol::{
    PaginationDirection, PaginationState, TimelineDiff, TimelineEvent, TimelineGeneration,
    TimelineItem, TimelineItemId, TimelineKey, TimelineNavigationSnapshot,
};

/// A change the renderer's list has to mirror, in order.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ListOp {
    Reset(usize),
    /// Replace `old` with `new` unmeasured rows.
    Splice {
        old: Range<usize>,
        new: usize,
    },
    /// Same rows, possibly different heights.
    Remeasure(Range<usize>),
}

pub struct TimelineModel {
    pub key: TimelineKey,
    pub items: Vec<TimelineItem>,
    pub loaded: bool,
    pub back: PaginationState,
    pub forward: PaginationState,
    /// Core's view of the bounded display window, read marker and unread count.
    pub navigation: Option<TimelineNavigationSnapshot>,
    /// A diff did not fit the list: the caller must ask Core for a replay.
    pub needs_replay: bool,
    generation: Option<TimelineGeneration>,
}

impl TimelineModel {
    pub fn new(key: TimelineKey) -> Self {
        Self {
            key,
            items: Vec::new(),
            loaded: false,
            back: PaginationState::Idle,
            forward: PaginationState::Idle,
            navigation: None,
            needs_replay: false,
            generation: None,
        }
    }

    /// Applies an event for this timeline; events for other keys are ignored.
    pub fn apply(&mut self, event: &TimelineEvent) -> Vec<ListOp> {
        match event {
            TimelineEvent::InitialItems {
                key,
                generation,
                items,
                ..
            } if *key == self.key => {
                self.generation = Some(*generation);
                self.needs_replay = false;
                let first = !std::mem::replace(&mut self.loaded, true);
                let old = std::mem::replace(&mut self.items, items.clone());
                if first {
                    vec![ListOp::Reset(self.items.len())]
                } else {
                    reconcile(&old, &self.items)
                }
            }
            TimelineEvent::ItemsUpdated {
                key,
                generation,
                diffs,
                ..
            } if *key == self.key && self.generation == Some(*generation) => {
                let old = self.items.clone();
                self.needs_replay |= !diffs.iter().all(|diff| self.apply_diff(diff));
                reconcile(&old, &self.items)
            }
            TimelineEvent::PaginationStateChanged {
                key,
                direction,
                state,
                ..
            } if *key == self.key => {
                match direction {
                    PaginationDirection::Backward => self.back = state.clone(),
                    PaginationDirection::Forward => self.forward = state.clone(),
                }
                Vec::new()
            }
            TimelineEvent::NavigationUpdated { key, snapshot } if *key == self.key => {
                self.navigation = Some((**snapshot).clone());
                Vec::new()
            }
            TimelineEvent::ResyncRequired { key, .. } if *key == self.key => {
                self.needs_replay = true;
                Vec::new()
            }
            TimelineEvent::DisplayLabelsUpdated { labels } => {
                let mut ops = Vec::new();
                for (index, item) in self.items.iter_mut().enumerate() {
                    let label = labels.iter().find(|label| {
                        Some(&label.user_id) == item.sender.as_ref()
                            && label
                                .room_id
                                .as_deref()
                                .is_none_or(|room| room == self.key.room_id())
                    });
                    if let Some(label) = label
                        && item.sender_label.as_ref() != Some(&label.display_label)
                    {
                        item.sender_label = Some(label.display_label.clone());
                        ops.push(ListOp::Remeasure(index..index + 1));
                    }
                }
                ops
            }
            _ => Vec::new(),
        }
    }

    /// Whether the last row is the newest one in the room.
    pub fn at_live_end(&self) -> bool {
        self.navigation
            .as_ref()
            .and_then(|navigation| navigation.display_window.as_ref())
            .is_none_or(|window| window.reaches_live_end)
    }

    pub fn position(&self, event_id: &str) -> Option<usize> {
        self.items.iter().position(
            |item| matches!(&item.id, TimelineItemId::Event { event_id: id } if id == event_id),
        )
    }

    /// False when the diff does not fit the current list.
    fn apply_diff(&mut self, diff: &TimelineDiff) -> bool {
        let len = self.items.len();
        match diff {
            TimelineDiff::PushFront { item } => self.items.insert(0, item.clone()),
            TimelineDiff::PushBack { item } => self.items.push(item.clone()),
            TimelineDiff::Insert { index, item } if *index <= len => {
                self.items.insert(*index, item.clone());
            }
            TimelineDiff::Set { index, item } if *index < len => self.items[*index] = item.clone(),
            TimelineDiff::Remove { index } if *index < len => {
                self.items.remove(*index);
            }
            TimelineDiff::Insert { .. }
            | TimelineDiff::Set { .. }
            | TimelineDiff::Remove { .. } => {
                return false;
            }
            TimelineDiff::Truncate { length } => self.items.truncate(*length),
            TimelineDiff::Clear => self.items.clear(),
            TimelineDiff::Reset { items } => self.items.clone_from(items),
        }
        true
    }
}

/// The list operations that turn `old` into `new` while keeping every row that
/// is in both. Core moves its bounded window by removing and inserting rows that
/// stay, so replaying its diffs on the list would lose the row being read.
fn reconcile(old: &[TimelineItem], new: &[TimelineItem]) -> Vec<ListOp> {
    let positions: HashMap<&TimelineItemId, usize> = new
        .iter()
        .enumerate()
        .map(|(ix, item)| (&item.id, ix))
        .collect();
    let common: Vec<(usize, usize)> = old
        .iter()
        .enumerate()
        .filter_map(|(ix, item)| positions.get(&item.id).map(|new_ix| (ix, *new_ix)))
        .collect();
    let kept = longest_increasing(&common);
    let mut ops = Vec::new();
    // From the back, so that indices of earlier rows stay valid.
    let (mut old_end, mut new_end) = (old.len(), new.len());
    let starts = kept
        .iter()
        .rev()
        .map(|&(o, n)| (o + 1, n + 1))
        .chain([(0, 0)]);
    for (old_start, new_start) in starts {
        if old_start != old_end || new_start != new_end {
            ops.push(ListOp::Splice {
                old: old_start..old_end,
                new: new_end - new_start,
            });
        }
        (old_end, new_end) = (old_start.saturating_sub(1), new_start.saturating_sub(1));
    }
    ops.extend(
        kept.iter()
            .filter(|&&(o, n)| old[o] != new[n])
            .map(|&(_, n)| ListOp::Remeasure(n..n + 1)),
    );
    ops
}

/// The longest subsequence of `pairs` (ascending in the first element) that is
/// also strictly ascending in the second.
fn longest_increasing(pairs: &[(usize, usize)]) -> Vec<(usize, usize)> {
    // `tails[k]` ends the best run of length k + 1 seen so far.
    let mut tails: Vec<usize> = Vec::new();
    let mut previous = vec![None; pairs.len()];
    for (ix, &(_, value)) in pairs.iter().enumerate() {
        let at = tails.partition_point(|&tail| pairs[tail].1 < value);
        previous[ix] = at.checked_sub(1).map(|at| tails[at]);
        if at == tails.len() {
            tails.push(ix);
        } else {
            tails[at] = ix;
        }
    }
    let mut run = Vec::with_capacity(tails.len());
    let mut next = tails.last().copied();
    while let Some(ix) = next {
        run.push(pairs[ix]);
        next = previous[ix];
    }
    run.reverse();
    run
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(ids: &[u32]) -> Vec<TimelineItem> {
        ids.iter()
            .map(|id| {
                serde_json::from_value(serde_json::json!({
                    "id": TimelineItemId::Event { event_id: format!("$event-{id}") },
                    "sender": null, "body": null, "timestamp_ms": null, "in_reply_to_event_id": null,
                }))
                .unwrap()
            })
            .collect()
    }

    /// Replays the operations on a list of row identities, as a virtual list
    /// that keeps measured rows would.
    fn check(old: &[u32], new: &[u32]) -> usize {
        let mut list: Vec<Option<u32>> = old.iter().copied().map(Some).collect();
        for op in reconcile(&rows(old), &rows(new)) {
            match op {
                ListOp::Splice { old, new } => {
                    list.splice(old, std::iter::repeat_n(None, new));
                }
                ListOp::Reset(_) | ListOp::Remeasure(_) => panic!("unexpected {op:?}"),
            }
        }
        assert_eq!(list.len(), new.len(), "{old:?} -> {new:?}");
        for (row, id) in list.iter().zip(new) {
            assert!(
                row.is_none_or(|row| row == *id),
                "{old:?} -> {new:?}: {list:?}"
            );
        }
        list.iter().flatten().count()
    }

    #[test]
    fn rows_present_before_and_after_are_kept() {
        assert_eq!(check(&[], &[1, 2]), 0);
        assert_eq!(check(&[1, 2], &[]), 0);
        assert_eq!(check(&[1, 2, 3], &[1, 2, 3, 4]), 3);
        // A window that slides back behind a day divider that keeps its place.
        assert_eq!(check(&[0, 5, 6, 7, 8], &[0, 3, 4, 5, 6]), 3);
        assert_eq!(check(&[1, 2, 3, 4], &[1, 9, 3, 8, 4]), 3);
        // A moved row cannot be kept, the others can.
        assert_eq!(check(&[1, 2, 3, 4], &[4, 1, 2, 3]), 3);
    }

    #[test]
    fn a_changed_row_is_measured_again() {
        let old = rows(&[1, 2]);
        let mut new = old.clone();
        new[1].is_edited = true;
        assert_eq!(reconcile(&old, &new), [ListOp::Remeasure(1..2)]);
    }
}
