//! What the search catch-up did to each room's history (#2900).
//!
//! The rows belong to the account's `SearchActor`, so they outlive the wait
//! between two attempts and the trace records of either. They hold counts and
//! fixed tokens of reads, responses and commits that happen anyway: nothing is
//! read, decoded or requested to fill them in.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use matrix_sdk::event_cache::HistoryPaginationCounts;

use super::{CursorReadKey, HistoryCrawlPageResult, cursor_read_key};

/// Rooms with a row. The one that crawled least recently makes place for a new
/// one, and only the number of such rows is kept.
pub(crate) const MAX_LEDGER_ROOMS: usize = 64;
/// Positions per room in which a repeated read is recognized.
const RECENT_READS: usize = 16;

/// Why a turn did not go on from where it started.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CrawlRetryReason {
    /// The server had nothing new at the gap and pointed no further back.
    GapUnchanged,
    /// The server did not answer.
    ServerFailed,
    /// The local store could not be read or written.
    StoreFailed,
    /// The search index did not take the events.
    IndexFailed,
    RoomMissing,
    /// A visible timeline needed the connection.
    Preempted,
    /// The indexing policy excludes the room.
    PolicyExcluded,
    /// The saved position is not in the store anymore.
    PositionInvalid,
}

impl CrawlRetryReason {
    const ALL: [Self; 8] = [
        Self::GapUnchanged,
        Self::ServerFailed,
        Self::StoreFailed,
        Self::IndexFailed,
        Self::RoomMissing,
        Self::Preempted,
        Self::PolicyExcluded,
        Self::PositionInvalid,
    ];

    pub fn token(self) -> &'static str {
        match self {
            Self::GapUnchanged => "gap_unchanged",
            Self::ServerFailed => "server_failed",
            Self::StoreFailed => "store_failed",
            Self::IndexFailed => "index_failed",
            Self::RoomMissing => "room_missing",
            Self::Preempted => "preempted",
            Self::PolicyExcluded => "policy_excluded",
            Self::PositionInvalid => "position_invalid",
        }
    }

    /// The name of the count of turns that ended for this reason.
    pub fn count_key(self) -> &'static str {
        match self {
            Self::GapUnchanged => "retries_gap_unchanged",
            Self::ServerFailed => "retries_server_failed",
            Self::StoreFailed => "retries_store_failed",
            Self::IndexFailed => "retries_index_failed",
            Self::RoomMissing => "retries_room_missing",
            Self::Preempted => "retries_preempted",
            Self::PolicyExcluded => "retries_policy_excluded",
            Self::PositionInvalid => "retries_position_invalid",
        }
    }
}

/// What the crawl last learned about the gap it works on.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum CrawlGapState {
    /// The crawl has met no gap.
    #[default]
    None,
    /// The walk stopped at a gap the server has not been asked about.
    Found,
    Unchanged,
    /// The answer moved the gap further back.
    Advanced,
    /// The answer closed the gap.
    Closed,
    /// The gap is gone, and not because of an answer to the crawl.
    Disappeared,
    /// The stored history it belonged to was replaced.
    InvalidAfterReset,
    /// The last attempt ended without an answer.
    Unknown,
}

impl CrawlGapState {
    pub fn token(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Found => "found",
            Self::Unchanged => "unchanged",
            Self::Advanced => "advanced",
            Self::Closed => "closed",
            Self::Disappeared => "disappeared",
            Self::InvalidAfterReset => "invalid_after_reset",
            Self::Unknown => "unknown",
        }
    }
}

/// Whether the index covers the room's history.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum CrawlCoverage {
    /// Nothing says so either way. Neither an empty page nor one that holds only
    /// known events does.
    #[default]
    Unknown,
    /// History is known to be left.
    Incomplete,
    /// The last walk was continuous down to the start, or to what an earlier
    /// one covered.
    Complete,
}

impl CrawlCoverage {
    pub fn token(self) -> &'static str {
        match self {
            Self::Unknown => "unknown",
            Self::Incomplete => "incomplete",
            Self::Complete => "complete",
        }
    }
}

/// One room's row.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct CrawlRoomHistory {
    /// Turns run, and those that read stored history only.
    pub turns: u64,
    pub local_turns: u64,
    /// Local reads: pages, and the stored chunks and events in them.
    pub local_pages: u64,
    pub local_chunks: u64,
    pub local_events: u64,
    /// Pages with events that were read before from the same position.
    pub local_repeated_reads: u64,
    /// Turns after which the saved local position was another one. Says nothing
    /// about the position on the server.
    pub local_cursor_moves: u64,
    /// Events read without a readable content.
    pub undecryptable_events: u64,
    /// Events the search index took.
    pub indexed_items: u64,
    /// Gaps met with nothing between them and the one before.
    pub adjacent_gaps: u64,
    /// Requests given up before their answer, so their effect is unknown.
    pub interrupted_requests: u64,
    /// What asking the server about gaps did.
    pub server: HistoryPaginationCounts,
    /// Turns per [`CrawlRetryReason`].
    retries: [u64; CrawlRetryReason::ALL.len()],
    pub last_retry: Option<CrawlRetryReason>,
    pub gap: CrawlGapState,
    pub coverage: CrawlCoverage,
}

impl CrawlRoomHistory {
    pub fn retries(&self) -> impl Iterator<Item = (CrawlRetryReason, u64)> + '_ {
        CrawlRetryReason::ALL
            .into_iter()
            .map(|reason| (reason, self.retries[reason as usize]))
    }

    pub fn retries_for(&self, reason: CrawlRetryReason) -> u64 {
        self.retries[reason as usize]
    }
}

/// What one turn adds to its room's row.
#[derive(Default)]
pub(super) struct CrawlTurn {
    /// The turn's own counts. Its `retries` stay empty: see `retry`.
    pub counts: CrawlRoomHistory,
    pub retry: Option<CrawlRetryReason>,
    pub gap: Option<CrawlGapState>,
    pub coverage: Option<CrawlCoverage>,
    /// Positions read from, with events.
    reads: Vec<CursorReadKey>,
}

impl CrawlTurn {
    pub fn note_page(
        &mut self,
        room_id: &str,
        cursor: Option<koushi_sdk::MatrixPersistedEventCursor>,
        anchor: Option<&str>,
        page: &koushi_sdk::MatrixPersistedEventPage,
    ) {
        self.counts.local_pages += 1;
        self.counts.local_chunks += page.diagnostics.chunks;
        self.counts.local_events += page.events.len() as u64;
        self.counts.undecryptable_events += page
            .events
            .iter()
            .filter(|event| event.kind.is_utd())
            .count() as u64;
        if !page.events.is_empty() {
            self.reads.push(cursor_read_key(room_id, cursor, anchor));
        }
    }
}

struct Entry {
    room_id: String,
    row: CrawlRoomHistory,
    recent_reads: VecDeque<CursorReadKey>,
}

#[derive(Default)]
struct Rows {
    /// The room that crawled most recently is last.
    rooms: VecDeque<Entry>,
    dropped_rooms: u64,
}

/// The rows of one account.
#[derive(Clone, Default)]
pub(crate) struct CrawlHistoryLedger(Arc<Mutex<Rows>>);

impl CrawlHistoryLedger {
    pub(super) fn record(&self, room_id: &str, turn: CrawlTurn, result: &HistoryCrawlPageResult) {
        let mut rows = self.0.lock().unwrap_or_else(|poison| poison.into_inner());
        let mut entry = match rows.rooms.iter().position(|entry| entry.room_id == room_id) {
            Some(index) => rows.rooms.remove(index).expect("the row was just found"),
            None => {
                if rows.rooms.len() == MAX_LEDGER_ROOMS {
                    rows.rooms.pop_front();
                    rows.dropped_rooms += 1;
                }
                Entry {
                    room_id: room_id.to_owned(),
                    row: CrawlRoomHistory::default(),
                    recent_reads: VecDeque::new(),
                }
            }
        };
        for read in &turn.reads {
            if entry.recent_reads.contains(read) {
                entry.row.local_repeated_reads += 1;
            } else {
                if entry.recent_reads.len() == RECENT_READS {
                    entry.recent_reads.pop_front();
                }
                entry.recent_reads.push_back(*read);
            }
        }
        entry.row.add(turn, result);
        rows.rooms.push_back(entry);
    }

    /// The rows, and how many made place for another room.
    pub(crate) fn snapshot(&self) -> (Vec<(String, CrawlRoomHistory)>, u64) {
        let rows = self.0.lock().unwrap_or_else(|poison| poison.into_inner());
        (
            rows.rooms
                .iter()
                .map(|entry| (entry.room_id.clone(), entry.row))
                .collect(),
            rows.dropped_rooms,
        )
    }

    #[cfg(test)]
    pub(crate) fn record_turn_for_test(&self, room_id: &str) {
        let checkpoint =
            super::HistoryCrawlCheckpoint::new(room_id.to_owned(), Default::default(), 0, false);
        let result = HistoryCrawlPageResult::Preempted { checkpoint };
        self.record(room_id, CrawlTurn::default(), &result);
    }

    #[cfg(test)]
    pub(crate) fn room(&self, room_id: &str) -> Option<CrawlRoomHistory> {
        self.snapshot()
            .0
            .into_iter()
            .find_map(|(id, row)| (id == room_id).then_some(row))
    }
}

impl CrawlRoomHistory {
    fn add(&mut self, turn: CrawlTurn, result: &HistoryCrawlPageResult) {
        let counts = turn.counts;
        self.turns += 1;
        self.local_turns +=
            u64::from(counts.server.attempts == 0 && counts.interrupted_requests == 0);
        self.local_pages += counts.local_pages;
        self.local_chunks += counts.local_chunks;
        self.local_events += counts.local_events;
        self.local_cursor_moves += counts.local_cursor_moves;
        self.undecryptable_events += counts.undecryptable_events;
        self.indexed_items += counts.indexed_items;
        self.adjacent_gaps += counts.adjacent_gaps;
        self.interrupted_requests += counts.interrupted_requests;
        self.server += counts.server;

        let retry = turn.retry.or(match result {
            HistoryCrawlPageResult::Success { .. } => None,
            HistoryCrawlPageResult::Failed { .. } => Some(CrawlRetryReason::StoreFailed),
            HistoryCrawlPageResult::Preempted { .. } => Some(CrawlRetryReason::Preempted),
            HistoryCrawlPageResult::Rejected { .. } => Some(CrawlRetryReason::PolicyExcluded),
        });
        if let Some(reason) = retry {
            self.retries[reason as usize] += 1;
            self.last_retry = Some(reason);
        }
        if let Some(gap) = turn.gap {
            self.gap = gap;
        }
        if let Some(coverage) = turn.coverage {
            self.coverage = coverage;
        }
    }
}
