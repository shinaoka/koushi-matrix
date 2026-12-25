use std::collections::{HashMap, HashSet};
use std::sync::{Arc, atomic::Ordering};

use koushi_diagnostics::{DiagnosticEvent, DiagnosticField, DiagnosticLevel};

use crate::threads_list::ThreadRootDisplayData;
use koushi_protocol::event::{
    MarkdownDocumentVersion, TimelineDiff, TimelineDisplayKind, TimelineDisplayMetadata,
    TimelineItem, TimelineItemId, TimelineMessageKind, TimelineNoticeI18nKey, TimelineSendState,
    TimelineViewportObservation,
};
use koushi_protocol::ids::{TimelineKey, TimelineKind};
use koushi_state::{AvatarImage, AvatarThumbnailState, LiveEventReceipts, LiveReadReceipt};

// BEGIN GENERATED SIBLING IMPORTS
use super::item_projection::SendStateAuthority;
use super::navigation::{
    DISPLAY_PROJECTION_RESET_FALLBACKS, ROOM_REPLAY_INITIAL_ITEMS_MAX, TimelineActorGenerationGate,
    TimelineActorGenerationLease,
};
// END GENERATED SIBLING IMPORTS

use super::item_projection::timeline_item_event_id;
use super::markdown_document::is_markdown_document_media;

#[derive(Clone, Debug, Eq, PartialEq)]

struct DisplayProjectionSlot {
    canonical_index: usize,
    /// Shared, so that rebuilding the membership per batch moves a pointer and
    /// not the row (#2701).
    item: Arc<TimelineItem>,
    /// The canonical run between the previous slot (or canonical 0) and this
    /// one.
    gap_before: GapEnds,
}

/// #1692: how much of an unrepresented canonical run, counted from each end,
/// holds only items that occupy no display row (policy-hidden messages and
/// hidden technical events). Those items are transparent for front-insertion
/// adjacency; the rest of the run is trimmed. `lead == len` marks a run that
/// holds no display row at all (`trail` is then 0).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct GapEnds {
    lead: usize,
    trail: usize,
}

impl GapEnds {
    fn of(run: &[TimelineItem]) -> Self {
        let lead = run
            .iter()
            .take_while(|item| !item_occupies_display_row(item))
            .count();
        if lead == run.len() {
            return Self { lead, trail: 0 };
        }
        let trail = run
            .iter()
            .rev()
            .take_while(|item| !item_occupies_display_row(item))
            .count();
        Self { lead, trail }
    }
}

/// Pre-normalization ownership for the exact canonical slots represented by
/// the desktop's current display window. Duplicate render identities remain
/// separate slots here even though `display_items` contains only their first
/// rendered owner.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(super) struct DisplayProjectionState {
    slots: Vec<DisplayProjectionSlot>,
    pub(super) window_revision: u64,
    /// Canonical length the slots were last aligned with.
    canonical_len: usize,
    /// The canonical run after the last slot (#1692, see [`GapEnds`]).
    gap_after: GapEnds,
    display_items: Vec<TimelineItem>,
    /// Manager-owned accepted sends which are not yet represented by an SDK slot.
    pending_items: Vec<TimelineItem>,
    /// Transaction identities whose late SDK local echo must not reappear.
    suppressed_transaction_ids: HashSet<String>,
}

impl DisplayProjectionState {
    pub(super) fn from_canonical_window(
        canonical_items: &[TimelineItem],
        window: std::ops::Range<usize>,
    ) -> Self {
        let start = window.start.min(canonical_items.len());
        let end = window.end.min(canonical_items.len()).max(start);
        let slots = canonical_items[start..end]
            .iter()
            .cloned()
            .enumerate()
            .map(|(offset, item)| DisplayProjectionSlot {
                canonical_index: start + offset,
                item: Arc::new(item),
                gap_before: GapEnds::default(),
            })
            .collect::<Vec<_>>();
        let mut seen = HashSet::new();
        let display_items = slots
            .iter()
            .filter(|slot| seen.insert(timeline_item_render_id(&slot.item)))
            .map(|slot| rows::DisplayRow::event(&slot.item).into_item())
            .collect();
        let mut state = Self {
            slots,
            window_revision: 0,
            canonical_len: canonical_items.len(),
            gap_after: GapEnds::default(),
            display_items,
            pending_items: Vec::new(),
            suppressed_transaction_ids: HashSet::new(),
        };
        state.refresh_gap_ends(canonical_items);
        state
    }

    /// #1692: recompute every run's transparent ends from canonical after a
    /// path that chose the slots wholesale. Each run is scanned from both ends
    /// only up to its first display row.
    fn refresh_gap_ends(&mut self, canonical: &[TimelineItem]) {
        let mut cursor = 0;
        for slot in &mut self.slots {
            let start = cursor.min(canonical.len());
            let end = slot.canonical_index.clamp(start, canonical.len());
            slot.gap_before = GapEnds::of(&canonical[start..end]);
            cursor = slot.canonical_index + 1;
        }
        self.gap_after = GapEnds::of(&canonical[cursor.min(canonical.len())..]);
    }

    /// #1692: [`Self::refresh_gap_ends`] for the two edge runs only, after the
    /// bounded window dropped slots from its ends.
    fn refresh_edge_gap_ends(&mut self, canonical: &[TimelineItem]) {
        if let Some(first) = self.slots.first_mut() {
            let end = first.canonical_index.min(canonical.len());
            first.gap_before = GapEnds::of(&canonical[..end]);
        }
        let start = self
            .slots
            .last()
            .map_or(0, |slot| slot.canonical_index + 1)
            .min(canonical.len());
        self.gap_after = GapEnds::of(&canonical[start..]);
    }

    pub(super) fn display_items(&self) -> &[TimelineItem] {
        &self.display_items
    }

    /// #1783: Re-key published receipts by the row that represents each event.
    ///
    /// Hidden events are represented by their nearest preceding visible event.
    pub(super) fn receipts_by_representing_row(
        &self,
        receipts_by_event: Vec<LiveEventReceipts>,
    ) -> Vec<LiveEventReceipts> {
        let mut by_row = std::collections::BTreeMap::<String, Vec<_>>::new();
        for entry in receipts_by_event {
            let row_event_id = self.receipt_row(&entry.event_id);
            extend_reader_set(
                by_row.entry(row_event_id.to_owned()).or_default(),
                entry.receipts,
            );
        }
        by_row
            .into_iter()
            .map(|(event_id, receipts)| LiveEventReceipts { event_id, receipts })
            .collect()
    }

    /// A policy-hidden event publishes its receipts on the preceding visible event.
    /// Keep its own key if the window contains no such event.
    pub(super) fn receipt_row<'a>(&'a self, event_id: &'a str) -> &'a str {
        let Some(index) = self.row_index(event_id) else {
            return event_id;
        };
        if !self.display_items[index].is_hidden {
            return event_id;
        }
        self.display_items[..index]
            .iter()
            .rev()
            .filter(|item| !item.is_hidden)
            .find_map(timeline_item_event_id)
            .unwrap_or(event_id)
    }

    /// The visible event and any immediately following policy-hidden events.
    pub(super) fn receipt_row_sources(&self, row_event_id: &str) -> Vec<String> {
        let Some(index) = self.row_index(row_event_id) else {
            return Vec::new();
        };
        // A hidden row publishes nothing under its own id: its readers were
        // re-keyed onto the drawn row above it.
        if self.display_items[index].is_hidden {
            return Vec::new();
        }
        self.display_items[index..]
            .iter()
            .enumerate()
            .take_while(|(offset, item)| *offset == 0 || item.is_hidden)
            .filter_map(|(_, item)| timeline_item_event_id(item).map(str::to_owned))
            .collect()
    }

    fn row_index(&self, event_id: &str) -> Option<usize> {
        self.display_items
            .iter()
            .position(|item| timeline_item_event_id(item) == Some(event_id))
    }

    pub(super) fn reproject(&mut self, context: &DisplayProjectionContext) -> Vec<TimelineDiff> {
        self.render_display_items(context, false).0
    }

    /// Oldest canonical index the display currently reaches, or `None` when it
    /// is empty. A value above zero means a bounded live-edge trim is hiding a
    /// canonical prefix (#1443).
    pub(super) fn first_visible_canonical_index(&self) -> Option<usize> {
        self.slots.first().map(|slot| slot.canonical_index)
    }

    pub(super) fn canonical_window_range(&self, canonical_len: usize) -> std::ops::Range<usize> {
        let start = self
            .slots
            .first()
            .map(|s| s.canonical_index)
            .unwrap_or(canonical_len.saturating_sub(120));
        let end = self
            .slots
            .last()
            .map(|s| s.canonical_index + 1)
            .unwrap_or(canonical_len);
        start..end
    }

    /// Policy changes can make sparse, previously suppressed slots visible again.
    pub(super) fn rehydrate_bounded_visibility(
        &mut self,
        canonical: &[TimelineItem],
        context: &DisplayProjectionContext,
    ) -> Vec<TimelineDiff> {
        let range = self.canonical_window_range(canonical.len());
        let cursor = range
            .end
            .checked_sub(1)
            .filter(|index| canonical[*index].is_hidden);
        let mut ordinary: std::collections::BTreeSet<_> = self
            .slots
            .iter()
            .map(|slot| slot.canonical_index)
            .filter(|index| *index < canonical.len() && Some(*index) != cursor)
            .collect();
        let row_budget = 240 - usize::from(cursor.is_some());
        let mut new_rows = 0;
        for (index, item) in canonical
            .iter()
            .enumerate()
            .take(range.end)
            .skip(range.start)
        {
            if new_rows >= 240 {
                break;
            }
            if item_occupies_display_row(item) && Some(index) != cursor && ordinary.insert(index) {
                new_rows += 1;
            }
        }
        let candidates = ordinary.into_iter().collect::<Vec<_>>();
        let endpoint = |id: Option<&str>| {
            id.and_then(|id| self.slots.iter().find(|slot| matches!(&slot.item.id, TimelineItemId::Event { event_id } if event_id == id))).map(|slot|slot.canonical_index)
        };
        let first = endpoint(context.viewport.first_visible_event_id.as_deref());
        let last = endpoint(context.viewport.last_visible_event_id.as_deref());
        let first_pos = first
            .and_then(|index| candidates.iter().position(|candidate| *candidate == index))
            .unwrap_or(0);
        let mut start = first_pos.saturating_sub(60.min(row_budget / 3));
        if let Some(last_pos) =
            last.and_then(|index| candidates.iter().position(|candidate| *candidate == index))
            && last_pos >= first_pos
            && last_pos - first_pos < row_budget
        {
            start = start.max((last_pos + 1).saturating_sub(row_budget));
        }
        start = start.min(candidates.len().saturating_sub(row_budget));
        let mut selected = candidates
            .into_iter()
            .skip(start)
            .take(row_budget)
            .collect::<std::collections::BTreeSet<_>>();
        if let Some(index) = cursor {
            selected.insert(index);
        }
        self.slots = selected
            .into_iter()
            .take(240)
            .map(|canonical_index| DisplayProjectionSlot {
                canonical_index,
                item: Arc::new(canonical[canonical_index].clone()),
                gap_before: GapEnds::default(),
            })
            .collect();
        self.refresh_gap_ends(canonical);
        self.canonical_len = canonical.len();
        self.window_revision = self.window_revision.saturating_add(1);
        self.render_display_items(context, false).0
    }

    /// #1443: re-materialize `window` of the canonical run in place, keeping
    /// pending sends and suppressed transaction ids. Returns the incremental
    /// diffs that turn the previous display into the rebuilt one; a prefix
    /// expansion is emitted as `Insert`-at-0 prepends, never a reset, so the
    /// caller keeps the reader's scroll anchor.
    pub(super) fn rematerialize_window(
        &mut self,
        canonical_items: &[TimelineItem],
        window: std::ops::Range<usize>,
        context: &DisplayProjectionContext,
    ) -> Vec<TimelineDiff> {
        self.window_revision = self.window_revision.saturating_add(1);
        let rebuilt = Self::from_canonical_window(canonical_items, window);
        self.slots = rebuilt.slots;
        self.gap_after = rebuilt.gap_after;
        self.canonical_len = rebuilt.canonical_len;
        self.render_display_items(context, false).0
    }

    pub(super) fn pending_items(&self) -> &[TimelineItem] {
        &self.pending_items
    }

    /// Mutate pending-send inputs in place (reply quote hydration) and
    /// reproject when anything changed.
    pub(super) fn overlay_pending_items(
        &mut self,
        overlay: impl FnOnce(&mut [TimelineItem]) -> bool,
        context: &DisplayProjectionContext,
    ) -> Vec<TimelineDiff> {
        if !overlay(&mut self.pending_items) {
            return Vec::new();
        }
        self.reproject(context)
    }

    pub(super) fn set_pending_inputs(
        &mut self,
        pending_items: Vec<TimelineItem>,
        suppressed_transaction_ids: HashSet<String>,
    ) {
        self.pending_items = pending_items;
        self.suppressed_transaction_ids = suppressed_transaction_ids;
    }

    pub(super) fn replace_pending(
        &mut self,
        pending_items: Vec<TimelineItem>,
        suppressed_transaction_ids: HashSet<String>,
        context: &DisplayProjectionContext,
    ) -> Vec<TimelineDiff> {
        self.set_pending_inputs(pending_items, suppressed_transaction_ids);
        self.render_display_items(context, false).0
    }
}

fn flush_pending_canonical_push_fronts(
    canonical_items: &mut Vec<TimelineItem>,
    pending_push_fronts: &mut Vec<TimelineItem>,
) {
    if pending_push_fronts.is_empty() {
        return;
    }
    pending_push_fronts.reverse();
    let prefix = std::mem::take(pending_push_fronts);
    canonical_items.splice(0..0, prefix);
}

/// Sparse weighted sequence for display membership. `Gap` compresses any
/// canonical-only run while subtree weights translate the next SDK index
/// without rescanning the bounded display or traversing/cloning the N-item
/// canonical history. SplitMix priorities give expected logarithmic split /
/// merge depth. Projection overhead is therefore expected
/// `O(W + B log(W + B) + D)` time and `O(W + B + D)` temporary space, where W
/// is represented pre-normalization membership, B is the SDK batch, and D is
/// the emitted display diff (`D = O(W)` for the private builder below). Room
/// live-edge W is hard-capped at `ROOM_REPLAY_INITIAL_ITEMS_MAX` (120).
///
/// This bound is deliberately only for projection. The existing canonical
/// `Vec<TimelineItem>` still pays its normal Vec costs for prefix/interior
/// Insert/Remove and scans a Reset payload once; none of those costs is hidden
/// in the projection counter or repeated as a projection scan per diff.
enum DisplayMembershipCell {
    /// A trimmed canonical run: a front insertion next to it stays hidden.
    Gap(usize),
    /// A policy-hidden run occupies no display row. It is not a trimmed prefix, so
    /// adjacency looks through it to the nearest `Gap` or `Slot`.
    Suppressed(usize),
    Slot(Arc<TimelineItem>),
}

impl DisplayMembershipCell {
    /// The hidden cell that stands for `item`.
    fn hidden(item: &TimelineItem) -> Self {
        if item_occupies_display_row(item) {
            Self::Gap(1)
        } else {
            Self::Suppressed(1)
        }
    }

    fn canonical_len(&self) -> usize {
        match self {
            Self::Gap(len) | Self::Suppressed(len) => *len,
            Self::Slot(_) => 1,
        }
    }

    /// Adjacency visibility: `None` for a transparent cell.
    fn opaque_visibility(&self) -> Option<bool> {
        match self {
            Self::Gap(_) => Some(false),
            Self::Suppressed(_) => None,
            Self::Slot(_) => Some(true),
        }
    }

    fn visible_len(&self) -> usize {
        usize::from(matches!(self, Self::Slot(_)))
    }

    /// A row hidden by the visibility policy consumes no display capacity.
    fn renderable_len(&self) -> usize {
        match self {
            Self::Gap(_) | Self::Suppressed(_) => 0,
            Self::Slot(item) => usize::from(item_occupies_display_row(item)),
        }
    }
}

type DisplayMembershipLink = Option<Box<DisplayMembershipNode>>;

struct DisplayMembershipNode {
    cell: DisplayMembershipCell,
    left: DisplayMembershipLink,
    right: DisplayMembershipLink,
    priority: u64,
    canonical_len: usize,
    visible_len: usize,
    renderable_len: usize,
    /// Visibility of the first / last non-`Suppressed` cell of the subtree.
    first_opaque: Option<bool>,
    last_opaque: Option<bool>,
}

struct PendingDisplayMembershipNode {
    cell: Option<DisplayMembershipCell>,
    left: Option<usize>,
    right: Option<usize>,
    priority: u64,
}

impl DisplayMembershipNode {
    fn new(cell: DisplayMembershipCell, priority: u64) -> Box<Self> {
        let canonical_len = cell.canonical_len();
        let visible_len = cell.visible_len();
        let renderable_len = cell.renderable_len();
        let opaque = cell.opaque_visibility();
        Box::new(Self {
            cell,
            left: None,
            right: None,
            priority,
            canonical_len,
            visible_len,
            renderable_len,
            first_opaque: opaque,
            last_opaque: opaque,
        })
    }

    fn refresh(&mut self) {
        self.canonical_len = display_membership_canonical_len(&self.left)
            .saturating_add(self.cell.canonical_len())
            .saturating_add(display_membership_canonical_len(&self.right));
        self.visible_len = display_membership_visible_len(&self.left)
            .saturating_add(self.cell.visible_len())
            .saturating_add(display_membership_visible_len(&self.right));
        self.renderable_len = display_membership_renderable_len(&self.left)
            .saturating_add(self.cell.renderable_len())
            .saturating_add(display_membership_renderable_len(&self.right));
        let opaque = self.cell.opaque_visibility();
        self.first_opaque = display_membership_first_opaque(&self.left)
            .or(opaque)
            .or(display_membership_first_opaque(&self.right));
        self.last_opaque = display_membership_last_opaque(&self.right)
            .or(opaque)
            .or(display_membership_last_opaque(&self.left));
    }
}

fn display_membership_first_opaque(link: &DisplayMembershipLink) -> Option<bool> {
    link.as_ref().and_then(|node| node.first_opaque)
}

fn display_membership_last_opaque(link: &DisplayMembershipLink) -> Option<bool> {
    link.as_ref().and_then(|node| node.last_opaque)
}

fn display_membership_canonical_len(link: &DisplayMembershipLink) -> usize {
    link.as_ref().map_or(0, |node| node.canonical_len)
}

fn display_membership_visible_len(link: &DisplayMembershipLink) -> usize {
    link.as_ref().map_or(0, |node| node.visible_len)
}

fn display_membership_renderable_len(link: &DisplayMembershipLink) -> usize {
    link.as_ref().map_or(0, |node| node.renderable_len)
}

struct DisplayMembershipRope {
    root: DisplayMembershipLink,
    next_seed: u64,
    /// Test-only count of visible payloads inspected while binding and
    /// materializing membership. Structural tree-node visits are deliberately
    /// excluded: this counter proves that payload normalization never rescans
    /// all W display rows for every diff; it is not a wall-clock complexity
    /// counter for the expected-logarithmic implicit treap.
    #[cfg(test)]
    display_payload_visits: usize,
    /// Deterministic test-only count of implicit-treap nodes traversed or
    /// constructed. Unlike payload visits, this exposes expected-logarithmic
    /// structural work for indexed batches without measuring wall-clock time.
    #[cfg(test)]
    structural_node_visits: usize,
}

impl DisplayMembershipRope {
    fn empty(display_payload_visits: usize) -> Self {
        #[cfg(not(test))]
        let _ = display_payload_visits;
        Self {
            root: None,
            next_seed: 1,
            #[cfg(test)]
            display_payload_visits,
            #[cfg(test)]
            structural_node_visits: 0,
        }
    }

    fn record_structural_node_visit(&mut self) {
        #[cfg(test)]
        {
            self.structural_node_visits = self.structural_node_visits.saturating_add(1);
        }
    }

    fn merge(
        &mut self,
        left: DisplayMembershipLink,
        right: DisplayMembershipLink,
    ) -> DisplayMembershipLink {
        match (left, right) {
            (None, right) => right,
            (left, None) => left,
            (Some(mut left), Some(mut right)) => {
                self.record_structural_node_visit();
                if left.priority >= right.priority {
                    left.right = self.merge(left.right.take(), Some(right));
                    left.refresh();
                    Some(left)
                } else {
                    right.left = self.merge(Some(left), right.left.take());
                    right.refresh();
                    Some(right)
                }
            }
        }
    }

    fn from_projection_state(
        canonical_len: usize,
        display_state: &mut DisplayProjectionState,
    ) -> (Self, bool) {
        let slots = std::mem::take(&mut display_state.slots);
        let payload_visits = slots.len();
        let mut cells = Vec::with_capacity(slots.len().saturating_mul(4).saturating_add(3));
        let mut cursor = 0;
        let mut ambiguous = false;
        // A skipped slot leaves its run's transparency unknown: keep it trimmed.
        let mut known = true;
        for slot in slots {
            if slot.canonical_index < cursor || slot.canonical_index >= canonical_len {
                ambiguous = true;
                known = false;
                continue;
            }
            let ends = if known {
                slot.gap_before
            } else {
                GapEnds::default()
            };
            Self::push_run(&mut cells, slot.canonical_index - cursor, ends);
            cells.push(DisplayMembershipCell::Slot(slot.item));
            cursor = slot.canonical_index + 1;
            known = true;
        }
        let tail = canonical_len.saturating_sub(cursor);
        let ends = if known {
            display_state.gap_after
        } else {
            GapEnds::default()
        };
        Self::push_run(&mut cells, tail, ends);
        (Self::from_cells(cells, payload_visits), ambiguous)
    }

    /// One unrepresented run, with its transparent ends as `Suppressed` cells.
    fn push_run(cells: &mut Vec<DisplayMembershipCell>, len: usize, ends: GapEnds) {
        let lead = ends.lead.min(len);
        if lead == len {
            cells.push(DisplayMembershipCell::Suppressed(len));
            return;
        }
        let trail = ends.trail.min(len - lead);
        cells.push(DisplayMembershipCell::Suppressed(lead));
        cells.push(DisplayMembershipCell::Gap(len - lead - trail));
        cells.push(DisplayMembershipCell::Suppressed(trail));
    }

    fn from_canonical_window(
        canonical_items: &[TimelineItem],
        window: std::ops::Range<usize>,
    ) -> Self {
        let start = window.start.min(canonical_items.len());
        let end = window.end.min(canonical_items.len()).max(start);
        let mut cells = Vec::with_capacity(end.saturating_sub(start).saturating_add(2));
        cells.push(DisplayMembershipCell::Gap(start));
        for item in canonical_items[start..end].iter().cloned() {
            cells.push(DisplayMembershipCell::Slot(Arc::new(item)));
        }
        cells.push(DisplayMembershipCell::Gap(canonical_items.len() - end));
        Self::from_cells(cells, end - start)
    }

    fn canonical_len(&self) -> usize {
        display_membership_canonical_len(&self.root)
    }

    fn visible_len(&self) -> usize {
        display_membership_visible_len(&self.root)
    }

    fn renderable_visible_len(&self) -> usize {
        display_membership_renderable_len(&self.root)
    }

    fn next_priority(&mut self) -> u64 {
        let mut value = self.next_seed;
        self.next_seed = self.next_seed.wrapping_add(1);
        value = value.wrapping_add(0x9e37_79b9_7f4a_7c15);
        value = (value ^ (value >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        value = (value ^ (value >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        value ^ (value >> 31)
    }

    fn node(&mut self, cell: DisplayMembershipCell) -> DisplayMembershipLink {
        self.record_structural_node_visit();
        Some(DisplayMembershipNode::new(cell, self.next_priority()))
    }

    /// Build the initial implicit treap in one Cartesian-tree pass. Repeated
    /// `merge` appends would add an avoidable `W log W` construction term.
    fn from_cells(cells: Vec<DisplayMembershipCell>, display_payload_visits: usize) -> Self {
        let mut rope = Self::empty(display_payload_visits);
        let mut pending = Vec::<PendingDisplayMembershipNode>::with_capacity(cells.len());
        let mut stack = Vec::<usize>::with_capacity(cells.len());
        for cell in cells {
            if matches!(
                cell,
                DisplayMembershipCell::Gap(0) | DisplayMembershipCell::Suppressed(0)
            ) {
                continue;
            }
            rope.record_structural_node_visit();
            let priority = rope.next_priority();
            let mut left = None;
            while stack
                .last()
                .is_some_and(|index| pending[*index].priority < priority)
            {
                left = stack.pop();
            }
            let index = pending.len();
            pending.push(PendingDisplayMembershipNode {
                cell: Some(cell),
                left,
                right: None,
                priority,
            });
            if let Some(parent) = stack.last().copied() {
                pending[parent].right = Some(index);
            }
            stack.push(index);
        }

        fn build(
            index: usize,
            pending: &mut [PendingDisplayMembershipNode],
        ) -> Box<DisplayMembershipNode> {
            let left = pending[index].left;
            let right = pending[index].right;
            let priority = pending[index].priority;
            let cell = pending[index]
                .cell
                .take()
                .expect("Cartesian membership node is materialized once");
            let mut node = DisplayMembershipNode::new(cell, priority);
            node.left = left.map(|child| build(child, pending));
            node.right = right.map(|child| build(child, pending));
            node.refresh();
            node
        }

        if let Some(root) = stack.first().copied() {
            rope.root = Some(build(root, &mut pending));
        }
        rope
    }

    fn split(
        &mut self,
        link: DisplayMembershipLink,
        index: usize,
    ) -> (DisplayMembershipLink, DisplayMembershipLink) {
        let Some(mut node) = link else {
            return (None, None);
        };
        self.record_structural_node_visit();
        let left_len = display_membership_canonical_len(&node.left);
        let cell_len = node.cell.canonical_len();
        if index < left_len {
            let (left, middle) = self.split(node.left.take(), index);
            node.left = middle;
            node.refresh();
            return (left, Some(node));
        }
        if index > left_len.saturating_add(cell_len) {
            let (middle, right) = self.split(
                node.right.take(),
                index.saturating_sub(left_len).saturating_sub(cell_len),
            );
            node.right = middle;
            node.refresh();
            return (Some(node), right);
        }
        if index == left_len {
            let left = node.left.take();
            node.refresh();
            return (left, Some(node));
        }
        if index == left_len.saturating_add(cell_len) {
            let right = node.right.take();
            node.refresh();
            return (Some(node), right);
        }

        let run = |len| match node.cell {
            DisplayMembershipCell::Gap(_) => DisplayMembershipCell::Gap(len),
            DisplayMembershipCell::Suppressed(_) => DisplayMembershipCell::Suppressed(len),
            DisplayMembershipCell::Slot(_) => {
                unreachable!("a visible slot cannot be split inside its unit length")
            }
        };
        let offset = index - left_len;
        let (left_run, right_run) = (run(offset), run(cell_len - offset));
        let left_gap = self.node(left_run);
        let right_gap = self.node(right_run);
        let left = self.merge(node.left.take(), left_gap);
        let right = self.merge(right_gap, node.right.take());
        (left, right)
    }

    fn split_root(&mut self, index: usize) -> (DisplayMembershipLink, DisplayMembershipLink) {
        let root = self.root.take();
        self.split(root, index)
    }

    fn insert(&mut self, index: usize, item: TimelineItem, include: Option<bool>) -> bool {
        if index > self.canonical_len() {
            return false;
        }
        let (left, right) = self.split_root(index);
        // #1443 adjacency, looking through #873/#1110 suppressed cells
        // (#1692): the nearest trimmed or displayed cell on each side decides.
        // With nothing but suppressed cells (or nothing) around, it is shown.
        let include = include.unwrap_or_else(|| {
            let before = display_membership_last_opaque(&left);
            let after = display_membership_first_opaque(&right);
            before == Some(true) || after == Some(true) || (before.is_none() && after.is_none())
        });
        let cell = if include {
            #[cfg(test)]
            {
                self.display_payload_visits = self.display_payload_visits.saturating_add(1);
            }
            DisplayMembershipCell::Slot(Arc::new(item))
        } else {
            DisplayMembershipCell::hidden(&item)
        };
        let middle = self.node(cell);
        let left = self.merge(left, middle);
        self.root = self.merge(left, right);
        true
    }

    fn split_one(
        &mut self,
        index: usize,
    ) -> Option<(
        DisplayMembershipLink,
        Box<DisplayMembershipNode>,
        DisplayMembershipLink,
    )> {
        if index >= self.canonical_len() {
            return None;
        }
        let (left, tail) = self.split_root(index);
        let (middle, right) = self.split(tail, 1);
        let middle = middle?;
        (middle.canonical_len == 1).then_some((left, middle, right))
    }

    fn set(&mut self, index: usize, item: TimelineItem, expected_render_id: &str) -> bool {
        let Some((left, mut middle, right)) = self.split_one(index) else {
            return false;
        };
        // A hidden cell follows its replacement: a row stays trimmed, an item
        // that no longer occupies a row becomes transparent.
        if !matches!(middle.cell, DisplayMembershipCell::Slot(_)) {
            middle.cell = DisplayMembershipCell::hidden(&item);
        }
        let valid = match &mut middle.cell {
            DisplayMembershipCell::Gap(_) | DisplayMembershipCell::Suppressed(_) => true,
            DisplayMembershipCell::Slot(old_item) => {
                #[cfg(test)]
                {
                    self.display_payload_visits = self.display_payload_visits.saturating_add(1);
                }
                let valid = timeline_item_render_id(old_item) == expected_render_id;
                *old_item = Arc::new(item);
                valid
            }
        };
        middle.refresh();
        let left = self.merge(left, Some(middle));
        self.root = self.merge(left, right);
        valid
    }

    fn remove(&mut self, index: usize, expected_render_id: &str) -> bool {
        let Some((left, middle, right)) = self.split_one(index) else {
            return false;
        };
        let valid = match middle.cell {
            DisplayMembershipCell::Gap(_) | DisplayMembershipCell::Suppressed(_) => true,
            DisplayMembershipCell::Slot(old_item) => {
                #[cfg(test)]
                {
                    self.display_payload_visits = self.display_payload_visits.saturating_add(1);
                }
                timeline_item_render_id(&old_item) == expected_render_id
            }
        };
        self.root = self.merge(left, right);
        valid
    }

    fn truncate(&mut self, length: usize) {
        let (left, _) = self.split_root(length.min(self.canonical_len()));
        self.root = left;
    }

    fn clear(&mut self) {
        self.root = None;
    }

    fn hide_first_visible(
        &mut self,
        link: &mut DisplayMembershipLink,
        remaining_slots: &mut usize,
        remaining_rows: &mut usize,
    ) {
        if (*remaining_slots == 0 && *remaining_rows == 0)
            || display_membership_visible_len(link) == 0
        {
            return;
        }
        let Some(node) = link.as_mut() else {
            return;
        };
        self.record_structural_node_visit();
        self.hide_first_visible(&mut node.left, remaining_slots, remaining_rows);
        if (*remaining_slots > 0 || *remaining_rows > 0)
            && let DisplayMembershipCell::Slot(item) = &node.cell
        {
            let renderable = node.cell.renderable_len() == 1;
            let hidden = DisplayMembershipCell::hidden(item);
            node.cell = hidden;
            *remaining_slots = remaining_slots.saturating_sub(1);
            if renderable {
                *remaining_rows = remaining_rows.saturating_sub(1);
            }
        }
        self.hide_first_visible(&mut node.right, remaining_slots, remaining_rows);
        node.refresh();
    }

    fn trim_to_live_edge(&mut self, max_items: Option<usize>) {
        let Some(max_items) = max_items else {
            return;
        };
        // Bound drawn rows and also cap hidden cursor slots.
        let mut excess_rows = self.renderable_visible_len().saturating_sub(max_items);
        let mut excess_slots = self
            .visible_len()
            .saturating_sub(max_items.saturating_mul(2));
        let mut root = self.root.take();
        self.hide_first_visible(&mut root, &mut excess_slots, &mut excess_rows);
        self.root = root;
    }

    /// Writes the slots back; the caller renders them.
    fn materialize(mut self, display_state: &mut DisplayProjectionState) -> (usize, usize) {
        let visible_len = self.visible_len();
        let mut slots = Vec::with_capacity(visible_len);
        let mut canonical_index = 0_usize;
        // The current unrepresented run: its transparent ends and whether it
        // holds a trimmed cell yet. Only the ends persist; a suppressed run
        // between two trimmed cells is kept as trimmed (conservative).
        let (mut lead, mut trail, mut trimmed) = (0_usize, 0_usize, false);
        let mut pending = Vec::new();
        let mut cursor = self.root.take();
        while cursor.is_some() || !pending.is_empty() {
            while let Some(mut node) = cursor {
                cursor = node.left.take();
                pending.push(node);
            }
            let mut node = pending.pop().expect("membership traversal has a node");
            self.record_structural_node_visit();
            match node.cell {
                DisplayMembershipCell::Gap(len) => {
                    canonical_index = canonical_index.saturating_add(len);
                    trail = 0;
                    trimmed |= len > 0;
                }
                DisplayMembershipCell::Suppressed(len) => {
                    canonical_index = canonical_index.saturating_add(len);
                    trail += len;
                    if !trimmed {
                        lead += len;
                    }
                }
                DisplayMembershipCell::Slot(item) => {
                    #[cfg(test)]
                    {
                        self.display_payload_visits = self.display_payload_visits.saturating_add(1);
                    }
                    slots.push(DisplayProjectionSlot {
                        canonical_index,
                        item,
                        gap_before: run_ends(lead, trail, trimmed),
                    });
                    canonical_index = canonical_index.saturating_add(1);
                    (lead, trail, trimmed) = (0, 0, false);
                }
            }
            cursor = node.right.take();
        }
        display_state.gap_after = run_ends(lead, trail, trimmed);
        display_state.slots = slots;
        display_state.canonical_len = canonical_index;
        #[cfg(test)]
        {
            (self.display_payload_visits, self.structural_node_visits)
        }
        #[cfg(not(test))]
        {
            (0, 0)
        }
    }
}

/// Without a trimmed cell the whole run is transparent (`lead == len`).
fn run_ends(lead: usize, trail: usize, trimmed: bool) -> GapEnds {
    GapEnds {
        lead,
        trail: if trimmed { trail } else { 0 },
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct DisplayProjectionContext {
    pub(super) room_window: bool,
    pub(super) viewport: TimelineViewportObservation,
    max_live_edge_items: Option<usize>,
    pub(super) include_append: bool,
    project_thread_roots: bool,
    pub(super) thread_roots: Vec<ThreadRootDisplayData>,
    /// #1846: the room's send authority for this projection. Empty for
    /// timelines that never render an outbound row.
    pub(super) send_states: SendStateAuthority,
    /// #2059: the session user and the account avatar the SDK knows for it, as
    /// one value because neither half is useful alone. The projection fills a
    /// self-authored row's missing sender avatar from here; no other sender ever
    /// takes it.
    pub(super) own_avatar: Option<(String, String)>,
}

impl DisplayProjectionContext {
    pub(super) fn for_timeline(
        kind: &TimelineKind,
        observation: &TimelineViewportObservation,
    ) -> Self {
        let bounded_live_edge = matches!(kind, TimelineKind::Room { .. }) && observation.at_bottom;
        Self {
            room_window: matches!(kind, TimelineKind::Room { .. }),
            viewport: observation.clone(),
            max_live_edge_items: bounded_live_edge.then_some(ROOM_REPLAY_INITIAL_ITEMS_MAX),
            include_append: true,
            project_thread_roots: matches!(kind, TimelineKind::Room { .. }),
            thread_roots: Vec::new(),
            send_states: SendStateAuthority::default(),
            own_avatar: None,
        }
    }

    /// #1846: the caller passes the actor's send table as it stands now. Every
    /// projection (window rebuild, replay, pending refresh, batch) re-derives
    /// from it, so no committed row can hold a resolved state back.
    pub(super) fn with_send_states(
        mut self,
        statuses: &HashMap<String, TimelineSendState>,
    ) -> Self {
        self.send_states = SendStateAuthority::new(statuses);
        self
    }

    /// #2059: the session user and its account avatar, for the self-authored
    /// rows the SDK left without a sender avatar.
    pub(super) fn with_own_avatar(
        mut self,
        own_user_id: Option<&str>,
        own_avatar_mxc_uri: Option<&str>,
    ) -> Self {
        self.own_avatar = own_user_id
            .zip(own_avatar_mxc_uri)
            .map(|(user_id, mxc_uri)| (user_id.to_owned(), mxc_uri.to_owned()));
        self
    }

    pub(super) fn with_thread_roots(mut self, thread_roots: Vec<ThreadRootDisplayData>) -> Self {
        self.thread_roots = thread_roots;
        self
    }

    #[cfg(test)]
    fn bounded_live_edge() -> Self {
        Self {
            room_window: false,
            viewport: TimelineViewportObservation::default(),
            max_live_edge_items: Some(ROOM_REPLAY_INITIAL_ITEMS_MAX),
            include_append: true,
            project_thread_roots: true,
            thread_roots: Vec::new(),
            send_states: SendStateAuthority::default(),
            own_avatar: None,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct DisplayProjectionBatch {
    pub(super) display_diffs: Vec<TimelineDiff>,
    used_reset_fallback: bool,
    #[cfg(test)]
    display_payload_visits: usize,
    #[cfg(test)]
    structural_node_visits: usize,
}

#[expect(
    clippy::too_many_arguments,
    reason = "pre-existing internal signature; grouping its inputs is a separate refactor"
)]
pub(super) fn commit_sdk_batch_for_generation<R>(
    timeline_actor_generations: &Arc<TimelineActorGenerationGate>,
    key: &TimelineKey,
    actor_generation: u64,
    canonical_items: &mut Vec<TimelineItem>,
    display_state: &mut DisplayProjectionState,
    canonical_diffs: &[TimelineDiff],
    context: &DisplayProjectionContext,
    publish: impl FnOnce(
        &TimelineActorGenerationLease,
        DisplayProjectionBatch,
        &[TimelineItem],
        &DisplayProjectionState,
    ) -> R,
) -> Option<R> {
    let lease = timeline_actor_generations.try_acquire(key, actor_generation)?;
    let projection = project_sdk_batch(canonical_items, display_state, canonical_diffs, context);
    Some(publish(&lease, projection, canonical_items, display_state))
}

fn project_sdk_batch(
    canonical_items: &mut Vec<TimelineItem>,
    display_state: &mut DisplayProjectionState,
    canonical_diffs: &[TimelineDiff],
    context: &DisplayProjectionContext,
) -> DisplayProjectionBatch {
    if context.room_window && !canonical_diffs.is_empty() {
        display_state.window_revision = display_state.window_revision.saturating_add(1);
    }
    let (mut membership, mut translation_ambiguous) =
        DisplayMembershipRope::from_projection_state(canonical_items.len(), display_state);
    let mut pending_push_fronts = Vec::new();

    let mut remaining = canonical_diffs;
    while let Some((diff, rest)) = remaining.split_first() {
        remaining = rest;
        if let TimelineDiff::PushFront { item } = diff {
            pending_push_fronts.push(item.clone());
            // #1443: `insert` decides visibility from boundary adjacency. The
            // bounded live edge still takes a page that extends a window already
            // reaching canonical 0 (a short room is at the bottom and near the
            // top at once), while a page behind an already trimmed prefix stays
            // hidden; the trim below keeps the cap.
            if !membership.insert(0, item.clone(), None) {
                translation_ambiguous = true;
            }
            membership.trim_to_live_edge(context.max_live_edge_items);
            continue;
        }
        flush_pending_canonical_push_fronts(canonical_items, &mut pending_push_fronts);
        match diff {
            TimelineDiff::PushFront { .. } => unreachable!("PushFront is batched above"),
            TimelineDiff::PushBack { item } => {
                let canonical_index = canonical_items.len();
                canonical_items.push(item.clone());
                if !membership.insert(canonical_index, item.clone(), Some(context.include_append)) {
                    translation_ambiguous = true;
                }
            }
            TimelineDiff::Insert { index, item } => {
                let old_len = canonical_items.len();
                let canonical_index = (*index).min(old_len);
                if *index > old_len {
                    translation_ambiguous = true;
                }
                canonical_items.insert(canonical_index, item.clone());
                // #1443: adjacency, not "any prepend", decides visibility.
                if !membership.insert(canonical_index, item.clone(), None) {
                    translation_ambiguous = true;
                }
            }
            TimelineDiff::Set { index, item } => {
                // Read the pre-batch owner before changing canonical state. A
                // Set may change render identity (notably Transaction -> Event).
                let Some(old_item) = canonical_items.get(*index) else {
                    translation_ambiguous = true;
                    continue;
                };
                let old_render_identity = timeline_item_render_id(old_item);
                canonical_items[*index] = item.clone();
                if !membership.set(*index, item.clone(), &old_render_identity) {
                    translation_ambiguous = true;
                }
            }
            TimelineDiff::Remove { index } => {
                // #2713: unloading history removes thousands of rows one by
                // one. The items move once for the whole run.
                let mut removed = RemovedRows::new(canonical_items.len());
                let more = rest.iter().map_while(|diff| match diff {
                    TimelineDiff::Remove { index } => Some(index),
                    _ => None,
                });
                for index in std::iter::once(index).chain(more) {
                    // Capture the removed canonical identity.
                    let Some(old_index) = removed.remove(*index) else {
                        translation_ambiguous = true;
                        continue;
                    };
                    let old_render_identity = timeline_item_render_id(&canonical_items[old_index]);
                    if !membership.remove(*index, &old_render_identity) {
                        translation_ambiguous = true;
                    }
                }
                let run = rest
                    .iter()
                    .take_while(|diff| matches!(diff, TimelineDiff::Remove { .. }))
                    .count();
                remaining = &rest[run..];
                removed.apply(canonical_items);
            }
            TimelineDiff::Truncate { length } => {
                if *length > canonical_items.len() {
                    translation_ambiguous = true;
                }
                canonical_items.truncate(*length);
                membership.truncate(*length);
            }
            TimelineDiff::Clear => {
                canonical_items.clear();
                membership.clear();
            }
            TimelineDiff::Reset { items } => {
                *canonical_items = items.clone();
                if context.room_window {
                    display_state.reset_bounded_slots(canonical_items, context);
                    let (rebuilt, ambiguous) = DisplayMembershipRope::from_projection_state(
                        canonical_items.len(),
                        display_state,
                    );
                    membership = rebuilt;
                    translation_ambiguous |= ambiguous;
                } else {
                    let start = context
                        .max_live_edge_items
                        .map(|max| live_edge_window_start(canonical_items, max))
                        .unwrap_or(0);
                    membership = DisplayMembershipRope::from_canonical_window(
                        canonical_items,
                        start..canonical_items.len(),
                    );
                }
            }
        }
        membership.trim_to_live_edge(context.max_live_edge_items);
    }

    flush_pending_canonical_push_fronts(canonical_items, &mut pending_push_fronts);
    if membership.canonical_len() != canonical_items.len() {
        translation_ambiguous = true;
    }
    let (display_payload_visits, structural_node_visits) = membership.materialize(display_state);
    #[cfg(not(test))]
    let _ = (display_payload_visits, structural_node_visits);
    display_state.bound_slots_after_batch(canonical_items, context);
    // The one render of the batch: until here `display_items` is still the
    // display the published diffs start from.
    let (display_diffs, used_reset_fallback) =
        display_state.render_display_items(context, translation_ambiguous);

    DisplayProjectionBatch {
        display_diffs,
        used_reset_fallback,
        #[cfg(test)]
        display_payload_visits,
        #[cfg(test)]
        structural_node_visits,
    }
}

/// A run of removals, resolved against the rows as they were before it.
struct RemovedRows {
    /// The ranges of rows that remain, in order.
    kept: Vec<std::ops::Range<usize>>,
}

impl RemovedRows {
    fn new(len: usize) -> Self {
        Self {
            kept: std::iter::once(0..len).collect(),
        }
    }

    /// Remove the row that is now at `index`, and return where it was.
    fn remove(&mut self, index: usize) -> Option<usize> {
        let mut start = 0;
        for at in 0..self.kept.len() {
            let range = self.kept[at].clone();
            if index < start + range.len() {
                let old_index = range.start + (index - start);
                let around = [range.start..old_index, old_index + 1..range.end];
                self.kept.splice(
                    at..=at,
                    around.into_iter().filter(|range| !range.is_empty()),
                );
                return Some(old_index);
            }
            start += range.len();
        }
        None
    }

    fn apply(self, items: &mut Vec<TimelineItem>) {
        let mut kept = self.kept.into_iter().peekable();
        let mut index = 0;
        items.retain(|_| {
            while kept.next_if(|range| range.end <= index).is_some() {}
            let keep = kept.peek().is_some_and(|range| range.contains(&index));
            index += 1;
            keep
        });
        // The unloaded history must not stay behind as spare capacity.
        if items.capacity() > 2 * items.len().max(MIN_RELEASED_CAPACITY) {
            items.shrink_to_fit();
        }
    }
}

/// A list this short isn't worth moving to release its spare capacity.
const MIN_RELEASED_CAPACITY: usize = 256;

/// #2267: merge `receipts` into a row's reader set, keeping one entry per user
/// with that user's newest receipt. A hidden row and the row above it must
/// not draw a reader twice.
fn extend_reader_set(target: &mut Vec<LiveReadReceipt>, receipts: Vec<LiveReadReceipt>) {
    for receipt in receipts {
        match target
            .iter_mut()
            .find(|existing| existing.user_id == receipt.user_id)
        {
            Some(existing) => {
                if receipt.timestamp_ms.unwrap_or_default()
                    >= existing.timestamp_ms.unwrap_or_default()
                {
                    *existing = receipt;
                }
            }
            None => target.push(receipt),
        }
    }
}

/// True when a canonical item occupies a displayed timeline row.
///
/// #873 sized display capacity in displayed rows; #1110 extends the same rule
/// to every reason the authoritative visibility policy hides a row. Counting a
/// suppressed row would let a run of technical updates evict real messages from
/// the bounded live-edge window.
pub(super) fn item_occupies_display_row(item: &TimelineItem) -> bool {
    !item.is_hidden
}

/// #1981: whether `items` (a published display window) shows `event_id` as a
/// row. A row is matched by the content event it renders.
pub(super) fn display_items_show_event(items: &[TimelineItem], event_id: &str) -> bool {
    items.iter().any(|item| {
        item_occupies_display_row(item)
            && match item
                .display_metadata
                .as_ref()
                .and_then(|metadata| metadata.content_event_id.as_deref())
            {
                Some(content_event_id) => content_event_id == event_id,
                None => matches!(
                    &item.id,
                    TimelineItemId::Event { event_id: id } if id == event_id
                ),
            }
    })
}

/// #873: first canonical index of the live-edge window.
///
/// Hidden technical rows do not consume the window budget.
pub(super) fn live_edge_window_start(items: &[TimelineItem], max_items: usize) -> usize {
    let mut rows = 0_usize;
    for index in (0..items.len()).rev() {
        if item_occupies_display_row(&items[index]) {
            if rows == max_items {
                return index + 1;
            }
            rows += 1;
        }
    }
    0
}

/// Diff program produced by the one projection builder. Keeping the wrapper's
/// field private prevents the validator from silently becoming a generic
/// arbitrary-diff interpreter: the builder emits its removals back to front and
/// then its inserts front to back, and the validator replays each such run in one
/// pass, so validation is `O(W + D)` rather than `O(W * D)`.
struct BuiltDisplayProjectionDiffs(Vec<TimelineDiff>);

fn finalize_display_projection_diffs(
    display_before: &[TimelineItem],
    display_after: &[&TimelineItem],
    translation_ambiguous: bool,
) -> (Vec<TimelineDiff>, bool) {
    let mut display_diffs = build_display_projection_diffs(display_before, display_after);
    let incrementally_valid = display_diffs.as_ref().is_some_and(|diffs| {
        validate_display_projection_diffs(display_before, diffs, display_after)
    });
    let used_reset_fallback = translation_ambiguous || !incrementally_valid;
    let display_diffs = if used_reset_fallback {
        record_display_projection_reset_fallback();
        vec![TimelineDiff::Reset {
            items: display_after.iter().copied().cloned().collect(),
        }]
    } else {
        display_diffs
            .take()
            .map(|built| built.0)
            .unwrap_or_default()
    };
    (display_diffs, used_reset_fallback)
}

fn build_display_projection_diffs(
    display_before: &[TimelineItem],
    display_after: &[&TimelineItem],
) -> Option<BuiltDisplayProjectionDiffs> {
    let unique_after = display_after
        .iter()
        .map(|item| timeline_item_render_id(item))
        .collect::<HashSet<_>>();
    if unique_after.len() != display_after.len() {
        return None;
    }
    if display_after.is_empty() {
        return Some(BuiltDisplayProjectionDiffs(
            (!display_before.is_empty())
                .then_some(TimelineDiff::Clear)
                .into_iter()
                .collect(),
        ));
    }

    let common_limit = display_before.len().min(display_after.len());
    let prefix_len = display_before
        .iter()
        .zip(display_after)
        .take_while(|(before, after)| same_row(before, after))
        .count();
    let suffix_len = display_before[prefix_len..]
        .iter()
        .rev()
        .zip(display_after[prefix_len..].iter().rev())
        .take(common_limit.saturating_sub(prefix_len))
        .take_while(|(before, after)| same_row(before, after))
        .count();
    let before_middle_end = display_before.len() - suffix_len;
    let after_middle_end = display_after.len() - suffix_len;
    let before_middle = &display_before[prefix_len..before_middle_end];
    let after_middle = &display_after[prefix_len..after_middle_end];
    let mut diffs = Vec::new();

    let before_ids = before_middle
        .iter()
        .map(timeline_item_render_id)
        .collect::<HashSet<_>>();
    let positional_sets_are_safe = before_middle.len() == after_middle.len()
        && before_middle
            .iter()
            .zip(after_middle)
            .all(|(before, after)| {
                timeline_item_render_id(before) == timeline_item_render_id(after)
                    || !before_ids.contains(&timeline_item_render_id(after))
            });
    if positional_sets_are_safe {
        for (offset, (before, after)) in before_middle.iter().zip(after_middle).enumerate() {
            if !same_row(before, after) {
                diffs.push(TimelineDiff::Set {
                    index: prefix_len + offset,
                    item: (*after).clone(),
                });
            }
        }
        return Some(BuiltDisplayProjectionDiffs(diffs));
    }

    // Identity movement cannot use positional Set: the desktop's duplicate
    // defense would update the existing owner instead of moving it. Keep the
    // most rows that are still in order, so that distant changes do not copy the
    // rows between them, and remove/insert only around those.
    let before_index_by_id = before_middle
        .iter()
        .enumerate()
        .map(|(index, item)| (timeline_item_render_id(item), index))
        .collect::<HashMap<_, _>>();
    let kept = longest_kept_order(after_middle.iter().map(|item| {
        before_index_by_id
            .get(&timeline_item_render_id(item))
            .copied()
    }));
    // Back to front, so that a removal does not shift the ones after it.
    let mut end = before_middle.len();
    for start in kept.iter().rev().map(|(before, _)| before + 1).chain([0]) {
        diffs.extend((start..end).map(|_| TimelineDiff::Remove {
            index: prefix_len + start,
        }));
        end = start.saturating_sub(1);
    }
    // Front to back, so that each index is already the final one.
    let mut kept_rows = kept.iter().peekable();
    for (offset, item) in after_middle.iter().enumerate() {
        if kept_rows.next_if(|(_, after)| *after == offset).is_none() {
            diffs.push(TimelineDiff::Insert {
                index: prefix_len + offset,
                item: (*item).clone(),
            });
        }
    }
    for (before, after) in kept {
        if !same_row(&before_middle[before], after_middle[after]) {
            diffs.push(TimelineDiff::Set {
                index: prefix_len + after,
                item: after_middle[after].clone(),
            });
        }
    }
    Some(BuiltDisplayProjectionDiffs(diffs))
}

/// The most rows that can stay where they are, as `(before, after)` indices in
/// order: the longest increasing subsequence of the previous indices. A new row
/// has none.
fn longest_kept_order(before_indices: impl Iterator<Item = Option<usize>>) -> Vec<(usize, usize)> {
    // `ends[n]` is the row with the lowest previous index that ends an ordered
    // choice of `n + 1` rows; `previous` links each row to the one before it.
    let mut ends: Vec<(usize, usize)> = Vec::new();
    let mut previous = Vec::new();
    for (after, before) in before_indices.enumerate() {
        let Some(before) = before else {
            previous.push(None);
            continue;
        };
        let length = ends.partition_point(|(end, _)| *end < before);
        previous.push(length.checked_sub(1).map(|shorter| ends[shorter]));
        match ends.get_mut(length) {
            Some(end) => *end = (before, after),
            None => ends.push((before, after)),
        }
    }
    let mut kept = std::iter::successors(ends.last().copied(), |(_, after)| previous[*after])
        .collect::<Vec<_>>();
    kept.reverse();
    kept
}

/// A row a batch left alone is the same row in memory, so its payload is not
/// compared again.
fn same_row(before: &TimelineItem, after: &TimelineItem) -> bool {
    std::ptr::eq(before, after) || before == after
}

/// Replays the diffs over borrowed rows: nothing is copied.
fn validate_display_projection_diffs(
    display_before: &[TimelineItem],
    diffs: &BuiltDisplayProjectionDiffs,
    expected_after: &[&TimelineItem],
) -> bool {
    let diffs = &diffs.0;
    let mut items = display_before.iter().collect::<Vec<_>>();
    let mut index_by_id = items
        .iter()
        .enumerate()
        .map(|(index, item)| (timeline_item_render_id(item), index))
        .collect::<HashMap<_, _>>();
    let mut cursor = 0;
    while cursor < diffs.len() {
        match &diffs[cursor] {
            TimelineDiff::PushFront { .. } => {
                let mut prefix = Vec::new();
                let mut prefix_ids = HashSet::new();
                while let Some(TimelineDiff::PushFront { item }) = diffs.get(cursor + prefix.len())
                {
                    let item_id = timeline_item_render_id(item);
                    if index_by_id.contains_key(&item_id) || !prefix_ids.insert(item_id) {
                        return false;
                    }
                    prefix.push(item);
                }
                cursor += prefix.len();
                prefix.reverse();
                items.splice(0..0, prefix);
                rebuild_display_projection_index(&items, &mut index_by_id);
            }
            TimelineDiff::PushBack { .. } => {
                let start = items.len();
                while let Some(TimelineDiff::PushBack { item }) = diffs.get(cursor) {
                    let item_id = timeline_item_render_id(item);
                    if index_by_id.contains_key(&item_id) {
                        return false;
                    }
                    index_by_id.insert(item_id, items.len());
                    items.push(item);
                    cursor += 1;
                }
                if items.len() == start {
                    return false;
                }
            }
            TimelineDiff::Insert { .. } => {
                // One pass over a run of ascending inserts.
                let mut rest = std::mem::take(&mut items).into_iter();
                let mut inserted_ids = HashSet::new();
                while let Some(TimelineDiff::Insert { index, item }) = diffs.get(cursor) {
                    let Some(kept) = index.checked_sub(items.len()) else {
                        break;
                    };
                    items.extend(rest.by_ref().take(kept));
                    let item_id = timeline_item_render_id(item);
                    if items.len() != *index
                        || index_by_id.contains_key(&item_id)
                        || !inserted_ids.insert(item_id)
                    {
                        return false;
                    }
                    items.push(item);
                    cursor += 1;
                }
                items.extend(rest);
                rebuild_display_projection_index(&items, &mut index_by_id);
            }
            TimelineDiff::Set { index, item } => {
                if *index >= items.len() {
                    return false;
                }
                let item_id = timeline_item_render_id(item);
                let target_index = index_by_id
                    .get(&item_id)
                    .copied()
                    .filter(|existing_index| *existing_index != *index)
                    .unwrap_or(*index);
                let old_id = timeline_item_render_id(items[target_index]);
                items[target_index] = item;
                if index_by_id.get(&old_id) == Some(&target_index) {
                    index_by_id.remove(&old_id);
                }
                index_by_id.insert(item_id, target_index);
                cursor += 1;
            }
            TimelineDiff::Remove { .. } => {
                // One pass over a run of descending removals: `behind` holds
                // the rows after the last removed one, nearest last.
                let mut behind = Vec::new();
                while let Some(TimelineDiff::Remove { index }) = diffs.get(cursor) {
                    if *index > items.len() && !behind.is_empty() {
                        break;
                    }
                    if *index < items.len() {
                        behind.extend(items.drain(*index..).rev());
                    }
                    if *index != items.len() || behind.pop().is_none() {
                        return false;
                    }
                    cursor += 1;
                }
                items.extend(behind.into_iter().rev());
                rebuild_display_projection_index(&items, &mut index_by_id);
            }
            TimelineDiff::Truncate { length } => {
                if *length > items.len() {
                    return false;
                }
                items.truncate(*length);
                cursor += 1;
                rebuild_display_projection_index(&items, &mut index_by_id);
            }
            TimelineDiff::Clear => {
                items.clear();
                index_by_id.clear();
                cursor += 1;
            }
            TimelineDiff::Reset { items: reset_items } => {
                let mut seen = HashSet::new();
                items = reset_items
                    .iter()
                    .filter(|item| seen.insert(timeline_item_render_id(item)))
                    .collect();
                cursor += 1;
                rebuild_display_projection_index(&items, &mut index_by_id);
            }
        }
    }
    items.len() == expected_after.len()
        && items
            .iter()
            .zip(expected_after)
            .all(|(item, expected)| same_row(item, expected))
}

fn rebuild_display_projection_index(
    items: &[&TimelineItem],
    index_by_id: &mut HashMap<String, usize>,
) {
    index_by_id.clear();
    index_by_id.extend(
        items
            .iter()
            .enumerate()
            .map(|(index, item)| (timeline_item_render_id(item), index)),
    );
}

fn record_display_projection_reset_fallback() {
    let fallback_count = DISPLAY_PROJECTION_RESET_FALLBACKS.fetch_add(1, Ordering::Relaxed) + 1;
    koushi_diagnostics::record(
        DiagnosticEvent::new(
            DiagnosticLevel::Warn,
            "core.timeline_display_projection",
            "reset_fallback",
        )
        .field(DiagnosticField::count(
            "display_projection_reset_fallbacks",
            fallback_count,
        )),
    );
}

/// Applies an SDK/Core diff batch to an item list: the compact desktop-model
/// oracle of the tests.
#[cfg(test)]
pub(super) fn apply_timeline_diffs_to_items(items: &mut Vec<TimelineItem>, diffs: &[TimelineDiff]) {
    for diff in diffs {
        match diff {
            TimelineDiff::PushFront { item } => items.insert(0, item.clone()),
            TimelineDiff::PushBack { item } => items.push(item.clone()),
            TimelineDiff::Insert { index, item } => {
                let index = (*index).min(items.len());
                items.insert(index, item.clone());
            }
            TimelineDiff::Set { index, item } => {
                if let Some(slot) = items.get_mut(*index) {
                    *slot = item.clone();
                }
            }
            TimelineDiff::Remove { index } => {
                if *index < items.len() {
                    items.remove(*index);
                }
            }
            TimelineDiff::Truncate { length } => {
                items.truncate(*length);
            }
            TimelineDiff::Clear => {
                items.clear();
            }
            TimelineDiff::Reset { items: reset_items } => {
                *items = reset_items.clone();
            }
        }
    }
}

/// Applies the same render-identity normalization used by the desktop
/// TimelineStore. A bounded replay can overlap later scrollback diffs, so this
/// mirror must not retain duplicate event, transaction, or synthetic rows that
/// the display projection receives.
#[cfg(test)]
pub(super) fn apply_timeline_diffs_to_display_items(
    items: &mut Vec<TimelineItem>,
    diffs: &[TimelineDiff],
) {
    for diff in diffs {
        match diff {
            TimelineDiff::PushFront { item } => insert_display_timeline_item(items, item, 0),
            TimelineDiff::PushBack { item } => {
                insert_display_timeline_item(items, item, items.len())
            }
            TimelineDiff::Insert { index, item } => {
                insert_display_timeline_item(items, item, (*index).min(items.len()))
            }
            TimelineDiff::Set { index, item } => set_display_timeline_item(items, *index, item),
            TimelineDiff::Remove { index } => {
                if *index < items.len() {
                    items.remove(*index);
                }
            }
            TimelineDiff::Truncate { length } => items.truncate(*length),
            TimelineDiff::Clear => items.clear(),
            TimelineDiff::Reset { items: reset_items } => {
                *items = normalize_display_timeline_items(reset_items);
            }
        }
    }
}

/// Applies actor-originated item revisions to the bounded display mirror.
///
/// The local `Set` index names an exact owner in the actor's canonical
/// `navigation_items`. The bounded display mirror retains that canonical index
/// on every pre-normalization slot, so duplicate render identities cannot make
/// us revise the wrong owner. An owner outside the bounded window is omitted;
/// replay reconciliation refreshes it separately from canonical state.
pub(super) fn apply_non_sdk_item_set_diffs_to_display_items(
    display_projection: &mut DisplayProjectionState,
    diffs: &[TimelineDiff],
    context: &DisplayProjectionContext,
) -> Vec<TimelineDiff> {
    for diff in diffs {
        let TimelineDiff::Set { index, item } = diff else {
            continue;
        };
        if let Some(existing) = display_projection
            .slots
            .iter_mut()
            .find(|slot| slot.canonical_index == *index)
        {
            existing.item = Arc::new(item.clone());
        }
    }
    display_projection.render_display_items(context, false).0
}

#[cfg(test)]
fn insert_display_timeline_item(items: &mut Vec<TimelineItem>, item: &TimelineItem, index: usize) {
    let item_id = timeline_item_render_id(item);
    if items
        .iter()
        .any(|existing| timeline_item_render_id(existing) == item_id)
    {
        return;
    }
    items.insert(index.min(items.len()), item.clone());
}

#[cfg(test)]
fn set_display_timeline_item(items: &mut [TimelineItem], index: usize, item: &TimelineItem) {
    if index >= items.len() {
        return;
    }
    let item_id = timeline_item_render_id(item);
    if let Some(existing_index) = items
        .iter()
        .position(|existing| timeline_item_render_id(existing) == item_id)
        && existing_index != index
    {
        // The TypeScript store updates the existing rendered row for a Set
        // aimed at an overlapping Core slot; it does not replace the item at
        // the raw index or move later live-edge rows.
        items[existing_index] = item.clone();
        return;
    }
    items[index] = item.clone();
}

#[cfg(test)]
fn normalize_display_timeline_items(items: &[TimelineItem]) -> Vec<TimelineItem> {
    let mut seen = HashSet::new();
    items
        .iter()
        .filter(|item| seen.insert(timeline_item_render_id(item)))
        .cloned()
        .collect()
}

/// Matches `timelineItemDomId` in the TypeScript TimelineStore exactly.
fn timeline_item_render_id(item: &TimelineItem) -> String {
    if let Some(metadata) = &item.display_metadata {
        return metadata.row_id.clone();
    }
    match &item.id {
        TimelineItemId::Event { event_id } => event_id.clone(),
        TimelineItemId::Transaction { transaction_id } => format!("txn:{transaction_id}"),
        TimelineItemId::Synthetic { synthetic_id } => format!("syn:{synthetic_id}"),
    }
}

mod rows;
#[cfg(test)]
pub(super) use rows::NOTICE_GROUP_MAX_GAP_MS;

#[cfg(test)]
mod issue_1110_tests;
#[cfg(test)]
mod issue_1141_tests;
#[cfg(test)]
mod tests;

#[cfg(test)]
mod thread_refresh_tests;

#[cfg(test)]
#[path = "display_projection/window_tests.rs"]
mod window_tests;

#[path = "display_projection/bounded_window.rs"]
mod bounded_window;
#[cfg(test)]
#[path = "display_projection/bounded_window_tests.rs"]
mod bounded_window_tests;

#[cfg(test)]
#[path = "display_projection/bounded_visibility_tests.rs"]
mod bounded_visibility_tests;

#[cfg(test)]
#[path = "display_projection/issue_1692_tests.rs"]
mod issue_1692_tests;

#[cfg(test)]
#[path = "display_projection/issue_1981_tests.rs"]
mod issue_1981_tests;

#[cfg(test)]
#[path = "display_projection/issue_2041_tests.rs"]
mod issue_2041_tests;

#[cfg(test)]
#[path = "display_projection/own_avatar_tests.rs"]
mod own_avatar_tests;

#[cfg(test)]
#[path = "display_projection/send_state_tests.rs"]
mod send_state_tests;

#[cfg(test)]
#[path = "display_projection/thread_root_live_item_tests.rs"]
mod thread_root_live_item_tests;

#[cfg(test)]
#[path = "display_projection/markdown_version_tests.rs"]
mod markdown_version_tests;

#[cfg(test)]
mod thread_copy_tests;
