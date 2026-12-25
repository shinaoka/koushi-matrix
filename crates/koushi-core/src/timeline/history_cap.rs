//! #2713: the memory cap of one displayed room.
//!
//! Scrolling back loads history into the SDK event cache, the SDK timeline and
//! the canonical items here. Once the reader is back at the live edge, the
//! oldest part leaves every layer. It stays in the store, and scrolling back
//! reads it from there. The SDK decides what can leave; the actor only says when
//! nothing here still uses it, and what the reader still needs.
//!
//! The removals come back as ordinary timeline diffs. An event row that a batch
//! removes without bringing it back is one that was unloaded: a redaction
//! replaces its row, and a cache reset clears the list.

use std::collections::{HashSet, VecDeque};
use std::time::Duration;

use koushi_protocol::event::{
    CoreEvent, PaginationDirection, PaginationState, TimelineDiff, TimelineEvent, TimelineItem,
    TimelineSendState,
};
use koushi_protocol::ids::TimelineKind;
use koushi_state::MediaGalleryPagination;
use matrix_sdk::event_cache::{
    RoomHistoryTrimOptions, RoomHistoryTrimOutcome, RoomHistoryTrimRefusal,
};
use matrix_sdk::ruma::OwnedEventId;
use tokio::sync::oneshot;

use super::actor::{TimelineActor, TimelineActorMessage};
use super::batch_delta::BatchDelta;
use super::gap_repair::TimelineGapRepairTrigger;
use super::item_projection::{
    counts_as_message, is_unread_navigation_item, timeline_item_event_id,
};
use super::navigation::navigation_item_in_scope;
use super::outbound_send::PendingSendPhase;
use crate::executor;

/// The accepted limits of #2713.
#[derive(Clone, Copy, Debug)]
pub(super) struct HistoryLimits {
    pub(super) trim_above_events: usize,
    pub(super) keep_events: usize,
    pub(super) max_estimated_bytes: usize,
}

const HISTORY_LIMITS: HistoryLimits = HistoryLimits {
    trim_above_events: 1_536,
    keep_events: 1_024,
    max_estimated_bytes: 32 * 1024 * 1024,
};

/// What one loaded event costs in all layers together, from the heap measured
/// for #2708: about 7 KiB, plus a few copies of its JSON when it is a long one.
const ESTIMATED_BYTES_PER_EVENT: usize = 7 * 1024;
const ESTIMATED_BYTES_PER_JSON_BYTE: usize = 4;

/// How long to wait when another user of the room's history, such as the search
/// crawler, holds it.
const BUSY_RETRY_DELAY: Duration = Duration::from_secs(2);

#[cfg(test)]
thread_local! {
    static TEST_LIMITS: std::cell::Cell<Option<HistoryLimits>> = const { std::cell::Cell::new(None) };
}

/// Replace the limits of the actors that run on this thread.
#[cfg(test)]
pub(super) fn set_test_limits(limits: HistoryLimits) {
    TEST_LIMITS.set(Some(limits));
}

#[cfg(test)]
thread_local! {
    static TEST_GATE: std::cell::RefCell<Option<std::sync::Arc<TestGate>>> =
        const { std::cell::RefCell::new(None) };
}

/// Holds a trim where it would wait for the event cache.
#[cfg(test)]
pub(super) struct TestGate {
    /// One permit for each trim that has come to the gate.
    pub(super) arrived: tokio::sync::Semaphore,
    /// One permit lets one trim through.
    pub(super) open: tokio::sync::Semaphore,
}

/// Hold the trims that run on this thread.
#[cfg(test)]
pub(super) fn hold_test_trims() -> std::sync::Arc<TestGate> {
    let gate = std::sync::Arc::new(TestGate {
        arrived: tokio::sync::Semaphore::new(0),
        open: tokio::sync::Semaphore::new(0),
    });
    TEST_GATE.set(Some(gate.clone()));
    gate
}

#[cfg(test)]
async fn wait_for_test_gate() {
    let gate = TEST_GATE.with_borrow(Clone::clone);
    if let Some(gate) = gate {
        gate.arrived.add_permits(1);
        gate.open.acquire().await.expect("gate").forget();
    }
}

fn limits() -> HistoryLimits {
    #[cfg(test)]
    if let Some(limits) = TEST_LIMITS.get() {
        return limits;
    }
    HISTORY_LIMITS
}

/// Whether the loaded history may be above its limits, and whether a trim runs.
#[derive(Debug, Default)]
pub(super) struct HistoryCap {
    /// Something changed since the limits were last checked.
    due: bool,
    running: Option<RunningTrim>,
    pub(super) evicted_marker: Option<EvictedReadMarker>,
}

/// A trim that was asked for and hasn't reported yet.
#[derive(Debug)]
struct RunningTrim {
    /// The oldest event that was needed when it was asked for.
    keep_from: OwnedEventId,
    /// Dropping it withdraws the trim, unless the history has already left.
    wanted: Option<oneshot::Sender<()>>,
}

impl HistoryCap {
    pub(super) fn request_check(&mut self) {
        self.due = true;
    }
}

/// The event ids of the rows a batch unloads.
pub(super) fn evicted_event_ids<'a>(
    diffs: &[TimelineDiff],
    replaced: &[TimelineItem],
    added: impl Iterator<Item = &'a TimelineItem>,
) -> HashSet<String> {
    if diffs.iter().any(|diff| {
        matches!(
            diff,
            TimelineDiff::Clear | TimelineDiff::Reset { .. } | TimelineDiff::Truncate { .. }
        )
    }) {
        return HashSet::new();
    }
    let added = added
        .filter_map(timeline_item_event_id)
        .collect::<HashSet<_>>();
    replaced
        .iter()
        .filter_map(timeline_item_event_id)
        .filter(|event_id| !added.contains(event_id))
        .map(str::to_owned)
        .collect()
}

/// The read marker of a room whose row was unloaded, with the unread rows that
/// were unloaded after it. It keeps "unread messages above" true.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct EvictedReadMarker {
    event_id: String,
    /// The unread rows before those of `unread`: too many to keep an id of each.
    older: Option<OlderUnread>,
    /// Oldest first, at most [`MAX_EVICTED_UNREAD`].
    unread: VecDeque<EvictedUnread>,
}

/// How many unloaded unread rows are remembered one by one. The marker can move
/// to any of them, on another device. Older ones are only counted, so a room
/// that nobody reads doesn't grow with every trim.
const MAX_EVICTED_UNREAD: usize = 1_024;

#[derive(Clone, Debug, Eq, PartialEq)]
struct OlderUnread {
    first_event_id: String,
    messages: u64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct EvictedUnread {
    event_id: String,
    is_message: bool,
}

/// What a read marker that isn't loaded still says.
pub(super) struct EvictedUnreadSummary {
    pub(super) first_unread_event_id: Option<String>,
    pub(super) messages: u64,
}

fn evicted_unread(
    kind: &TimelineKind,
    item: &TimelineItem,
    own_user_id: Option<&str>,
) -> Option<EvictedUnread> {
    if !navigation_item_in_scope(kind, item) || !is_unread_navigation_item(item, own_user_id) {
        return None;
    }
    Some(EvictedUnread {
        event_id: timeline_item_event_id(item)?.to_owned(),
        is_message: counts_as_message(item),
    })
}

impl EvictedReadMarker {
    /// Follow one committed batch. `evicted` are the unloaded rows, oldest
    /// first, and `reloaded` the older rows that scrolling back brought.
    pub(super) fn after_batch(
        current: Option<Self>,
        kind: &TimelineKind,
        marker_event_id: Option<&str>,
        own_user_id: Option<&str>,
        evicted: &[TimelineItem],
        reloaded: &[&TimelineItem],
    ) -> Option<Self> {
        // The room was read past it.
        let mut current = current
            .filter(|current| {
                marker_event_id.is_some_and(|marker| current.unread_after(marker).is_some())
            })
            .and_then(|current| current.without_reloaded(kind, own_user_id, reloaded));
        let after_marker = match marker_event_id.and_then(|marker| {
            evicted
                .iter()
                .position(|item| timeline_item_event_id(item) == Some(marker))
        }) {
            Some(index) => {
                current = Some(Self {
                    event_id: marker_event_id?.to_owned(),
                    older: None,
                    unread: VecDeque::new(),
                });
                index + 1
            }
            None => 0,
        };
        let marker = current.as_mut()?;
        for unread in evicted[after_marker..]
            .iter()
            .filter_map(|item| evicted_unread(kind, item, own_user_id))
        {
            marker.push(unread);
        }
        current
    }

    fn push(&mut self, unread: EvictedUnread) {
        if self.unread.len() == MAX_EVICTED_UNREAD
            && let Some(oldest) = self.unread.pop_front()
        {
            self.older
                .get_or_insert(OlderUnread {
                    first_event_id: oldest.event_id,
                    messages: 0,
                })
                .messages += u64::from(oldest.is_message);
        }
        self.unread.push_back(unread);
    }

    /// Scrolling back loads the newest unloaded rows first, so once a row is
    /// loaded, all those after it are. `None` when the marker is loaded.
    fn without_reloaded(
        mut self,
        kind: &TimelineKind,
        own_user_id: Option<&str>,
        reloaded: &[&TimelineItem],
    ) -> Option<Self> {
        if reloaded.is_empty() {
            return Some(self);
        }
        let ids = reloaded
            .iter()
            .filter_map(|item| timeline_item_event_id(item))
            .collect::<HashSet<_>>();
        if ids.contains(self.event_id.as_str()) {
            return None;
        }
        if let Some(older) = &mut self.older {
            if ids.contains(older.first_event_id.as_str()) {
                self.older = None;
            } else {
                let remembered = self
                    .unread
                    .iter()
                    .map(|unread| unread.event_id.as_str())
                    .collect::<HashSet<_>>();
                let messages = reloaded
                    .iter()
                    .filter_map(|item| evicted_unread(kind, item, own_user_id))
                    .filter(|unread| {
                        unread.is_message && !remembered.contains(unread.event_id.as_str())
                    })
                    .count() as u64;
                older.messages = older.messages.saturating_sub(messages);
            }
        }
        self.unread
            .retain(|unread| !ids.contains(unread.event_id.as_str()));
        Some(self)
    }

    /// What is unread after `marker_event_id` among the unloaded rows; `None`
    /// when the marker isn't one of those that are remembered.
    pub(super) fn unread_after(&self, marker_event_id: &str) -> Option<EvictedUnreadSummary> {
        let (older, start) = if self.event_id == marker_event_id {
            (self.older.as_ref(), 0)
        } else {
            // It moved forward, on another device.
            let index = self
                .unread
                .iter()
                .position(|unread| unread.event_id == marker_event_id)?;
            (None, index + 1)
        };
        let messages = self
            .unread
            .range(start..)
            .filter(|unread| unread.is_message)
            .count() as u64;
        Some(EvictedUnreadSummary {
            first_unread_event_id: older
                .map(|older| &older.first_event_id)
                .or_else(|| self.unread.get(start).map(|unread| &unread.event_id))
                .cloned(),
            messages: messages + older.map_or(0, |older| older.messages),
        })
    }
}

impl TimelineActor {
    /// Ask the SDK to unload the oldest history once nobody here needs it.
    pub(super) fn maybe_trim_history(&mut self) {
        self.withdraw_outdated_trim();
        if !self.history_cap.due || self.history_cap.running.is_some() {
            return;
        }
        let Some(keep_from) = self.oldest_needed_event_id() else {
            return;
        };
        let Some(room) = self.sdk_room_for_key() else {
            return;
        };
        self.history_cap.due = false;
        let (wanted, withdrawn) = oneshot::channel();
        self.history_cap.running = Some(RunningTrim {
            keep_from: keep_from.clone(),
            wanted: Some(wanted),
        });

        let HistoryLimits {
            trim_above_events,
            keep_events,
            max_estimated_bytes,
        } = limits();
        let options = RoomHistoryTrimOptions {
            trim_above_events,
            keep_events,
            max_estimated_bytes,
            estimated_bytes_per_event: ESTIMATED_BYTES_PER_EVENT,
            estimated_bytes_per_json_byte: ESTIMATED_BYTES_PER_JSON_BYTE,
            keep_from,
        };
        let actor_tx = self.msg_tx.clone();
        // The event cache has one lock for all rooms, so the actor doesn't wait
        // for it. The reader may scroll away before the SDK has it: the trim is
        // then withdrawn. The SDK unloads in the same step in which it answers,
        // without waiting in between, so a withdrawn trim has changed nothing,
        // and one that did unload is always reported. Changes that the SDK was
        // writing to the store are still written, by a task of its own.
        executor::spawn(async move {
            tokio::pin!(withdrawn);
            let outcome = tokio::select! {
                biased;
                _ = &mut withdrawn => None,
                outcome = trim_room_history(&room, &options) => outcome,
            };
            let busy = matches!(
                outcome,
                Some(RoomHistoryTrimOutcome::Refused(
                    RoomHistoryTrimRefusal::Paginating | RoomHistoryTrimRefusal::Pinned
                ))
            );
            if busy {
                tokio::select! {
                    _ = &mut withdrawn => {}
                    () = executor::sleep(BUSY_RETRY_DELAY) => {}
                }
            }
            let _ = actor_tx
                .send(TimelineActorMessage::HistoryTrimFinished {
                    trimmed: matches!(outcome, Some(RoomHistoryTrimOutcome::Trimmed { .. })),
                    retry: busy,
                })
                .await;
        });
    }

    /// Withdraw the running trim if the reader needs older history than when it
    /// was asked for, or if the history is used again. It is asked for anew once
    /// that is over.
    pub(super) fn withdraw_outdated_trim(&mut self) {
        let Some(running) = &self.history_cap.running else {
            return;
        };
        if running.wanted.is_none() {
            return;
        }
        let needed = self.oldest_needed_event_id();
        // A live message moves the window forward, which needs less.
        let still_right = needed.is_some_and(|needed| {
            needed == running.keep_from
                || self
                    .navigation_items
                    .iter()
                    .filter_map(timeline_item_event_id)
                    .find(|event_id| *event_id == running.keep_from || *event_id == needed)
                    .is_some_and(|first| first == running.keep_from)
        });
        if !still_right && let Some(running) = &mut self.history_cap.running {
            running.wanted = None;
            self.history_cap.due = true;
        }
    }

    pub(super) fn handle_history_trim_finished(&mut self, trimmed: bool, retry: bool) {
        self.history_cap.running = None;
        self.history_cap.due |= retry;
        // A consumer that had reached the start of the room has more to load
        // again. A page that is already running reports its own state.
        if trimmed && self.pagination_task.is_none() {
            self.emit(CoreEvent::Timeline(TimelineEvent::PaginationStateChanged {
                request_id: None,
                key: self.key.clone(),
                direction: PaginationDirection::Backward,
                state: PaginationState::Idle,
                prepend_expected: None,
            }));
        }
    }

    /// The first event of the displayed window, when the reader is at the live
    /// edge and nothing else uses the loaded history.
    fn oldest_needed_event_id(&self) -> Option<OwnedEventId> {
        if !matches!(self.key.kind, TimelineKind::Room { .. })
            || !self.viewport_observation.at_bottom
            || self.history_is_in_use()
        {
            return None;
        }
        let window = self
            .display_projection
            .canonical_window_range(self.navigation_items.len());
        // A window that starts with the loaded history may still need more of
        // it to fill the view.
        if window.start == 0 || window.end < self.navigation_items.len() {
            return None;
        }
        self.navigation_items[window]
            .iter()
            .find_map(timeline_item_event_id)
            .and_then(|event_id| OwnedEventId::try_from(event_id).ok())
    }

    /// Follow a committed batch: remember what the unloaded rows said about the
    /// read marker, and check the limits again if rows were added.
    pub(super) fn follow_evicted_rows(
        &mut self,
        diffs: &[TimelineDiff],
        evicted: &[TimelineItem],
        replaced: &[TimelineItem],
        previous_len: usize,
    ) {
        if !matches!(self.key.kind, TimelineKind::Room { .. }) {
            return;
        }
        if self.navigation_items.len() > previous_len {
            self.history_cap.request_check();
        }
        let cleared = diffs
            .iter()
            .any(|diff| matches!(diff, TimelineDiff::Clear | TimelineDiff::Reset { .. }));
        let current = self.history_cap.evicted_marker.take();
        if cleared || current.is_none() && evicted.is_empty() {
            return;
        }
        // An edit of the oldest loaded row brings it again, but not from above.
        let reloaded = if current.is_some() {
            let replaced = replaced
                .iter()
                .filter_map(timeline_item_event_id)
                .collect::<HashSet<_>>();
            BatchDelta::new(previous_len, diffs)
                .added_before_kept_events(&self.navigation_items)
                .filter(|item| {
                    timeline_item_event_id(item).is_some_and(|id| !replaced.contains(id))
                })
                .collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        self.history_cap.evicted_marker = EvictedReadMarker::after_batch(
            current,
            &self.key.kind,
            self.server_confirmed_read_event_id
                .as_deref()
                .or(self.fully_read_event_id.as_deref()),
            self.own_user_id.as_ref().map(|user_id| user_id.as_str()),
            evicted,
            &reloaded,
        );
    }

    fn history_is_in_use(&self) -> bool {
        self.pagination_task.is_some()
            || self.cache_reset_refill_pending
            || self.gap_work_task.is_some()
            || self.gap_repair.active_serial.is_some()
            // A retry walks the stored chunks in batches, and each one queues
            // the next. Other queued inspections may wait for the network.
            || self.gap_repair.pending_trigger == Some(TimelineGapRepairTrigger::Manual)
            || self.pending_gap_projection.is_some()
            || self.gap_projection_correlation.is_pending()
            || self.live_tail_refresh.is_some()
            || self.pending_live_tail_projection.is_some()
            || self.live_tail_projection_correlation.is_pending()
            || self.is_sending()
            // The media browser pages the same loaded history, back to front:
            // a trim between two of its pages would take back what it loaded.
            || self.media_browser.is_some()
            || self.media_gallery_pagination == MediaGalleryPagination::Loading
    }
}

impl TimelineActor {
    /// A message that has failed isn't being sent anymore, however long the
    /// reader leaves it there.
    fn is_sending(&self) -> bool {
        self.send_statuses
            .values()
            .any(|state| matches!(state, TimelineSendState::Sending))
            || self.pending_send_projections.iter().any(|projection| {
                // Once the SDK has the message, the table above has its state.
                matches!(projection.phase, PendingSendPhase::Pending)
                    && projection
                        .sdk_transaction_id
                        .as_ref()
                        .is_none_or(|transaction| !self.send_statuses.contains_key(transaction))
            })
    }
}

async fn trim_room_history(
    room: &matrix_sdk::Room,
    options: &RoomHistoryTrimOptions,
) -> Option<RoomHistoryTrimOutcome> {
    let (cache, _drop_handles) = room
        .client()
        .event_cache()?
        .room(room.room_id())
        .await
        .ok()?;
    #[cfg(test)]
    wait_for_test_gate().await;
    cache.trim_history(options).await.ok()
}

#[cfg(test)]
mod tests;
