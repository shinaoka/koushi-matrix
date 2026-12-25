//! The rows one diff batch changes, found without copying the timeline (#2701).
//!
//! The batch consumers in the relay compare the canonical items before and
//! after a batch by event id. A row the batch leaves alone is equal on both
//! sides and event ids are unique in a canonical timeline, so comparing the
//! replaced rows with the added ones gives the same answer as comparing the
//! two whole histories.

use koushi_protocol::event::{TimelineDiff, TimelineItem, TimelineItemId};

/// A piece of the timeline as it stands after the diffs replayed so far.
enum Run<'a> {
    /// Rows of the timeline before the batch, by index.
    Kept(std::ops::Range<usize>),
    Added(&'a TimelineItem),
}

impl Run<'_> {
    fn len(&self) -> usize {
        match self {
            Self::Kept(range) => range.len(),
            Self::Added(_) => 1,
        }
    }
}

/// Replays index arithmetic only: work and space follow the batch, not the
/// history.
pub(super) struct BatchDelta<'a> {
    len_before: usize,
    runs: Vec<Run<'a>>,
}

impl<'a> BatchDelta<'a> {
    pub(super) fn new(len_before: usize, diffs: &'a [TimelineDiff]) -> Self {
        let mut delta = Self {
            len_before,
            runs: vec![Run::Kept(0..len_before)],
        };
        let mut remaining = diffs;
        while let Some((diff, rest)) = remaining.split_first() {
            let removals = removal_run(remaining);
            if removals.is_empty() {
                delta.apply(diff);
                remaining = rest;
            } else {
                delta.remove_all(&removals);
                remaining = &remaining[removals.len()..];
            }
        }
        delta
    }

    /// Take a run of removals in one pass over the pieces.
    fn remove_all(&mut self, removals: &[usize]) {
        let len = self.runs.iter().map(Run::len).sum();
        let mut removed = resolve_removals(len, removals)
            .into_iter()
            .flatten()
            .collect::<Vec<_>>();
        removed.sort_unstable();
        let mut removed = removed.into_iter().peekable();
        let mut runs = Vec::with_capacity(self.runs.len() + removals.len());
        let mut start = 0;
        for run in self.runs.drain(..) {
            let end = start + run.len();
            match run {
                Run::Added(_) => {
                    if removed.next_if_eq(&start).is_none() {
                        runs.push(run);
                    }
                }
                Run::Kept(range) => {
                    let mut kept_from = range.start;
                    while let Some(at) = removed.next_if(|at| *at < end) {
                        let row = range.start + (at - start);
                        if kept_from < row {
                            runs.push(Run::Kept(kept_from..row));
                        }
                        kept_from = row + 1;
                    }
                    if kept_from < range.end {
                        runs.push(Run::Kept(kept_from..range.end));
                    }
                }
            }
            start = end;
        }
        self.runs = runs;
    }

    /// Mirrors how the canonical items take the same diff, including the
    /// clamped `Insert` and the ignored out-of-range `Set` and `Remove`.
    fn apply(&mut self, diff: &'a TimelineDiff) {
        match diff {
            TimelineDiff::PushFront { item } => self.runs.insert(0, Run::Added(item)),
            TimelineDiff::PushBack { item } => self.runs.push(Run::Added(item)),
            TimelineDiff::Insert { index, item } => {
                let at = self.split_at(*index);
                self.runs.insert(at, Run::Added(item));
            }
            TimelineDiff::Set { index, item } => {
                if let Some(at) = self.isolate(*index) {
                    self.runs[at] = Run::Added(item);
                }
            }
            TimelineDiff::Remove { index } => self.remove_all(&[*index]),
            TimelineDiff::Truncate { length } => {
                let at = self.split_at(*length);
                self.runs.truncate(at);
            }
            TimelineDiff::Clear => self.runs.clear(),
            TimelineDiff::Reset { items } => {
                self.runs.clear();
                self.runs.extend(items.iter().map(Run::Added));
            }
        }
    }

    /// The run that starts at row `index`, splitting the one that holds it; the
    /// end of the list when there is no such row.
    fn split_at(&mut self, index: usize) -> usize {
        let mut start = 0;
        for at in 0..self.runs.len() {
            if start == index {
                return at;
            }
            let end = start + self.runs[at].len();
            if index < end {
                if let Run::Kept(range) = &mut self.runs[at] {
                    let middle = range.start + (index - start);
                    let tail = middle..range.end;
                    range.end = middle;
                    self.runs.insert(at + 1, Run::Kept(tail));
                }
                return at + 1;
            }
            start = end;
        }
        self.runs.len()
    }

    /// The run holding row `index` and nothing else.
    fn isolate(&mut self, index: usize) -> Option<usize> {
        self.runs.retain(|run| run.len() > 0);
        let at = self.split_at(index);
        if at == self.runs.len() {
            return None;
        }
        self.split_at(index + 1);
        Some(at)
    }

    /// The rows the batch brings, as they stand after it, in order.
    pub(super) fn added(&self) -> impl Iterator<Item = &'a TimelineItem> + '_ {
        self.runs.iter().filter_map(|run| match run {
            Run::Added(item) => Some(*item),
            Run::Kept(_) => None,
        })
    }

    /// The event rows the batch brings before the oldest one it keeps, in the
    /// order of `after`, the timeline as it stands after the batch.
    pub(super) fn added_before_kept_events(
        &self,
        after: &[TimelineItem],
    ) -> impl Iterator<Item = &'a TimelineItem> + '_ {
        let mut start = 0;
        let is_event = |item: &TimelineItem| matches!(item.id, TimelineItemId::Event { .. });
        let kept = self.runs.iter().position(|run| {
            let rows = start..start + run.len();
            start = rows.end;
            matches!(run, Run::Kept(_))
                && after
                    .get(rows)
                    .is_some_and(|rows| rows.iter().any(is_event))
        });
        self.runs[..kept.unwrap_or(self.runs.len())]
            .iter()
            .filter_map(move |run| match run {
                Run::Added(item) if is_event(item) => Some(*item),
                _ => None,
            })
    }

    /// Copies the rows of `before` the batch removes or replaces, in order.
    pub(super) fn copy_replaced(&self, before: &[TimelineItem]) -> Vec<TimelineItem> {
        debug_assert_eq!(before.len(), self.len_before);
        let mut replaced = Vec::new();
        let mut cursor = 0;
        // Kept runs never change their relative order.
        for run in &self.runs {
            if let Run::Kept(range) = run {
                replaced.extend_from_slice(&before[cursor..range.start]);
                cursor = range.end;
            }
        }
        replaced.extend_from_slice(&before[cursor..]);
        #[cfg(test)]
        COPIED_ROWS.set(COPIED_ROWS.get() + replaced.len());
        replaced
    }
}

/// The indexes of the removals that `diffs` starts with.
pub(super) fn removal_run(diffs: &[TimelineDiff]) -> Vec<usize> {
    diffs
        .iter()
        .map_while(|diff| match diff {
            TimelineDiff::Remove { index } => Some(*index),
            _ => None,
        })
        .collect()
}

/// Where each row that a run of removals names was before the run; `None` for a
/// removal past the end of the list, which does nothing.
///
/// #2713: unloading history removes thousands of rows one by one. Whatever
/// their pattern, `n` removals take `O(n log n)`, however long the list is.
pub(super) fn resolve_removals(len: usize, removals: &[usize]) -> Vec<Option<usize>> {
    let mut remaining = len;
    let valid = removals
        .iter()
        .enumerate()
        .filter_map(|(removal, index)| {
            (*index < remaining).then(|| {
                remaining -= 1;
                RemovedRow {
                    index: *index,
                    removal,
                }
            })
        })
        .collect::<Vec<_>>();
    let mut resolved = vec![None; removals.len()];
    for row in resolve_run(&valid) {
        resolved[row.removal] = Some(row.index);
    }
    resolved
}

#[derive(Clone, Copy)]
struct RemovedRow {
    index: usize,
    /// Which removal of the run names it.
    removal: usize,
}

/// The rows a run removes, by their index before the run, in order.
fn resolve_run(run: &[RemovedRow]) -> Vec<RemovedRow> {
    if run.len() <= 1 {
        return run.to_vec();
    }
    let (first, second) = run.split_at(run.len() / 2);
    let mut first = resolve_run(first).into_iter().peekable();
    let mut resolved = Vec::with_capacity(run.len());
    // The second half counts without the rows that the first one has removed.
    let mut passed = 0;
    for row in resolve_run(second) {
        while let Some(earlier) = first.next_if(|earlier| earlier.index <= row.index + passed) {
            passed += 1;
            resolved.push(earlier);
        }
        resolved.push(RemovedRow {
            index: row.index + passed,
            ..row
        });
    }
    resolved.extend(first);
    #[cfg(test)]
    RESOLVE_STEPS.set(RESOLVE_STEPS.get() + resolved.len());
    resolved
}

#[cfg(test)]
thread_local! {
    static RESOLVE_STEPS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Rows visited to resolve removals on this thread since the last call.
#[cfg(test)]
pub(super) fn take_resolve_steps() -> usize {
    RESOLVE_STEPS.replace(0)
}

#[cfg(test)]
thread_local! {
    static COPIED_ROWS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Canonical rows the batch path copied on this thread since the last call.
#[cfg(test)]
pub(super) fn take_copied_rows() -> usize {
    COPIED_ROWS.replace(0)
}

#[cfg(test)]
mod tests;
