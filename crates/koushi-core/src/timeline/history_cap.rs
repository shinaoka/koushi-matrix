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
    running: bool,
    pub(super) evicted_marker: Option<EvictedReadMarker>,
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
    /// Oldest first.
    unread: VecDeque<EvictedUnread>,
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

impl EvictedReadMarker {
    /// Follow one committed batch. `evicted` are the unloaded rows, oldest
    /// first, and `added` the rows the batch brought.
    pub(super) fn after_batch<'a>(
        current: Option<Self>,
        kind: &TimelineKind,
        marker_event_id: Option<&str>,
        own_user_id: Option<&str>,
        evicted: &[TimelineItem],
        added: impl Iterator<Item = &'a TimelineItem>,
    ) -> Option<Self> {
        // The room was read past it.
        let mut current = current.filter(|current| {
            marker_event_id.is_some_and(|marker| current.unread_after(marker).is_some())
        });
        // Scrolling back has reached rows that were unloaded.
        if current.is_some() {
            for event_id in added.filter_map(timeline_item_event_id) {
                let Some(marker) = current.as_mut() else {
                    break;
                };
                if marker.event_id == event_id {
                    current = None;
                } else {
                    marker.unread.retain(|unread| unread.event_id != event_id);
                }
            }
        }
        let after_marker = match marker_event_id.and_then(|marker| {
            evicted
                .iter()
                .position(|item| timeline_item_event_id(item) == Some(marker))
        }) {
            Some(index) => {
                current = Some(Self {
                    event_id: marker_event_id?.to_owned(),
                    unread: VecDeque::new(),
                });
                index + 1
            }
            None => 0,
        };
        let marker = current.as_mut()?;
        marker.unread.extend(
            evicted[after_marker..]
                .iter()
                .filter(|item| {
                    navigation_item_in_scope(kind, item)
                        && is_unread_navigation_item(item, own_user_id)
                })
                .filter_map(|item| {
                    Some(EvictedUnread {
                        event_id: timeline_item_event_id(item)?.to_owned(),
                        is_message: counts_as_message(item),
                    })
                }),
        );
        current
    }

    /// What is unread after `marker_event_id` among the unloaded rows; `None`
    /// when the marker isn't one of them.
    pub(super) fn unread_after(&self, marker_event_id: &str) -> Option<EvictedUnreadSummary> {
        let start = if self.event_id == marker_event_id {
            0
        } else {
            // It moved forward, on another device.
            self.unread
                .iter()
                .position(|unread| unread.event_id == marker_event_id)?
                + 1
        };
        Some(EvictedUnreadSummary {
            first_unread_event_id: self.unread.get(start).map(|unread| unread.event_id.clone()),
            messages: self
                .unread
                .range(start..)
                .filter(|unread| unread.is_message)
                .count() as u64,
        })
    }
}

impl TimelineActor {
    /// Ask the SDK to unload the oldest history once nobody here needs it.
    pub(super) fn maybe_trim_history(&mut self) {
        if !self.history_cap.due || self.history_cap.running {
            return;
        }
        let Some(keep_from) = self.oldest_needed_event_id() else {
            return;
        };
        let Some(room) = self.sdk_room_for_key() else {
            return;
        };
        self.history_cap.due = false;
        self.history_cap.running = true;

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
        // for it. The task isn't aborted with the actor: the SDK writes its
        // queued changes to the store first, and that must not be interrupted.
        executor::spawn(async move {
            let outcome = trim_room_history(&room, &options).await;
            let busy = matches!(
                outcome,
                Some(RoomHistoryTrimOutcome::Refused(
                    RoomHistoryTrimRefusal::Paginating | RoomHistoryTrimRefusal::Pinned
                ))
            );
            if busy {
                executor::sleep(BUSY_RETRY_DELAY).await;
            }
            let _ = actor_tx
                .send(TimelineActorMessage::HistoryTrimFinished {
                    trimmed: matches!(outcome, Some(RoomHistoryTrimOutcome::Trimmed { .. })),
                    retry: busy,
                })
                .await;
        });
    }

    pub(super) fn handle_history_trim_finished(&mut self, trimmed: bool, retry: bool) {
        self.history_cap.running = false;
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
        previous_len: usize,
    ) {
        if !matches!(self.key.kind, TimelineKind::Room { .. }) {
            return;
        }
        if self.navigation_items.len() > previous_len {
            self.history_cap.request_check();
        }
        let replaced = diffs
            .iter()
            .any(|diff| matches!(diff, TimelineDiff::Clear | TimelineDiff::Reset { .. }));
        let current = self.history_cap.evicted_marker.take();
        if replaced || current.is_none() && evicted.is_empty() {
            return;
        }
        self.history_cap.evicted_marker = EvictedReadMarker::after_batch(
            current,
            &self.key.kind,
            self.server_confirmed_read_event_id
                .as_deref()
                .or(self.fully_read_event_id.as_deref()),
            self.own_user_id.as_ref().map(|user_id| user_id.as_str()),
            evicted,
            BatchDelta::new(previous_len, diffs).added(),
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
    cache.trim_history(options).await.ok()
}

#[cfg(test)]
mod tests;
