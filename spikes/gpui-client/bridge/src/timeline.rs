//! Applies Core timeline events to an item list and reports each change as an
//! operation on a self-measuring virtual list.

use std::{borrow::Borrow, collections::HashMap, ops::Range};

use koushi_protocol::{
    PaginationDirection, PaginationState, RequestId, TimelineDiff, TimelineEvent,
    TimelineGapPosition, TimelineGeneration, TimelineItem, TimelineItemId, TimelineKey,
    TimelineNavigationSnapshot,
    view::{ReceiptSourceRef, TimelineViewSource},
};
use koushi_state::MediaTransferProgress;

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
    /// Where Core says history is missing, as the index of the row below it.
    pub gaps: Vec<TimelineGapPosition>,
    /// How far each pending media message has been uploaded, by transaction.
    pub upload_progress: HashMap<String, MediaTransferProgress>,
    event_positions: HashMap<String, usize>,
    generation: Option<TimelineGeneration>,
    /// The projection Core names a reader list by. A replay may leave it out,
    /// so the last one stays.
    projection: Option<RequestId>,
    gap_generation: u64,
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
            gaps: Vec::new(),
            upload_progress: HashMap::new(),
            event_positions: HashMap::new(),
            generation: None,
            projection: None,
            gap_generation: 0,
        }
    }

    fn index_events(&mut self) {
        self.event_positions.clear();
        for (index, item) in self.items.iter().enumerate() {
            if let TimelineItemId::Event { event_id } = &item.id {
                self.event_positions
                    .entry(event_id.clone())
                    .or_insert(index);
            }
        }
    }

    pub fn event_item(&self, event_id: &str) -> Option<&TimelineItem> {
        self.event_positions
            .get(event_id)
            .and_then(|&ix| self.items.get(ix))
    }

    /// Whether `event` targets this timeline or is a global timeline update.
    /// Used by the renderer to skip list/report/player work for unrelated keys.
    pub fn applies_to(&self, event: &TimelineEvent) -> bool {
        match event {
            TimelineEvent::InitialItems { key, .. }
            | TimelineEvent::ItemsUpdated { key, .. }
            | TimelineEvent::PaginationStateChanged { key, .. }
            | TimelineEvent::NavigationUpdated { key, .. }
            | TimelineEvent::GapPositionsUpdated { key, .. }
            | TimelineEvent::SendCompleted { key, .. }
            | TimelineEvent::MediaUploadProgress { key, .. }
            | TimelineEvent::ResyncRequired { key, .. } => *key == self.key,
            TimelineEvent::DisplayLabelsUpdated { .. }
            | TimelineEvent::DisplayPolicyUpdated { .. } => true,
            TimelineEvent::GapRepairReleased { .. }
            | TimelineEvent::FocusedLiveTailReached { .. }
            | TimelineEvent::MediaSendQueued { .. }
            | TimelineEvent::SubmissionAccepted { .. }
            | TimelineEvent::SubmissionRejected { .. }
            | TimelineEvent::MessageForwarded { .. }
            | TimelineEvent::MessageSourceLoaded { .. }
            | TimelineEvent::MediaDownloadProgress { .. }
            | TimelineEvent::MediaDownloadCompleted { .. }
            | TimelineEvent::MediaDownloadFailed { .. }
            | TimelineEvent::PollStarted { .. }
            | TimelineEvent::PollVoteCast { .. }
            | TimelineEvent::PollEnded { .. } => false,
        }
    }

    /// What Core needs to list who has read up to `event_id`; `None` until the
    /// timeline has delivered its projection.
    pub fn receipt_source(&self, event_id: &str) -> Option<ReceiptSourceRef> {
        Some(ReceiptSourceRef {
            timeline: TimelineViewSource {
                key: self.key.clone(),
                projection_request_id: self.projection?,
                generation: self.generation?,
            },
            event_id: event_id.to_owned(),
        })
    }

    /// Applies an event for this timeline; events for other keys are ignored.
    pub fn apply(&mut self, event: &TimelineEvent) -> Vec<ListOp> {
        match event {
            TimelineEvent::InitialItems {
                key,
                request_id,
                generation,
                items,
                ..
            } if *key == self.key => {
                self.generation = Some(*generation);
                self.projection = request_id.or(self.projection);
                self.needs_replay = false;
                // Positions index the rows of the list that is replaced here.
                self.gaps.clear();
                self.gap_generation = 0;
                let first = !std::mem::replace(&mut self.loaded, true);
                let old = std::mem::replace(&mut self.items, items.clone());
                self.index_events();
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
                let mut before = RowsBefore::new(self.items.len());
                self.needs_replay |= !diffs
                    .iter()
                    .all(|diff| apply_diff(&mut self.items, diff, &mut before));
                self.index_events();
                reconcile(&before.rows(&self.items), &self.items)
            }
            TimelineEvent::PaginationStateChanged {
                key,
                direction,
                state,
                ..
            } if *key == self.key => {
                match direction {
                    PaginationDirection::Backward => self.back = *state,
                    PaginationDirection::Forward => self.forward = *state,
                }
                Vec::new()
            }
            TimelineEvent::NavigationUpdated { key, snapshot } if *key == self.key => {
                self.navigation = Some((**snapshot).clone());
                Vec::new()
            }
            TimelineEvent::GapPositionsUpdated {
                key,
                generation,
                positions,
                ..
            } if *key == self.key && *generation >= self.gap_generation => {
                self.gap_generation = *generation;
                // A gap is drawn inside the row below it, so that row's height
                // changes when a gap comes or goes.
                let rows = |gaps: &[TimelineGapPosition]| -> Vec<usize> {
                    gaps.iter().map(|gap| gap.before_item_index).collect()
                };
                let (old, new) = (rows(&self.gaps), rows(positions));
                self.gaps.clone_from(positions);
                let last = self.items.len().saturating_sub(1);
                let mut changed: Vec<usize> = old
                    .iter()
                    .filter(|ix| !new.contains(ix))
                    .chain(new.iter().filter(|ix| !old.contains(ix)))
                    .map(|ix| (*ix).min(last))
                    .collect();
                changed.sort_unstable();
                changed.dedup();
                changed
                    .into_iter()
                    .filter(|ix| *ix < self.items.len())
                    .map(|ix| ListOp::Remeasure(ix..ix + 1))
                    .collect()
            }
            TimelineEvent::MediaUploadProgress {
                key,
                transaction_id,
                progress,
                ..
            } if *key == self.key => {
                let first = self
                    .upload_progress
                    .insert(transaction_id.clone(), *progress)
                    .is_none();
                // The progress line appears with the first report.
                self.remeasure_transaction(transaction_id, first)
            }
            TimelineEvent::SendCompleted {
                key,
                transaction_id,
                ..
            } if *key == self.key => {
                let had = self.upload_progress.remove(transaction_id).is_some();
                self.remeasure_transaction(transaction_id, had)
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

    fn remeasure_transaction(&self, transaction_id: &str, needed: bool) -> Vec<ListOp> {
        let row = needed
            .then(|| {
                self.items.iter().position(|item| {
                    matches!(&item.id, TimelineItemId::Transaction { transaction_id: id }
                        if id == transaction_id)
                })
            })
            .flatten();
        row.map(|ix| ListOp::Remeasure(ix..ix + 1))
            .into_iter()
            .collect()
    }

    pub fn position(&self, event_id: &str) -> Option<usize> {
        self.items.iter().position(
            |item| matches!(&item.id, TimelineItemId::Event { event_id: id } if id == event_id),
        )
    }
}

/// The rows as they were before a batch, without copying them (#2701): where
/// each current row came from, and the rows the batch took out.
struct RowsBefore {
    /// Parallel to the current rows; `None` for a row the batch brought.
    origins: Vec<Option<usize>>,
    taken: Vec<(usize, TimelineItem)>,
}

impl RowsBefore {
    fn new(len: usize) -> Self {
        Self {
            origins: (0..len).map(Some).collect(),
            taken: Vec::new(),
        }
    }

    fn take(&mut self, origin: Option<usize>, item: TimelineItem) {
        self.taken.extend(origin.map(|origin| (origin, item)));
    }

    /// The previous rows in their order. `current` is the list after the batch.
    fn rows<'a>(&'a self, current: &'a [TimelineItem]) -> Vec<&'a TimelineItem> {
        let mut rows: Vec<(usize, &TimelineItem)> = self
            .origins
            .iter()
            .zip(current)
            .filter_map(|(origin, item)| Some(((*origin)?, item)))
            .chain(self.taken.iter().map(|(origin, item)| (*origin, item)))
            .collect();
        rows.sort_unstable_by_key(|(origin, _)| *origin);
        rows.into_iter().map(|(_, item)| item).collect()
    }
}

/// False when the diff does not fit the current list.
fn apply_diff(items: &mut Vec<TimelineItem>, diff: &TimelineDiff, before: &mut RowsBefore) -> bool {
    let len = items.len();
    // Replaces the rows from `start` on.
    let mut replace_tail = |start: usize, new: &[TimelineItem]| {
        let origins = before.origins.split_off(start);
        for (origin, item) in origins.into_iter().zip(items.split_off(start)) {
            before.take(origin, item);
        }
        items.extend_from_slice(new);
        before.origins.resize(items.len(), None);
    };
    match diff {
        TimelineDiff::PushBack { item } => replace_tail(len, std::slice::from_ref(item)),
        TimelineDiff::Truncate { length } => replace_tail((*length).min(len), &[]),
        TimelineDiff::Clear => replace_tail(0, &[]),
        TimelineDiff::Reset { items } => replace_tail(0, items),
        TimelineDiff::PushFront { item } => {
            items.insert(0, item.clone());
            before.origins.insert(0, None);
        }
        TimelineDiff::Insert { index, item } if *index <= len => {
            items.insert(*index, item.clone());
            before.origins.insert(*index, None);
        }
        TimelineDiff::Set { index, item } if *index < len => {
            let old = std::mem::replace(&mut items[*index], item.clone());
            let origin = before.origins[*index].take();
            before.take(origin, old);
        }
        TimelineDiff::Remove { index } if *index < len => {
            let old = items.remove(*index);
            let origin = before.origins.remove(*index);
            before.take(origin, old);
        }
        TimelineDiff::Insert { .. } | TimelineDiff::Set { .. } | TimelineDiff::Remove { .. } => {
            return false;
        }
    }
    true
}

/// The list operations that turn `old` into `new` while keeping every row that
/// is in both. Core moves its bounded window by removing and inserting rows that
/// stay, so replaying its diffs on the list would lose the row being read.
fn reconcile<T: Borrow<TimelineItem>>(old: &[T], new: &[TimelineItem]) -> Vec<ListOp> {
    let positions: HashMap<&TimelineItemId, usize> = new
        .iter()
        .enumerate()
        .map(|(ix, item)| (&item.id, ix))
        .collect();
    let common: Vec<(usize, usize)> = old
        .iter()
        .enumerate()
        .filter_map(|(ix, item)| positions.get(&item.borrow().id).map(|new_ix| (ix, *new_ix)))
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
            .filter(|&&(o, n)| *old[o].borrow() != new[n])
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

    fn model(ids: &[u32]) -> TimelineModel {
        let key: TimelineKey = serde_json::from_value(serde_json::json!({
            "account_key": "@member1:example.invalid",
            "kind": {"Room": {"room_id": "!room:example.invalid"}},
        }))
        .unwrap();
        let mut model = TimelineModel::new(key);
        model.items = rows(ids);
        model
    }

    #[test]
    fn event_lookup_tracks_new_positions_and_removals() {
        for size in [4, 1_000] {
            let mut model = model(&(0..size).collect::<Vec<_>>());
            model.index_events();
            let target = format!("$event-{}", size - 1);
            assert_eq!(model.event_item(&target), model.items.last());
            model.items.rotate_right(1);
            model.items.retain(|item| {
                item.id
                    != (TimelineItemId::Event {
                        event_id: "$event-0".into(),
                    })
            });
            model.index_events();
            assert_eq!(model.event_item(&target), model.items.first());
            assert!(model.event_item("$event-0").is_none());
        }
    }

    /// The rows before a batch are the old rows, whatever the batch did.
    #[test]
    fn the_rows_before_a_batch_are_recovered() {
        let mut seed = 2701_u64;
        let mut next = move |bound: usize| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            (seed >> 33) as usize % bound
        };
        for _ in 0..2000 {
            let old = rows(&(0..next(8) as u32).collect::<Vec<_>>());
            let mut items = old.clone();
            let mut before = RowsBefore::new(items.len());
            for id in 0..next(6) as u32 {
                let item = rows(&[100 + id]).remove(0);
                let index = next(9);
                let diff = match next(8) {
                    0 => TimelineDiff::PushFront { item },
                    1 => TimelineDiff::PushBack { item },
                    2 => TimelineDiff::Insert { index, item },
                    3 | 4 => TimelineDiff::Set { index, item },
                    5 => TimelineDiff::Remove { index },
                    6 => TimelineDiff::Truncate { length: index },
                    _ if index < 4 => TimelineDiff::Clear,
                    _ => TimelineDiff::Reset { items: vec![item] },
                };
                apply_diff(&mut items, &diff, &mut before);
            }
            let recovered: Vec<_> = before.rows(&items).into_iter().cloned().collect();
            assert_eq!(recovered, old);
        }
    }

    fn gaps_event(key: &TimelineKey, generation: u64, at: &[usize]) -> TimelineEvent {
        let positions: Vec<_> = at
            .iter()
            .enumerate()
            .map(|(ordinal, ix)| {
                serde_json::json!({
                    "id": {"topology_revision": "1", "ordinal": ordinal},
                    "before_item_index": ix,
                })
            })
            .collect();
        serde_json::from_value(serde_json::json!({"GapPositionsUpdated": {
            "key": key, "actor_generation": 1, "generation": generation,
            "positions": positions,
        }}))
        .unwrap()
    }

    #[test]
    fn a_gap_measures_the_row_below_it_and_stale_positions_are_ignored() {
        let mut model = model(&[1, 2, 3]);
        let ops = {
            let event = gaps_event(&model.key.clone(), 2, &[1]);
            model.apply(&event)
        };
        assert_eq!(ops, [ListOp::Remeasure(1..2)]);
        assert_eq!(model.gaps.len(), 1);
        // An older generation changes nothing.
        assert!(
            {
                let event = gaps_event(&model.key.clone(), 1, &[]);
                model.apply(&event)
            }
            .is_empty()
        );
        assert_eq!(model.gaps.len(), 1);
        // Repaired: the row measures again without it.
        let ops = {
            let event = gaps_event(&model.key.clone(), 3, &[]);
            model.apply(&event)
        };
        assert_eq!(ops, [ListOp::Remeasure(1..2)]);
        assert!(model.gaps.is_empty());
    }

    #[test]
    fn upload_progress_is_kept_per_transaction_and_ends_with_the_send() {
        let mut model = model(&[]);
        model.items = vec![
            serde_json::from_value(serde_json::json!({
                "id": TimelineItemId::Transaction { transaction_id: "txn-1".into() },
                "sender": null, "body": null, "timestamp_ms": null, "in_reply_to_event_id": null,
            }))
            .unwrap(),
        ];
        let key = model.key.clone();
        let progress = |current: u64| -> TimelineEvent {
            serde_json::from_value(serde_json::json!({"MediaUploadProgress": {
                "request_id": null, "key": key, "transaction_id": "txn-1", "index": 0,
                "progress": {"current": current, "total": 100}, "source": null,
            }}))
            .unwrap()
        };
        // The line appears with the first report; later ones only repaint.
        assert_eq!(model.apply(&progress(10)), [ListOp::Remeasure(0..1)]);
        assert!(model.apply(&progress(50)).is_empty());
        assert_eq!(model.upload_progress["txn-1"].current, 50);
        let done: TimelineEvent = serde_json::from_value(serde_json::json!({"SendCompleted": {
            "request_id": {"connection_id": 1, "sequence": 1}, "key": key,
            "transaction_id": "txn-1", "event_id": "$event:example.invalid",
        }}))
        .unwrap();
        assert_eq!(model.apply(&done), [ListOp::Remeasure(0..1)]);
        assert!(model.upload_progress.is_empty());
    }
    #[test]
    fn unrelated_timeline_keys_and_metadata_events_are_distinguished() {
        let model = model(&[1, 2]);
        let same_key: TimelineKey = model.key.clone();
        let other_key: TimelineKey = serde_json::from_value(serde_json::json!({
            "account_key": "@member1:example.invalid",
            "kind": {"Room": {"room_id": "!other:example.invalid"}},
        }))
        .unwrap();
        let event = |kind: &str, key: &TimelineKey| -> TimelineEvent {
            match kind {
                "ItemsUpdated" => serde_json::from_value(serde_json::json!({
                    "ItemsUpdated": {"key": key, "generation": 0, "batch_id": 0, "diffs": []},
                }))
                .unwrap(),
                "ResyncRequired" => serde_json::from_value(serde_json::json!({
                    "ResyncRequired": {"key": key, "reason": "QueueOverflow"},
                }))
                .unwrap(),
                _ => unreachable!(),
            }
        };
        assert!(model.applies_to(&event("ItemsUpdated", &same_key)));
        assert!(!model.applies_to(&event("ItemsUpdated", &other_key)));
        assert!(model.applies_to(&event("ResyncRequired", &same_key)));
        assert!(!model.applies_to(&event("ResyncRequired", &other_key)));
        let labels: TimelineEvent = serde_json::from_value(serde_json::json!({
            "DisplayLabelsUpdated": {"labels": []},
        }))
        .unwrap();
        assert!(model.applies_to(&labels), "global labels reach every view");
        let download: TimelineEvent = serde_json::from_value(serde_json::json!({
            "MediaDownloadProgress": {
                "request_id": {"connection_id": 1, "sequence": 1},
                "key": same_key,
                "event_id": "$event-1",
                "progress": {"current": 1, "total": 2},
            },
        }))
        .unwrap();
        assert!(!model.applies_to(&download));
    }
}
