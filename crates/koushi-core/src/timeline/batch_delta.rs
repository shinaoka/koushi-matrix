//! The rows one diff batch changes, found without copying the timeline (#2701).
//!
//! The batch consumers in the relay compare the canonical items before and
//! after a batch by event id. A row the batch leaves alone is equal on both
//! sides and event ids are unique in a canonical timeline, so comparing the
//! replaced rows with the added ones gives the same answer as comparing the
//! two whole histories.

use koushi_protocol::event::{TimelineDiff, TimelineItem};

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
        for diff in diffs {
            delta.apply(diff);
        }
        delta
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
            TimelineDiff::Remove { index } => {
                if let Some(at) = self.isolate(*index) {
                    self.runs.remove(at);
                }
            }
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
