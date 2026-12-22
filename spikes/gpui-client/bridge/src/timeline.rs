//! Applies Core timeline events to an item list and reports each change as an
//! operation on a self-measuring virtual list.

use std::ops::Range;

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
                self.loaded = true;
                self.needs_replay = false;
                self.items.clone_from(items);
                vec![ListOp::Reset(self.items.len())]
            }
            TimelineEvent::ItemsUpdated {
                key,
                generation,
                diffs,
                ..
            } if *key == self.key && self.generation == Some(*generation) => {
                let mut ops = Vec::with_capacity(diffs.len());
                for diff in diffs {
                    match self.apply_diff(diff) {
                        Some(op) => ops.extend(op),
                        None => {
                            self.needs_replay = true;
                            break;
                        }
                    }
                }
                ops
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

    /// `None` when the diff does not fit the current list.
    fn apply_diff(&mut self, diff: &TimelineDiff) -> Option<Option<ListOp>> {
        let len = self.items.len();
        let insert = |at: usize| {
            Some(ListOp::Splice {
                old: at..at,
                new: 1,
            })
        };
        Some(match diff {
            TimelineDiff::PushFront { item } => {
                self.items.insert(0, item.clone());
                insert(0)
            }
            TimelineDiff::PushBack { item } => {
                self.items.push(item.clone());
                insert(len)
            }
            TimelineDiff::Insert { index, item } => {
                if *index > len {
                    return None;
                }
                self.items.insert(*index, item.clone());
                insert(*index)
            }
            TimelineDiff::Set { index, item } => {
                *self.items.get_mut(*index)? = item.clone();
                Some(ListOp::Remeasure(*index..*index + 1))
            }
            TimelineDiff::Remove { index } => {
                if *index >= len {
                    return None;
                }
                self.items.remove(*index);
                Some(ListOp::Splice {
                    old: *index..*index + 1,
                    new: 0,
                })
            }
            TimelineDiff::Truncate { length } => {
                self.items.truncate(*length);
                (*length < len).then_some(ListOp::Splice {
                    old: *length..len,
                    new: 0,
                })
            }
            TimelineDiff::Clear => {
                self.items.clear();
                Some(ListOp::Reset(0))
            }
            TimelineDiff::Reset { items } => {
                self.items.clone_from(items);
                Some(ListOp::Reset(items.len()))
            }
        })
    }
}
