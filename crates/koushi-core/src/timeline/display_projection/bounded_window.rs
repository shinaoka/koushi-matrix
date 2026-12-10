//! Finite cached-history movement. This bounds display ownership, not SDK storage.
use super::*;
use koushi_protocol::event::{PaginationDirection, TimelineDisplayWindow};

const WINDOW_SLOTS: usize = 240;
const PAGE_ROWS: usize = 60;
const EDGE_SLOTS: usize = 24;

fn event_id(item: &TimelineItem) -> Option<&str> {
    if let Some(display) = &item.display_metadata {
        return display.activity_event_id.as_deref();
    }
    match &item.id {
        TimelineItemId::Event { event_id } => Some(event_id.as_str()),
        _ => None,
    }
}

impl DisplayProjectionState {
    /// Reconcile a replacement snapshot without measuring its window in raw
    /// canonical offsets: hidden runs can separate adjacent displayed rows.
    pub(in crate::timeline) fn reset_bounded(
        &mut self,
        canonical: &[TimelineItem],
        context: &DisplayProjectionContext,
    ) {
        self.canonical_len = canonical.len();
        if context.viewport.at_bottom || canonical.is_empty() {
            self.return_to_live_window(canonical, context);
            return;
        }
        let same_positions = !self.slots.is_empty()
            && self.slots.len() <= WINDOW_SLOTS
            && self.slots.iter().all(|slot| {
                canonical
                    .get(slot.canonical_index)
                    .is_some_and(|item| item.id == slot.item.id)
            });
        let newly_visible_owner = if same_positions {
            let start = self.slots.first().unwrap().canonical_index;
            let end = self.slots.last().unwrap().canonical_index + 1;
            canonical
                .iter()
                .enumerate()
                .take(end)
                .skip(start)
                .any(|(index, item)| {
                    item_occupies_display_row(item)
                        && !self.slots.iter().any(|slot| slot.canonical_index == index)
                })
        } else {
            true
        };
        if same_positions && !newly_visible_owner {
            for slot in &mut self.slots {
                slot.item = canonical[slot.canonical_index].clone();
            }
            // The replacement may change the unrepresented runs (#1692).
            self.refresh_gap_ends(canonical);
            self.window_revision = self.window_revision.saturating_add(1);
            self.rebuild_window_items(context);
            return;
        }
        let represented = self
            .slots
            .iter()
            .map(|slot| &slot.item.id)
            .collect::<HashSet<_>>();
        let retained = canonical
            .iter()
            .enumerate()
            .filter_map(|(index, item)| represented.contains(&item.id).then_some(index))
            .take(WINDOW_SLOTS)
            .collect::<Vec<_>>();
        let endpoint = |activity: Option<&str>| {
            let activity = activity?;
            canonical
                .iter()
                .position(|item| event_id(item) == Some(activity))
        };
        let first = endpoint(context.viewport.first_visible_event_id.as_deref());
        let last = endpoint(context.viewport.last_visible_event_id.as_deref());
        let Some(anchor) = first.or(last).or_else(|| retained.first().copied()) else {
            self.return_to_live_window(canonical, context);
            return;
        };
        let first_index = first.unwrap_or(anchor);
        let last_index = last.unwrap_or(anchor);
        let first = first_index.min(last_index);
        let last = first_index.max(last_index);
        let mut indices = HashSet::with_capacity(WINDOW_SLOTS);
        indices.insert(first);
        indices.insert(last);
        // Preserve the known real end, including a hidden cursor, before spending
        // the remaining budget. Historical windows with a suffix keep that suffix.
        if let Some(&index) = retained.last()
            && index + 1 == canonical.len()
        {
            indices.insert(index);
        }
        for (index, item) in canonical.iter().enumerate().take(last + 1).skip(first) {
            if indices.len() == WINDOW_SLOTS {
                break;
            }
            if item_occupies_display_row(item) {
                indices.insert(index);
            }
        }
        let mut lookbehind = 0;
        for index in (0..first).rev() {
            if indices.len() == WINDOW_SLOTS || lookbehind == PAGE_ROWS {
                break;
            }
            if item_occupies_display_row(&canonical[index]) && indices.insert(index) {
                lookbehind += 1;
            }
        }
        for (index, item) in canonical.iter().enumerate().skip(last + 1) {
            if indices.len() == WINDOW_SLOTS {
                break;
            }
            if item_occupies_display_row(item) {
                indices.insert(index);
            }
        }
        let mut indices = indices.into_iter().collect::<Vec<_>>();
        indices.sort_unstable();
        self.slots = indices
            .into_iter()
            .map(|canonical_index| DisplayProjectionSlot {
                canonical_index,
                item: canonical[canonical_index].clone(),
                gap_before: GapEnds::default(),
            })
            .collect();
        self.refresh_gap_ends(canonical);
        self.window_revision = self.window_revision.saturating_add(1);
        self.rebuild_window_items(context);
    }

    pub(in crate::timeline) fn return_to_live_window(
        &mut self,
        canonical: &[TimelineItem],
        context: &DisplayProjectionContext,
    ) -> Vec<TimelineDiff> {
        let before = self.display_items.clone();
        self.canonical_len = canonical.len();
        let mut slots = Vec::with_capacity(WINDOW_SLOTS);
        let mut rows = 0;
        for (index, item) in canonical.iter().enumerate().rev() {
            // Keep the real canonical end as a cursor even when it is hidden.
            let terminal = index + 1 == canonical.len();
            let row = item_occupies_display_row(item);
            if terminal || row {
                slots.push(DisplayProjectionSlot {
                    canonical_index: index,
                    item: item.clone(),
                    gap_before: GapEnds::default(),
                });
            }
            if row {
                rows += 1;
            }
            if rows == ROOM_REPLAY_INITIAL_ITEMS_MAX || slots.len() == WINDOW_SLOTS {
                break;
            }
        }
        slots.reverse();
        self.slots = slots;
        self.refresh_gap_ends(canonical);
        self.window_revision = self.window_revision.saturating_add(1);
        self.rebuild_window_items(context);
        finalize_display_projection_diffs(&before, &self.display_items, false).0
    }

    pub(in crate::timeline) fn window_reaches_live_end(&self, canonical_len: usize) -> bool {
        canonical_len == 0
            || self
                .slots
                .last()
                .is_some_and(|slot| slot.canonical_index + 1 == canonical_len)
    }

    /// #2092: whether an observation naming a superseded revision still
    /// describes this window's end, so it may be re-anchored instead of dropped.
    /// A prepend keeps the reader's newest row at the end; anything that moved
    /// the end — a newer message, a jump — is a different span.
    pub(in crate::timeline) fn supersedes_observation(
        &self,
        observation: &TimelineViewportObservation,
    ) -> bool {
        self.observation_span_is_projected(observation)
            && observation.last_visible_event_id
                == self.window_metadata(self.canonical_len).last_event_id
    }

    pub(in crate::timeline) fn window_metadata(
        &self,
        canonical_len: usize,
    ) -> TimelineDisplayWindow {
        let mut ids = self
            .display_items
            .iter()
            .filter(|item| !item.is_hidden)
            .filter_map(event_id);
        let first_event_id = ids.next().map(str::to_owned);
        let last_event_id = ids
            .next_back()
            .map(str::to_owned)
            .or_else(|| first_event_id.clone());
        TimelineDisplayWindow {
            revision: self.window_revision,
            first_event_id,
            last_event_id,
            reaches_live_end: self.window_reaches_live_end(canonical_len),
        }
    }

    pub(in crate::timeline) fn observation_is_current(
        &self,
        observation: &TimelineViewportObservation,
    ) -> bool {
        observation.display_window_revision == Some(self.window_revision)
            && self.observation_span_is_projected(observation)
    }

    /// Whether both reported endpoints are still projected rows, in the order
    /// the renderer reported them.
    fn observation_span_is_projected(&self, observation: &TimelineViewportObservation) -> bool {
        let position = |id: Option<&str>| {
            let id = id?;
            self.display_items
                .iter()
                .position(|item| event_id(item) == Some(id))
        };
        match (
            position(observation.first_visible_event_id.as_deref()),
            position(observation.last_visible_event_id.as_deref()),
        ) {
            (Some(first), Some(last)) => first <= last,
            _ => false,
        }
    }

    fn observed_slots(&self, observation: &TimelineViewportObservation) -> Option<(usize, usize)> {
        let endpoint = |event: &str| {
            self.slots
                .iter()
                .position(|slot| !slot.item.is_hidden && event_id(&slot.item) == Some(event))
        };
        let first = endpoint(observation.first_visible_event_id.as_deref()?)?;
        let last = endpoint(observation.last_visible_event_id.as_deref()?)?;
        let (first, last) = (first.min(last), first.max(last));
        (last - first < WINDOW_SLOTS).then_some((first, last))
    }

    pub(in crate::timeline) fn reconcile_bounded_window(
        &mut self,
        canonical: &[TimelineItem],
        observation: &TimelineViewportObservation,
        context: &DisplayProjectionContext,
        direction: Option<PaginationDirection>,
    ) -> Vec<TimelineDiff> {
        if !context.room_window || observation.display_window_revision != Some(self.window_revision)
        {
            return Vec::new();
        }
        let Some((first, last)) = self.observed_slots(observation) else {
            return Vec::new();
        };
        let backwards = match direction {
            Some(PaginationDirection::Backward) => first < EDGE_SLOTS,
            None => false,
            Some(PaginationDirection::Forward) => return Vec::new(),
        };
        let forwards = direction.is_none() && last + EDGE_SLOTS >= self.slots.len();
        if !backwards && !forwards {
            return Vec::new();
        }
        let start = self.slots.first().map_or(0, |slot| slot.canonical_index);
        let end = self.slots.last().map_or(0, |slot| slot.canonical_index + 1);
        if (backwards && start == 0) || (forwards && end >= canonical.len()) {
            return Vec::new();
        }
        let before = self.display_items.clone();
        self.canonical_len = canonical.len();
        let mut page = Vec::with_capacity(PAGE_ROWS + 1);
        let mut rows = 0;
        let range: Box<dyn Iterator<Item = usize>> = if backwards {
            Box::new((0..start).rev())
        } else {
            Box::new(end..canonical.len())
        };
        // Hidden runs are traversed without cloning. Keep a terminal cursor slot
        // so an entirely suppressed prefix/suffix can still reach its boundary.
        let mut terminal = None;
        for index in range {
            terminal = Some(index);
            if item_occupies_display_row(&canonical[index]) {
                page.push(DisplayProjectionSlot {
                    canonical_index: index,
                    item: canonical[index].clone(),
                    gap_before: GapEnds::default(),
                });
                rows += 1;
                if rows == PAGE_ROWS {
                    break;
                }
            }
        }
        if let Some(index) = terminal
            && !page.iter().any(|slot| slot.canonical_index == index)
        {
            page.push(DisplayProjectionSlot {
                canonical_index: index,
                item: canonical[index].clone(),
                gap_before: GapEnds::default(),
            });
        }
        if page.is_empty() {
            return Vec::new();
        }
        if backwards {
            page.reverse();
            page.append(&mut self.slots);
            self.slots = page;
        } else {
            self.slots.extend(page);
        }
        let observation_context = DisplayProjectionContext {
            viewport: observation.clone(),
            ..context.clone()
        };
        self.trim_slots(&observation_context, backwards);
        self.refresh_gap_ends(canonical);
        self.window_revision = self.window_revision.wrapping_add(1);
        self.rebuild_window_items(context);
        finalize_display_projection_diffs(&before, &self.display_items, false).0
    }

    fn rebuild_window_items(&mut self, context: &DisplayProjectionContext) {
        self.display_items = project_display_items(self, context);
    }

    fn trim_slots(&mut self, context: &DisplayProjectionContext, keep_older: bool) {
        if self.slots.len() <= WINDOW_SLOTS {
            return;
        }
        let len = self.slots.len();
        let observed = self.observed_slots(&context.viewport);
        let start = if let Some((first, last)) = observed {
            if keep_older {
                (last + 1).saturating_sub(WINDOW_SLOTS)
            } else {
                first.min(len - WINDOW_SLOTS)
            }
        } else if keep_older {
            0
        } else {
            len - WINDOW_SLOTS
        };
        self.slots.truncate(start + WINDOW_SLOTS);
        self.slots.drain(..start);
    }

    pub(in crate::timeline) fn bound_after_batch(
        &mut self,
        canonical: &[TimelineItem],
        context: &DisplayProjectionContext,
    ) {
        if !context.room_window || self.slots.len() <= WINDOW_SLOTS {
            return;
        }
        self.trim_slots(context, !context.viewport.at_bottom);
        // Only the edge runs absorbed dropped slots (#1692).
        self.refresh_edge_gap_ends(canonical);
        self.window_revision = self.window_revision.wrapping_add(1);
        self.rebuild_window_items(context);
    }
}
