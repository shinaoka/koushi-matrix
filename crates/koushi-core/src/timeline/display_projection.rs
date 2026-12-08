use std::collections::{HashMap, HashSet};
use std::sync::{Arc, atomic::Ordering};

use koushi_diagnostics::{DiagnosticEvent, DiagnosticField, DiagnosticLevel};

use crate::threads_list::ThreadRootDisplayData;
use koushi_protocol::event::{
    TimelineDiff, TimelineDisplayKind, TimelineDisplayMetadata, TimelineItem, TimelineItemId,
    TimelineMessageKind, TimelineNoticeI18nKey, TimelineSendState, TimelineViewportObservation,
};
use koushi_protocol::ids::{TimelineKey, TimelineKind};
use koushi_state::{
    AvatarImage, AvatarThumbnailState, LiveEventReceipts, LiveReadReceipt, TimelineThreadRootOrder,
};

// BEGIN GENERATED SIBLING IMPORTS
use super::item_projection::SendStateAuthority;
use super::navigation::{
    DISPLAY_PROJECTION_RESET_FALLBACKS, ROOM_REPLAY_INITIAL_ITEMS_MAX, TimelineActorGenerationGate,
    TimelineActorGenerationLease,
};
// END GENERATED SIBLING IMPORTS

use super::item_projection::timeline_item_event_id;

#[derive(Clone, Debug, Eq, PartialEq)]

struct DisplayProjectionSlot {
    canonical_index: usize,
    item: TimelineItem,
    /// The canonical run between the previous slot (or canonical 0) and this
    /// one.
    gap_before: GapEnds,
}

/// #1692: how much of an unrepresented canonical run, counted from each end,
/// holds only items that occupy no display row (suppressed thread replies and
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
    /// Canonical length the slots were last aligned with. #1657: thread roots
    /// whose activity lies past the window end appear only at the live end.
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
                item,
                gap_before: GapEnds::default(),
            })
            .collect::<Vec<_>>();
        let display_items = normalize_display_projection_slots(&slots)
            .iter()
            .filter_map(decorate_event_item)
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
    /// Under `LatestReply` the projection draws a thread root at its latest
    /// reply's position and hides that reply, so a receipt sitting on the reply
    /// belongs to the root row: the renderer reads a row's readers under its
    /// `content_event_id` and never looks a hidden row up. #2267 extends the
    /// same rule to every row the visibility policy hides (a redacted message
    /// with "Hide deleted messages" on, an ignored sender): its readers are
    /// published under the nearest earlier row that is actually drawn. Thread
    /// and focused projections draw no moved root, so their scoped receipts stay
    /// keyed by their own event (#1255).
    pub(super) fn receipts_by_representing_row(
        &self,
        receipts_by_event: Vec<LiveEventReceipts>,
    ) -> Vec<LiveEventReceipts> {
        let mut by_row = std::collections::BTreeMap::<String, Vec<_>>::new();
        for entry in receipts_by_event {
            let (row_event_id, _) = self.receipt_row(&entry.event_id);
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

    /// #1783: The row that publishes `event_id`'s receipts: its content event
    /// id, and the hidden reply a moved thread root row stands for.
    ///
    /// The event's own id is returned for every event that is its own drawn row.
    /// #2267: an event whose row the visibility policy hides is represented by
    /// the nearest earlier row that is drawn, because a hidden row draws nothing
    /// and the renderer never looks it up. The event's own id is kept when that
    /// row is not in the display window at all.
    pub(super) fn receipt_row<'a>(&'a self, event_id: &'a str) -> (&'a str, Option<&'a str>) {
        if let Some((row_event_id, activity_event_id)) = self.moved_thread_root_row(event_id) {
            if self.hidden_row_index(row_event_id).is_some() {
                // #2267: the root the row stands for is hidden, so that row
                // draws nothing either.
                return self
                    .earlier_drawn_row(row_event_id)
                    .unwrap_or((row_event_id, None));
            }
            return (row_event_id, Some(activity_event_id));
        }
        if self.hidden_row_index(event_id).is_some() {
            return self.earlier_drawn_row(event_id).unwrap_or((event_id, None));
        }
        (event_id, None)
    }

    /// #2342: every moved thread root row's content event id with the hidden
    /// reply it stands for. Compared before and after a projection commit, a
    /// root whose reply changed has a reader set the receipt endpoints alone
    /// do not republish.
    pub(super) fn moved_thread_root_partners(&self) -> std::collections::HashMap<String, String> {
        self.display_items
            .iter()
            .filter_map(|item| {
                let metadata = item.display_metadata.as_ref()?;
                let content = metadata.content_event_id.as_deref()?;
                let activity = metadata.activity_event_id.as_deref()?;
                (content != activity).then(|| (content.to_owned(), activity.to_owned()))
            })
            .collect()
    }

    /// #1783: the event id a moved thread root row stands for, with its hidden
    /// latest reply, when `event_id` is either half of that pair.
    fn moved_thread_root_row<'a>(&'a self, event_id: &'a str) -> Option<(&'a str, &'a str)> {
        self.display_items.iter().find_map(|item| {
            let metadata = item.display_metadata.as_ref()?;
            let content_event_id = metadata.content_event_id.as_deref()?;
            let activity_event_id = metadata.activity_event_id.as_deref()?;
            (content_event_id != activity_event_id
                && (content_event_id == event_id || activity_event_id == event_id))
                .then_some((content_event_id, activity_event_id))
        })
    }

    /// #2267: every event whose receipts publish under `row_event_id`'s row,
    /// that row itself included: the row's content event, a moved thread root's
    /// hidden latest reply, and the policy-hidden rows that re-key onto it (the
    /// run of hidden rows following it, up to the next drawn row). A drawn row
    /// carries those readers, so a batch that touches only one of those
    /// endpoints must still republish the row's whole reader set.
    pub(super) fn receipt_row_sources(&self, row_event_id: &str) -> Vec<String> {
        let Some(index) = self.row_index(row_event_id) else {
            return Vec::new();
        };
        // A hidden row publishes nothing under its own id: its readers were
        // re-keyed onto the drawn row above it.
        if self.display_items[index].is_hidden {
            return Vec::new();
        }
        let mut sources = Vec::new();
        for (offset, item) in self.display_items[index..].iter().enumerate() {
            // The row itself, then the hidden rows it stands for, up to the next
            // drawn row. A suppressed thread reply keeps its own receipts (#1255).
            if offset > 0 && (!item.is_hidden || item.thread_root.is_some()) {
                break;
            }
            let Some(metadata) = item.display_metadata.as_ref() else {
                continue;
            };
            for candidate in [&metadata.content_event_id, &metadata.activity_event_id] {
                let Some(event_id) = candidate.as_ref() else {
                    continue;
                };
                if !sources.contains(event_id) {
                    sources.push(event_id.clone());
                }
            }
        }
        sources
    }

    /// Position of the row that renders `event_id`: its content event id, or a
    /// moved thread root's hidden latest reply.
    fn row_index(&self, event_id: &str) -> Option<usize> {
        self.display_items.iter().position(|item| {
            let Some(metadata) = item.display_metadata.as_ref() else {
                return false;
            };
            metadata.content_event_id.as_deref() == Some(event_id)
                || metadata.activity_event_id.as_deref() == Some(event_id)
        })
    }

    /// Position of the row that renders `event_id` when the display policy hides
    /// it. A suppressed thread reply is not hidden by the policy and keeps its
    /// own receipts (#1255).
    fn hidden_row_index(&self, event_id: &str) -> Option<usize> {
        self.row_index(event_id)
            .filter(|index| self.display_items[*index].is_hidden)
    }

    /// #2267: the nearest row before `event_id`'s own row that is drawn, as
    /// `(content event id, None)`. Rows that belong to no event (a pending send)
    /// are skipped: a receipt cannot be published under them.
    fn earlier_drawn_row<'a>(&'a self, event_id: &'a str) -> Option<(&'a str, Option<&'a str>)> {
        let index = self.row_index(event_id)?;
        self.display_items
            .get(..index)?
            .iter()
            .rev()
            .filter(|item| item_occupies_display_row(item))
            .find_map(|item| {
                let content_event_id = item
                    .display_metadata
                    .as_ref()?
                    .content_event_id
                    .as_deref()?;
                Some((content_event_id, None))
            })
    }

    pub(super) fn reproject(&mut self, context: &DisplayProjectionContext) -> Vec<TimelineDiff> {
        let before = self.display_items.clone();
        self.display_items = project_display_items(self, context);
        finalize_display_projection_diffs(&before, &self.display_items, false).0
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
        let before = self.display_items.clone();
        let range = self.canonical_window_range(canonical.len());
        // Existing owners get capacity before previously unrepresented roots.
        // Only indices are retained while scanning the sparse canonical span.
        let mut replies = HashMap::<String, usize>::new();
        let mut ordinary = std::collections::BTreeSet::new();
        for slot in &self.slots {
            if slot.canonical_index >= canonical.len() {
                continue;
            }
            if let Some(root) = canonical[slot.canonical_index].thread_root.as_ref() {
                replies.insert(root.clone(), slot.canonical_index);
            } else {
                ordinary.insert(slot.canonical_index);
            }
        }
        let cursor = range
            .end
            .checked_sub(1)
            .filter(|index| canonical[*index].is_hidden || canonical[*index].thread_root.is_some());
        for (index, item) in canonical
            .iter()
            .enumerate()
            .take(range.end)
            .skip(range.start)
        {
            if let Some(root) = item.thread_root.as_ref()
                && replies.contains_key(root)
                && !item.is_hidden
            {
                replies.insert(root.clone(), index);
            }
        }
        if let Some(index) = cursor {
            ordinary.remove(&index);
        }
        let cursor_extra =
            usize::from(cursor.is_some_and(|index| !replies.values().any(|owner| *owner == index)));
        let row_budget = 240usize.saturating_sub(replies.len() + cursor_extra);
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
        selected.extend(replies.into_values());
        if let Some(index) = cursor {
            selected.insert(index);
        }
        self.slots = selected
            .into_iter()
            .take(240)
            .map(|canonical_index| DisplayProjectionSlot {
                canonical_index,
                item: canonical[canonical_index].clone(),
                gap_before: GapEnds::default(),
            })
            .collect();
        self.refresh_gap_ends(canonical);
        self.canonical_len = canonical.len();
        self.window_revision = self.window_revision.saturating_add(1);
        self.display_items = project_display_items(self, context);
        finalize_display_projection_diffs(&before, &self.display_items, false).0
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
        let before = self.display_items.clone();
        self.window_revision = self.window_revision.saturating_add(1);
        let rebuilt = Self::from_canonical_window(canonical_items, window);
        self.slots = rebuilt.slots;
        self.gap_after = rebuilt.gap_after;
        self.canonical_len = rebuilt.canonical_len;
        self.display_items = project_display_items(self, context);
        finalize_display_projection_diffs(&before, &self.display_items, false).0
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
        let before = self.display_items.clone();
        self.set_pending_inputs(pending_items, suppressed_transaction_ids);
        self.display_items = project_display_items(self, context);
        finalize_display_projection_diffs(&before, &self.display_items, false).0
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
#[expect(
    clippy::large_enum_variant,
    reason = "cells already live in boxed treap nodes over a window capped at 120 items; boxing Slot would add a second allocation per visible item"
)]
enum DisplayMembershipCell {
    /// A trimmed canonical run: a front insertion next to it stays hidden.
    Gap(usize),
    /// #1692: a hidden run that occupies no display row (a reply suppressed by
    /// #873, a hidden technical event). It is not a trimmed prefix, so
    /// adjacency looks through it to the nearest `Gap` or `Slot`.
    Suppressed(usize),
    Slot(TimelineItem),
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

    /// #873 / #1110: a visible slot that becomes a displayed row. Thread
    /// replies are suppressed by the projection and the authoritative
    /// visibility policy hides bodyless technical events and ignored senders,
    /// so none of them may consume display capacity.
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

/// In-order walk over visible reply slots, as `(canonical_index, thread_root)`.
fn collect_reply_slots(
    link: &DisplayMembershipLink,
    canonical_index: &mut usize,
    replies: &mut Vec<(usize, String)>,
) {
    let Some(node) = link else {
        return;
    };
    // Hidden runs hold no reply slot; skip them by weight.
    if node.visible_len == 0 {
        *canonical_index = canonical_index.saturating_add(node.canonical_len);
        return;
    }
    collect_reply_slots(&node.left, canonical_index, replies);
    match &node.cell {
        DisplayMembershipCell::Gap(len) | DisplayMembershipCell::Suppressed(len) => {
            *canonical_index = canonical_index.saturating_add(*len)
        }
        DisplayMembershipCell::Slot(item) => {
            if let Some(root_event_id) = item.thread_root.as_deref() {
                replies.push((*canonical_index, root_event_id.to_owned()));
            }
            *canonical_index = canonical_index.saturating_add(1);
        }
    }
    collect_reply_slots(&node.right, canonical_index, replies);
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
            cells.push(DisplayMembershipCell::Slot(item));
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
            DisplayMembershipCell::Slot(item)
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
                *old_item = item;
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

    /// #873: keep only the newest visible reply of each thread root.
    ///
    /// `LatestReply` thread placement reads the latest reply's canonical index
    /// from inside the window, so one reply slot per root has to stay. The older
    /// ones render nothing and only consume the bounded window, which is how a
    /// busy thread used to evict the room's ordinary history.
    fn retain_newest_reply_per_root(&mut self) {
        let mut replies = Vec::<(usize, String)>::new();
        let mut canonical_index = 0_usize;
        collect_reply_slots(&self.root, &mut canonical_index, &mut replies);
        if replies.len() < 2 {
            return;
        }
        let mut newest = HashMap::<String, usize>::new();
        for (ordinal, (_, root_event_id)) in replies.iter().enumerate() {
            newest.insert(root_event_id.clone(), ordinal);
        }
        let stale = replies
            .iter()
            .enumerate()
            .filter(|(ordinal, (_, root_event_id))| {
                newest.get(root_event_id.as_str()) != Some(ordinal)
            })
            .map(|(_, (canonical_index, _))| *canonical_index)
            .collect::<Vec<_>>();
        for canonical_index in stale {
            self.hide_at(canonical_index);
        }
    }

    fn hide_at(&mut self, index: usize) {
        let Some((left, mut middle, right)) = self.split_one(index) else {
            return;
        };
        if let DisplayMembershipCell::Slot(item) = &middle.cell {
            let hidden = DisplayMembershipCell::hidden(item);
            middle.cell = hidden;
        }
        middle.refresh();
        let left = self.merge(left, Some(middle));
        self.root = self.merge(left, right);
    }

    fn trim_to_live_edge(&mut self, max_items: Option<usize>) {
        let Some(max_items) = max_items else {
            return;
        };
        self.retain_newest_reply_per_root();
        // #873: `max_items` bounds the displayed rows, not the canonical slots
        // that carry them. A suppressed thread reply renders nothing, so a tail
        // of replies must not evict the ordinary history beside it. The reply
        // slots that stay (one per root) still get a bounded allowance.
        let mut excess_rows = self.renderable_visible_len().saturating_sub(max_items);
        let mut excess_slots = self
            .visible_len()
            .saturating_sub(max_items.saturating_mul(2));
        let mut root = self.root.take();
        self.hide_first_visible(&mut root, &mut excess_slots, &mut excess_rows);
        self.root = root;
    }

    fn materialize(
        mut self,
        display_state: &mut DisplayProjectionState,
        context: &DisplayProjectionContext,
    ) -> (usize, usize) {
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
        display_state.display_items = project_display_items(display_state, context);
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
    pub(super) thread_root_order: TimelineThreadRootOrder,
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
            thread_root_order: TimelineThreadRootOrder::RootEvent,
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

    pub(super) fn with_thread_roots(
        mut self,
        order: TimelineThreadRootOrder,
        thread_roots: Vec<ThreadRootDisplayData>,
    ) -> Self {
        self.thread_root_order = order;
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
            thread_root_order: TimelineThreadRootOrder::RootEvent,
            thread_roots: Vec::new(),
            send_states: SendStateAuthority::default(),
            own_avatar: None,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct DisplayProjectionBatch {
    display_after: Vec<TimelineItem>,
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
    let display_before = display_state.display_items.clone();
    if context.room_window && !canonical_diffs.is_empty() {
        display_state.window_revision = display_state.window_revision.saturating_add(1);
    }
    let (mut membership, mut translation_ambiguous) =
        DisplayMembershipRope::from_projection_state(canonical_items.len(), display_state);
    let mut pending_push_fronts = Vec::new();

    for diff in canonical_diffs {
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
                let Some(old_item) = canonical_items.get(*index).cloned() else {
                    translation_ambiguous = true;
                    continue;
                };
                let old_render_identity = timeline_item_render_id(&old_item);
                canonical_items[*index] = item.clone();
                if !membership.set(*index, item.clone(), &old_render_identity) {
                    translation_ambiguous = true;
                }
            }
            TimelineDiff::Remove { index } => {
                // Capture the removed canonical identity before the Vec shifts.
                let Some(old_item) = canonical_items.get(*index).cloned() else {
                    translation_ambiguous = true;
                    continue;
                };
                let old_render_identity = timeline_item_render_id(&old_item);
                if !membership.remove(*index, &old_render_identity) {
                    translation_ambiguous = true;
                }
                canonical_items.remove(*index);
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
                    display_state.reset_bounded(canonical_items, context);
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
    let (display_payload_visits, structural_node_visits) =
        membership.materialize(display_state, context);
    #[cfg(not(test))]
    let _ = (display_payload_visits, structural_node_visits);
    display_state.bound_after_batch(canonical_items, context);
    let display_after = display_state.display_items.clone();
    let (display_diffs, used_reset_fallback) =
        finalize_display_projection_diffs(&display_before, &display_after, translation_ambiguous);

    DisplayProjectionBatch {
        display_after,
        display_diffs,
        used_reset_fallback,
        #[cfg(test)]
        display_payload_visits,
        #[cfg(test)]
        structural_node_visits,
    }
}

fn normalize_display_projection_slots(slots: &[DisplayProjectionSlot]) -> Vec<TimelineItem> {
    let mut seen = HashSet::new();
    slots
        .iter()
        .filter(|slot| seen.insert(timeline_item_render_id(&slot.item)))
        .map(|slot| slot.item.clone())
        .collect()
}

/// #2267: merge `receipts` into a row's reader set, keeping one entry per user
/// with that user's newest receipt. Two rows re-keyed onto the same row (a moved
/// thread root and a hidden reply, or a hidden row and the row above it) must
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
    item.thread_root.is_none() && !item.is_hidden
}

/// #1981: whether `items` (a published display window) shows `event_id` as a
/// row. A row is matched by the content event it renders, so a moved thread
/// root matches its root event and never its latest-reply activity event.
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
/// The window is sized in *displayed rows*, so a run of suppressed thread
/// replies at the live edge cannot push the ordinary history out of it. Replies
/// keep a bounded allowance of their own because `LatestReply` thread placement
/// reads the latest reply's canonical index from inside the window.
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

fn project_display_items(
    state: &DisplayProjectionState,
    context: &DisplayProjectionContext,
) -> Vec<TimelineItem> {
    // #1846: every publish boundary renders through here, so a row's send state
    // comes from the room's current authority instead of a copied value. The
    // authority is rebuilt per projection and never stored in a row.
    let mut items = assemble_display_items(state, context);
    context.send_states.apply_all(&mut items);
    apply_own_avatar_fallback(&mut items, context);
    // #2041: display-only grouping, after every row has its metadata.
    if context.room_window {
        group_consecutive_notices(&mut items);
    }
    items
}

/// #2059: give a self-authored row the account avatar when the SDK had none.
///
/// The SDK's sender profile for the session user can be unavailable, pending or
/// without an avatar while the account avatar is known. Only the session user's
/// own rows take this fallback, and only when nothing else filled the slot, so a
/// room-specific avatar stays authoritative and another sender never receives it.
fn apply_own_avatar_fallback(items: &mut [TimelineItem], context: &DisplayProjectionContext) {
    let Some((own_user_id, own_avatar_mxc_uri)) = context.own_avatar.as_ref() else {
        return;
    };
    for item in items {
        if item.sender.as_deref() != Some(own_user_id) || item.sender_avatar.is_some() {
            continue;
        }
        item.sender_avatar = Some(AvatarImage {
            mxc_uri: own_avatar_mxc_uri.to_owned(),
            thumbnail: AvatarThumbnailState::NotRequested,
        });
    }
}

/// #2041: how far apart two notices may be and still count as one burst.
///
/// The single source of the grouping threshold: the tests read it from here
/// instead of repeating the number.
pub(super) const NOTICE_GROUP_MAX_GAP_MS: u64 = 5 * 60 * 1_000;

/// #2041: collapse a run of same-kind notices into one display row plus a count.
///
/// Only the row metadata changes: every notice keeps its own row here, in the
/// canonical timeline and in the DTO stream, so search, read state, pins and
/// reactions still address the individual event. The renderer draws the head
/// row alone until the group is expanded, and Core is the one that decides
/// which rows form a group (row visibility and order are Core-owned).
fn group_consecutive_notices(items: &mut [TimelineItem]) {
    let mut run: Vec<usize> = Vec::new();
    for index in 0..items.len() {
        let continues = run
            .last()
            .is_some_and(|previous| notice_continues_group(&items[*previous], &items[index]));
        if continues {
            run.push(index);
            continue;
        }
        apply_notice_group(items, &run);
        run.clear();
        if notice_can_join_group(&items[index]) {
            run.push(index);
        }
    }
    apply_notice_group(items, &run);
}

/// Whether `item` is a notice the grouping rule may hide behind a count.
///
/// #2041: a notice whose row carries per-event work stays a row of its own —
/// an undecryptable message keeps its key-request control, a call or a poll
/// keeps its own wording, and a malformed or unsupported event keeps its
/// explanation. Everything else is a state notice, where a burst is noise.
fn notice_can_join_group(item: &TimelineItem) -> bool {
    if item.is_hidden || item.sender.is_none() || item.timestamp_ms.is_none() {
        return false;
    }
    if item.message_kind != TimelineMessageKind::Notice {
        return false;
    }
    if !matches!(item.id, TimelineItemId::Event { .. }) {
        return false;
    }
    let Some(notice) = item.notice_i18n.as_ref() else {
        return false;
    };
    !matches!(
        notice.key,
        TimelineNoticeI18nKey::UnableToDecrypt
            | TimelineNoticeI18nKey::Call
            | TimelineNoticeI18nKey::Poll
            | TimelineNoticeI18nKey::LiveLocation
            | TimelineNoticeI18nKey::MalformedEvent
            | TimelineNoticeI18nKey::UnsupportedMessage
    )
}

/// Whether `item` repeats `previous`'s sentence close enough in time.
///
/// The grouping key is the structured notice (kind plus its parameters), never
/// the rendered body, so two different renames never collapse into one line.
/// A date divider, the read marker or any other row breaks the run before this
/// check runs, which is what keeps a group inside one day and on one side of the
/// unread divider. A repair gap is not visible here: the desktop inserts its
/// placeholder after this projection, so a group can span one.
fn notice_continues_group(previous: &TimelineItem, item: &TimelineItem) -> bool {
    if !notice_can_join_group(item) {
        return false;
    }
    if previous.sender != item.sender || previous.notice_i18n != item.notice_i18n {
        return false;
    }
    let (Some(previous_at), Some(at)) = (previous.timestamp_ms, item.timestamp_ms) else {
        return false;
    };
    at >= previous_at && at - previous_at <= NOTICE_GROUP_MAX_GAP_MS
}

fn apply_notice_group(items: &mut [TimelineItem], run: &[usize]) {
    if run.len() < 2 {
        return;
    }
    let Some(head_event_id) = timeline_item_event_id(&items[run[0]]) else {
        return;
    };
    let group_id = format!("notice-group:{head_event_id}");
    let count = run.len() as u32;
    for (position, index) in run.iter().copied().enumerate() {
        if let Some(metadata) = items[index].display_metadata.as_mut() {
            metadata.group_count = count;
            metadata.group_position = position as u32;
            metadata.group_id = Some(group_id.clone());
        }
    }
}

fn assemble_display_items(
    state: &DisplayProjectionState,
    context: &DisplayProjectionContext,
) -> Vec<TimelineItem> {
    let slots = &state.slots;
    let pending_items = &state.pending_items;
    let suppressed_transaction_ids = &state.suppressed_transaction_ids;
    if !context.project_thread_roots {
        let mut rendered = slots
            .iter()
            .filter(|slot| match &slot.item.id {
                TimelineItemId::Transaction { transaction_id } => {
                    !suppressed_transaction_ids.contains(transaction_id)
                }
                _ => true,
            })
            .filter_map(|slot| decorate_event_item(&slot.item))
            .collect::<Vec<_>>();
        let mut seen = rendered
            .iter()
            .map(timeline_item_render_id)
            .collect::<HashSet<_>>();
        for item in pending_items {
            let id = timeline_item_render_id(item);
            if seen.insert(id) {
                rendered.push(decorate_event_item(item).expect("pending send is renderable"));
            }
        }
        return rendered;
    }

    let roots = context
        .thread_roots
        .iter()
        .map(|root| (root.root_event_id.as_str(), root))
        .collect::<HashMap<_, _>>();
    let mut activity_slots = HashMap::<&str, (usize, &TimelineItem)>::new();
    for slot in slots {
        if let TimelineItemId::Event { event_id } = &slot.item.id
            && let Some(root_event_id) = slot.item.thread_root.as_deref()
        {
            activity_slots
                .entry(root_event_id)
                .or_insert((slot.canonical_index, &slot.item));
            if let Some(root) = roots.get(root_event_id)
                && root.activity_event_id == *event_id
            {
                activity_slots.insert(root_event_id, (slot.canonical_index, &slot.item));
            }
        }
    }

    let mut root_at_index = HashMap::<usize, TimelineItem>::new();
    let mut suppressed = HashSet::new();
    let mut scheduled_roots = HashSet::new();
    for slot in slots {
        let event_id = match &slot.item.id {
            TimelineItemId::Event { event_id } => event_id.as_str(),
            TimelineItemId::Transaction { .. } | TimelineItemId::Synthetic { .. } => "",
        };
        if slot.item.thread_root.is_some() {
            continue;
        }
        let Some(root) = roots.get(event_id) else {
            root_at_index.insert(
                slot.canonical_index,
                decorate_event_item(&slot.item).unwrap(),
            );
            continue;
        };

        let (display_index, activity_event_id, display_timestamp_ms) =
            match context.thread_root_order {
                TimelineThreadRootOrder::RootEvent => (
                    slot.canonical_index,
                    event_id.to_owned(),
                    slot.item.timestamp_ms,
                ),
                TimelineThreadRootOrder::LatestReply => {
                    let activity = activity_slots.get(event_id);
                    (
                        activity
                            .map(|(index, _)| *index)
                            .unwrap_or(slot.canonical_index),
                        root.activity_event_id.clone(),
                        root.activity_timestamp_ms.or(slot.item.timestamp_ms),
                    )
                }
            };
        let item = root_display_item(root, &slot.item, activity_event_id, display_timestamp_ms);
        root_at_index.insert(display_index, item);
        scheduled_roots.insert(event_id.to_owned());
        if display_index != slot.canonical_index {
            suppressed.insert(slot.canonical_index);
        }
        if let Some((activity_index, _)) = activity_slots.get(event_id)
            && context.thread_root_order == TimelineThreadRootOrder::LatestReply
        {
            suppressed.insert(*activity_index);
        }
    }

    // Root lifecycle is owned by `context.thread_roots`, not by the bounded
    // canonical window. Under LatestReply ordering the activity can remain in
    // the window after the root event has been trimmed out. Materialize the
    // retained root at that activity position before suppressing the reply.
    for root in &context.thread_roots {
        let root_id = root.root_event_id.as_str();
        if scheduled_roots.contains(root_id)
            || context.thread_root_order != TimelineThreadRootOrder::LatestReply
        {
            continue;
        }
        let Some((activity_index, _)) = activity_slots.get(root_id) else {
            continue;
        };
        let item = root.item.as_ref().map_or_else(
            || root_placeholder_item(root),
            |item| {
                root_display_item(
                    root,
                    item,
                    root.activity_event_id.clone(),
                    root.activity_timestamp_ms.or(item.timestamp_ms),
                )
            },
        );
        root_at_index.insert(*activity_index, item);
        suppressed.insert(*activity_index);
        scheduled_roots.insert(root.root_event_id.clone());
    }

    let mut projected = Vec::new();
    let mut rendered_ids = HashSet::new();
    for slot in slots {
        if matches!(
            &slot.item.id,
            TimelineItemId::Transaction { transaction_id }
                if suppressed_transaction_ids.contains(transaction_id)
        ) {
            continue;
        }
        if let Some(item) = root_at_index.remove(&slot.canonical_index) {
            if rendered_ids.insert(timeline_item_render_id(&item)) {
                projected.push(item);
            }
            continue;
        }
        if suppressed.contains(&slot.canonical_index) {
            continue;
        }
        if slot.item.thread_root.is_none() {
            let item = decorate_event_item(&slot.item).unwrap();
            if rendered_ids.insert(timeline_item_render_id(&item)) {
                projected.push(item);
            }
        }
    }
    // #1657: an off-window root belongs to this window only when its activity
    // falls inside the window's time span, or past its end once the window
    // reaches the live end. Untimed cursors (TimelineStart, ReadMarker) never
    // order a root.
    let reaches_live_end = state.window_reaches_live_end(state.canonical_len);
    let timestamps = || slots.iter().filter_map(|slot| slot.item.timestamp_ms);
    let timed_span = timestamps().min().zip(timestamps().max());
    let belongs_to_window = |timestamp: Option<u64>| match (timestamp, timed_span) {
        (Some(timestamp), Some((first, last))) => {
            timestamp >= first && (timestamp <= last || reaches_live_end)
        }
        _ => reaches_live_end,
    };
    for root in &context.thread_roots {
        let root_id = root.root_event_id.as_str();
        if scheduled_roots.contains(root_id) {
            continue;
        }
        let Some(item) = root.item.as_ref() else {
            if belongs_to_window(root.activity_timestamp_ms) {
                projected.push(root_placeholder_item(root));
            }
            continue;
        };
        // Membership follows the activity; placement follows the setting, as
        // for a root with a visible slot (#1692).
        let activity_timestamp_ms = root.activity_timestamp_ms.or(item.timestamp_ms);
        if !belongs_to_window(activity_timestamp_ms) {
            continue;
        }
        let (activity_event_id, display_timestamp_ms) = match context.thread_root_order {
            TimelineThreadRootOrder::RootEvent => (
                root.root_event_id.clone(),
                item.timestamp_ms.or(activity_timestamp_ms),
            ),
            TimelineThreadRootOrder::LatestReply => {
                (root.activity_event_id.clone(), activity_timestamp_ms)
            }
        };
        let projected_item = root_display_item(root, item, activity_event_id, display_timestamp_ms);
        if !rendered_ids.insert(timeline_item_render_id(&projected_item)) {
            continue;
        }
        let insertion_index = display_timestamp_ms
            .and_then(|timestamp| {
                projected.iter().position(|current| {
                    current
                        .display_metadata
                        .as_ref()
                        .and_then(|metadata| metadata.display_timestamp_ms)
                        .is_some_and(|current| current > timestamp)
                })
            })
            .unwrap_or(projected.len());
        projected.insert(insertion_index, projected_item);
    }
    let mut seen = projected
        .iter()
        .map(timeline_item_render_id)
        .collect::<HashSet<_>>();
    for item in pending_items {
        if matches!(
            &item.id,
            TimelineItemId::Transaction { transaction_id }
                if suppressed_transaction_ids.contains(transaction_id)
        ) {
            continue;
        }
        let id = timeline_item_render_id(item);
        if seen.insert(id) {
            projected.push(decorate_event_item(item).expect("pending send is renderable"));
        }
    }
    projected
}

fn decorate_event_item(item: &TimelineItem) -> Option<TimelineItem> {
    let mut item = item.clone();
    let (content_event_id, row_id) = match &item.id {
        TimelineItemId::Event { event_id } => (Some(event_id.clone()), event_id.clone()),
        TimelineItemId::Transaction { transaction_id } => (None, format!("txn:{transaction_id}")),
        TimelineItemId::Synthetic { synthetic_id } => (None, format!("syn:{synthetic_id}")),
    };
    let timestamp = item.timestamp_ms;
    item.display_metadata = Some(TimelineDisplayMetadata {
        row_id,
        kind: TimelineDisplayKind::Event,
        content_event_id: content_event_id.clone(),
        activity_event_id: content_event_id,
        display_timestamp_ms: timestamp,
        group_count: 1,
        group_position: 0,
        group_id: None,
    });
    Some(item)
}

/// The thread-root row for `root`, rendering `content` with the projection's
/// thread aggregate and row metadata on top.
///
/// `content` is the live canonical root item whenever the root is in the loaded
/// window: the SDK has already applied its edits, reactions, redaction and
/// late decryption. The projection's stored copy (`root.item`) stands in only
/// for a root outside the window. It is seeded from the live item, and root
/// hydration replaces it with an item built from a raw-event fetch that folds
/// in the newest cached edit only (so it can trail the live item, which also
/// carries late-decryption and aggregation the raw fetch never sees); reply
/// quotes on both resolve from the actor's one quote ledger.
fn root_display_item(
    root: &ThreadRootDisplayData,
    content: &TimelineItem,
    activity_event_id: String,
    display_timestamp_ms: Option<u64>,
) -> TimelineItem {
    let mut item = content.clone();
    let summary = item
        .thread_summary
        .get_or_insert(koushi_protocol::event::ThreadSummaryDto {
            reply_count: 0,
            unread_count: 0,
            latest_event_id: None,
            latest_sender: None,
            latest_sender_label: None,
            latest_body_preview: None,
            latest_timestamp_ms: None,
        });
    summary.reply_count = root.aggregate.reply_count;
    // #1259: the chip dot comes from the root's stored SDK thread-cache unread, so the
    // initial window carries it too.
    summary.unread_count = root.unread;
    summary.latest_event_id = root.aggregate.latest_event_id.clone();
    summary.latest_sender = root.aggregate.latest_sender.clone();
    summary.latest_sender_label = root.aggregate.latest_sender_label.clone();
    summary.latest_body_preview = root.aggregate.latest_body_preview.clone();
    summary.latest_timestamp_ms = root.aggregate.latest_timestamp_ms;
    item.display_metadata = Some(TimelineDisplayMetadata {
        row_id: format!("thread-root:{}", root.root_event_id),
        kind: if root.pending {
            TimelineDisplayKind::ThreadRootPending
        } else if let Some(failure_kind) = root.failure_kind {
            TimelineDisplayKind::ThreadRootFailed { failure_kind }
        } else {
            TimelineDisplayKind::ThreadRoot
        },
        content_event_id: Some(root.root_event_id.clone()),
        activity_event_id: Some(activity_event_id),
        display_timestamp_ms,
        group_count: 1,
        group_position: 0,
        group_id: None,
    });
    item
}

fn root_placeholder_item(root: &ThreadRootDisplayData) -> TimelineItem {
    let mut item = TimelineItem {
        id: TimelineItemId::Synthetic {
            synthetic_id: format!("thread-root-slot:{}", root.root_event_id),
        },
        sender: None,
        sender_label: None,
        sender_avatar: None,
        body: None,
        notice_i18n: None,
        notice_category: None,
        message_kind: Default::default(),
        spoiler_spans: Vec::new(),
        timestamp_ms: None,
        in_reply_to_event_id: None,
        formatted: None,
        reply_quote: None,
        thread_root: None,
        thread_summary: None,
        media: None,
        link_previews: None,
        link_ranges: Vec::new(),
        mentioned_user_ids: Vec::new(),
        mentions_room: false,
        reactions: Vec::new(),
        can_react: false,
        is_redacted: false,
        is_hidden: false,
        can_redact: false,
        is_edited: false,
        can_edit: false,
        unable_to_decrypt: None,
        request_state: None,
        actions: Default::default(),
        send_state: None,
        display_metadata: None,
    };
    let summary = koushi_protocol::event::ThreadSummaryDto {
        reply_count: root.aggregate.reply_count,
        unread_count: 0,
        latest_event_id: root.aggregate.latest_event_id.clone(),
        latest_sender: root.aggregate.latest_sender.clone(),
        latest_sender_label: root.aggregate.latest_sender_label.clone(),
        latest_body_preview: root.aggregate.latest_body_preview.clone(),
        latest_timestamp_ms: root.aggregate.latest_timestamp_ms,
    };
    item.thread_summary = Some(summary);
    root_display_item(
        root,
        &item,
        root.activity_event_id.clone(),
        root.activity_timestamp_ms,
    )
}

/// Diff program produced by the one projection builder. Keeping the wrapper's
/// field private prevents the validator from silently becoming a generic
/// arbitrary-diff interpreter: the builder emits only a constant number of
/// structural groups, so validation is `O(W + D)` rather than `O(W * D)`.
struct BuiltDisplayProjectionDiffs(Vec<TimelineDiff>);

fn finalize_display_projection_diffs(
    display_before: &[TimelineItem],
    display_after: &[TimelineItem],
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
            items: display_after.to_vec(),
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
    display_after: &[TimelineItem],
) -> Option<BuiltDisplayProjectionDiffs> {
    let unique_after = display_after
        .iter()
        .map(timeline_item_render_id)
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
        .take_while(|(before, after)| before == after)
        .count();
    let suffix_len = display_before[prefix_len..]
        .iter()
        .rev()
        .zip(display_after[prefix_len..].iter().rev())
        .take(common_limit.saturating_sub(prefix_len))
        .take_while(|(before, after)| before == after)
        .count();
    let before_middle_end = display_before.len() - suffix_len;
    let after_middle_end = display_after.len() - suffix_len;
    let before_middle = &display_before[prefix_len..before_middle_end];
    let after_middle = &display_after[prefix_len..after_middle_end];
    let mut diffs = Vec::new();

    if before_middle.len() != after_middle.len() {
        diffs.extend((0..before_middle.len()).map(|_| TimelineDiff::Remove { index: prefix_len }));
        diffs.extend(
            after_middle
                .iter()
                .cloned()
                .enumerate()
                .map(|(offset, item)| TimelineDiff::Insert {
                    index: prefix_len + offset,
                    item,
                }),
        );
        return Some(BuiltDisplayProjectionDiffs(diffs));
    }

    let before_ids = before_middle
        .iter()
        .map(timeline_item_render_id)
        .collect::<HashSet<_>>();
    let positional_sets_are_safe = before_middle
        .iter()
        .zip(after_middle)
        .all(|(before, after)| {
            timeline_item_render_id(before) == timeline_item_render_id(after)
                || !before_ids.contains(&timeline_item_render_id(after))
        });
    if positional_sets_are_safe {
        for (offset, (before, after)) in before_middle.iter().zip(after_middle).enumerate() {
            if before != after {
                diffs.push(TimelineDiff::Set {
                    index: prefix_len + offset,
                    item: after.clone(),
                });
            }
        }
        return Some(BuiltDisplayProjectionDiffs(diffs));
    }

    // Identity movement cannot use positional Set: the desktop's duplicate
    // defense would update the existing owner instead of moving it. Retain the
    // longest contiguous identity run, then remove/insert only around it.
    let before_index_by_id = before_middle
        .iter()
        .enumerate()
        .map(|(index, item)| (timeline_item_render_id(item), index))
        .collect::<HashMap<_, _>>();
    let mut best = (0, 0, 0);
    let mut current = (0, 0, 0);
    let mut previous_before_index = None;
    for (after_index, item) in after_middle.iter().enumerate() {
        let Some(&before_index) = before_index_by_id.get(&timeline_item_render_id(item)) else {
            previous_before_index = None;
            current = (0, 0, 0);
            continue;
        };
        if previous_before_index.is_some_and(|previous| previous + 1 == before_index) {
            current.2 += 1;
        } else {
            current = (before_index, after_index, 1);
        }
        previous_before_index = Some(before_index);
        if current.2 > best.2 {
            best = current;
        }
    }
    let (before_keep, after_keep, keep_len) = best;
    let kept_end = before_keep + keep_len;
    diffs.extend(
        (kept_end..before_middle.len()).map(|_| TimelineDiff::Remove {
            index: prefix_len + kept_end,
        }),
    );
    diffs.extend((0..before_keep).map(|_| TimelineDiff::Remove { index: prefix_len }));
    diffs.extend(
        after_middle[..after_keep]
            .iter()
            .cloned()
            .enumerate()
            .map(|(offset, item)| TimelineDiff::Insert {
                index: prefix_len + offset,
                item,
            }),
    );
    diffs.extend(
        after_middle[after_keep + keep_len..]
            .iter()
            .cloned()
            .enumerate()
            .map(|(offset, item)| TimelineDiff::Insert {
                index: prefix_len + after_keep + keep_len + offset,
                item,
            }),
    );
    for offset in 0..keep_len {
        let before = &before_middle[before_keep + offset];
        let after = &after_middle[after_keep + offset];
        if before != after {
            diffs.push(TimelineDiff::Set {
                index: prefix_len + after_keep + offset,
                item: after.clone(),
            });
        }
    }
    Some(BuiltDisplayProjectionDiffs(diffs))
}

fn validate_display_projection_diffs(
    display_before: &[TimelineItem],
    diffs: &BuiltDisplayProjectionDiffs,
    expected_after: &[TimelineItem],
) -> bool {
    let diffs = &diffs.0;
    let mut items = display_before.to_vec();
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
                    prefix.push(item.clone());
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
                    items.push(item.clone());
                    cursor += 1;
                }
                if items.len() == start {
                    return false;
                }
            }
            TimelineDiff::Insert { index, .. } => {
                let start = *index;
                if start > items.len() {
                    return false;
                }
                let mut inserted = Vec::new();
                let mut inserted_ids = HashSet::new();
                while let Some(TimelineDiff::Insert { index, item }) = diffs.get(cursor) {
                    if *index != start + inserted.len() {
                        break;
                    }
                    let item_id = timeline_item_render_id(item);
                    if index_by_id.contains_key(&item_id) || !inserted_ids.insert(item_id) {
                        return false;
                    }
                    inserted.push(item.clone());
                    cursor += 1;
                }
                if inserted.is_empty() {
                    return false;
                }
                items.splice(start..start, inserted);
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
                let old_id = timeline_item_render_id(&items[target_index]);
                items[target_index] = item.clone();
                if index_by_id.get(&old_id) == Some(&target_index) {
                    index_by_id.remove(&old_id);
                }
                index_by_id.insert(item_id, target_index);
                cursor += 1;
            }
            TimelineDiff::Remove { index } => {
                let start = *index;
                let mut count = 0;
                while matches!(
                    diffs.get(cursor + count),
                    Some(TimelineDiff::Remove { index }) if *index == start
                ) {
                    count += 1;
                }
                if start >= items.len() || count > items.len() - start {
                    return false;
                }
                items.drain(start..start + count);
                cursor += count;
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
                    .cloned()
                    .collect();
                cursor += 1;
                rebuild_display_projection_index(&items, &mut index_by_id);
            }
        }
    }
    items == expected_after
}

fn rebuild_display_projection_index(
    items: &[TimelineItem],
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

/// Applies an SDK/Core diff batch to a canonical item copy. Production uses
/// this before summary overlay to retain the raw affected-root evidence; tests
/// also use it as the compact desktop-model oracle.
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
/// the webview collapses before it derives latest-reply placement.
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
    let display_before = display_projection.display_items.clone();
    for diff in diffs {
        let TimelineDiff::Set { index, item } = diff else {
            continue;
        };
        if let Some(existing) = display_projection
            .slots
            .iter_mut()
            .find(|slot| slot.canonical_index == *index)
        {
            existing.item = item.clone();
        }
    }
    display_projection.display_items = project_display_items(display_projection, context);
    let display_after = display_projection.display_items.clone();
    finalize_display_projection_diffs(&display_before, &display_after, false).0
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
