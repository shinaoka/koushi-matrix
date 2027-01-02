//! Search history crawler: pages older room events through the room's persisted
//! event chunks, decrypts them locally, indexes them in the encrypted ngram
//! index, and forwards Files metadata to the body-free document store.
//!
//! Reading persisted chunks instead of driving shared cache pagination is what
//! keeps indexing from hydrating history: `run_backwards_once` inserts every
//! page it reads into the shared room-timeline linked chunk, which left every
//! crawled room's whole history resident. At a gap in a room's persisted
//! history the crawl asks the server about that gap, and the SDK stores the
//! answer in the gap's place without loading anything above it (#2724). An
//! attempt that fails therefore leaves nothing to walk again. The crawl
//! indexes, advances and certifies only what it then reads from the persisted
//! chunks, from its last committed cursor and anchor: an answer proves no
//! coverage.
//!
//! An attempt at a gap made progress when the gap moved, closed or was gone, or
//! when committed coverage moved. Nothing else counts, and a gap that did none
//! of this stays in the store with the room incomplete until a later attempt.
//!
//! Multiple bounded history fetch pages of the same room are grouped into one
//! local index commit transaction, capped by event count, estimated bytes, and
//! elapsed time (#2688). Only once that commit is acknowledged does the crawl
//! checkpoint advance. A durable mid-crawl checkpoint may be recorded for an
//! unfinished crawl alongside the room's starting newest event
//! id so an interrupted crawl resumes below the last saved checkpoint without
//! dropping events. A batch committed but not yet saved in the checkpoint is
//! delivered again after a restart, and the document versions the committed
//! index already holds are not written again.
//!
//! Media file bytes are never fetched; only MXC URIs, filenames, captions and
//! metadata are indexed. This keeps the crawler a text-only backfill worker.

mod history_ledger;

use std::collections::{HashSet, VecDeque};
use std::sync::Arc;
use std::time::Duration;

use koushi_diagnostics::{
    DiagnosticEvent, DiagnosticField, DiagnosticLevel, HistoryMetric, HistoryOrigin,
    increment_history_metric, record,
};
use koushi_search::{AttachmentDocument, SensitiveString};
use koushi_state::{
    AttachmentKind, SearchCrawlerFailureKind, SearchCrawlerSettings, SearchCrawlerSpeed,
};
use matrix_sdk::event_cache::RoomStoredGapTransition;
use serde_json::Value;

pub(crate) use self::history_ledger::CrawlHistoryLedger;
use self::history_ledger::CrawlTurn;
#[cfg(test)]
pub(crate) use self::history_ledger::MAX_LEDGER_ROOMS;
pub use self::history_ledger::{CrawlCoverage, CrawlGapState, CrawlRetryReason, CrawlRoomHistory};
use crate::account_work::{AccountWorkPermit, AccountWorkScheduler};
use crate::executor;
use crate::search::SearchIndexMessage;
use crate::startup_trace::{self, StartupPhase};

const BATCH_SIZE_FAST: u32 = 200;
const BATCH_SIZE_STANDARD: u32 = 100;

/// Default caps for grouping bounded history fetch pages of one room into a
/// single local Tantivy index commit (#2688).
///
/// Decoupled from `BATCH_SIZE_STANDARD` / `BATCH_SIZE_FAST` so history stays
/// fetched in bounded pages while local indexing commits far less frequently.
/// Gap repair (`CrawlHistorySource::Network`) requests at most one bounded
/// `/messages` page per `AccountWorkPermit` so homeserver pacing is preserved
/// and each page (`<= BATCH_SIZE_FAST = 200`) stays below the pinned SDK's
/// `RoomIndex` recent-root dedup window (256).
pub(crate) const DEFAULT_HISTORY_COMMIT_MAX_EVENTS: usize = 1_000;
pub(crate) const DEFAULT_HISTORY_COMMIT_MAX_BYTES: usize = 2 * 1024 * 1024;
pub(crate) const DEFAULT_HISTORY_COMMIT_MAX_ELAPSED: Duration = Duration::from_secs(2);
/// Upper bound on bounded fetch pages per crawl turn even when pages hold only
/// non-indexable events (state, reactions, UTDs), keeping permit duration and
/// room/account fairness bounded.
pub(crate) const DEFAULT_HISTORY_COMMIT_MAX_PAGES: usize = 32;

/// Bounds for grouping several history fetch pages into one local index commit.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct HistoryCommitLimits {
    pub max_events: usize,
    pub max_bytes: usize,
    pub max_elapsed: Duration,
    pub max_pages: usize,
}

impl Default for HistoryCommitLimits {
    fn default() -> Self {
        Self {
            max_events: DEFAULT_HISTORY_COMMIT_MAX_EVENTS,
            max_bytes: DEFAULT_HISTORY_COMMIT_MAX_BYTES,
            max_elapsed: DEFAULT_HISTORY_COMMIT_MAX_ELAPSED,
            max_pages: DEFAULT_HISTORY_COMMIT_MAX_PAGES,
        }
    }
}

/// Injectable monotonic clock for deterministic history-batching tests (#2688).
pub(crate) trait CrawlClock: Send + Sync {
    fn now(&self) -> Duration;
}

struct ExecutorCrawlClock {
    origin: executor::Instant,
}

impl ExecutorCrawlClock {
    fn new() -> Self {
        Self {
            origin: executor::Instant::now(),
        }
    }
}

impl CrawlClock for ExecutorCrawlClock {
    fn now(&self) -> Duration {
        self.origin.elapsed()
    }
}

/// What one crawl turn does before reading the room's persisted chunks.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum CrawlHistorySource {
    /// Nothing: walk the persisted chunks, newest chunk first. Never inserts
    /// into the shared room-timeline linked chunk and never reaches the
    /// network.
    Store,
    /// The walk stopped at a gap: first ask `/messages` once about that gap and
    /// store the answer in its place.
    Network,
}

/// Validated older resume cursor saved while a resumed crawl first catches up
/// newer events / sync gaps above the committed prefix (#2688).
#[derive(Clone)]
pub(crate) struct DeferredResumeCheckpoint {
    pub persisted_cursor: koushi_sdk::MatrixPersistedEventCursor,
    pub anchor_event_id: String,
    pub original_latest_event_id_at_start: String,
    pub original_store_tail_event_id: Option<String>,
}

#[derive(Clone)]
pub(crate) struct HistoryCrawlCheckpoint {
    pub room_id: String,
    pub processed: u64,
    pub indexed: u64,
    pub pending_redactions: HashSet<String>,
    pub settings: SearchCrawlerSettings,
    pub settings_generation: u64,
    pub manual: bool,
    /// Origin attributed to this crawl's shared persisted reads and index work.
    pub read_origin: HistoryOrigin,
    /// True until the crawl's first page has run.
    pub first_page: bool,
    /// Catch-up crawl of a completed room (#996): the latest event id recorded
    /// when the room last completed. The crawl indexes only what is newer and
    /// completes once it reaches this event.
    pub catch_up_after: Option<String>,
    /// The room's latest event id (from the room list) when the first page
    /// started; recorded as the room's catch-up boundary on completion.
    pub latest_event_id_at_start: Option<String>,
    /// Newest event id present in the persisted store when the committed prefix
    /// was scanned; checked under the store lock on resume to detect sync gaps
    /// or newer events (including redactions) that arrived while stopped (#2688).
    pub store_tail_event_id: Option<String>,
    /// Older resume cursor waiting behind a tail/gap catch-up (#2688).
    pub deferred_resume: Option<DeferredResumeCheckpoint>,
    /// Where this crawl is reading from.
    pub history_source: CrawlHistorySource,
    /// Oldest persisted chunk the crawl has consumed; it reads below this.
    pub persisted_cursor: Option<koushi_sdk::MatrixPersistedEventCursor>,
    /// Oldest event id observed in the chunk named by `persisted_cursor`,
    /// persisted alongside the cursor to validate cross-session resumes (#2688).
    pub persisted_cursor_anchor_event_id: Option<String>,
    /// Whether `persisted_cursor` was restored from durable progress and must
    /// be validated against the room's persisted store before reading from it.
    pub resume_cursor_needs_validation: bool,
    /// Whether this crawl resumed from a durable mid-crawl checkpoint (#2688).
    pub resumed_from_durable: bool,
    /// Last gap observed by the persisted walk; never saved durably.
    gap_position: Option<koushi_sdk::MatrixPersistedGapPosition>,
    /// Bounds for grouping multiple bounded fetch pages into one index commit.
    pub commit_limits: HistoryCommitLimits,
    /// Optional injectable clock for deterministic elapsed-time cap tests.
    pub clock: Option<Arc<dyn CrawlClock>>,
    /// Where this crawl's turns are counted, per room (#2900).
    pub history_ledger: CrawlHistoryLedger,
}

impl HistoryCrawlCheckpoint {
    pub fn new(
        room_id: String,
        settings: SearchCrawlerSettings,
        settings_generation: u64,
        manual: bool,
    ) -> Self {
        Self {
            room_id,
            processed: 0,
            indexed: 0,
            pending_redactions: HashSet::new(),
            settings,
            settings_generation,
            manual,
            read_origin: HistoryOrigin::Crawler,
            first_page: true,
            catch_up_after: None,
            latest_event_id_at_start: None,
            store_tail_event_id: None,
            deferred_resume: None,
            history_source: CrawlHistorySource::Store,
            persisted_cursor: None,
            persisted_cursor_anchor_event_id: None,
            resume_cursor_needs_validation: false,
            resumed_from_durable: false,
            gap_position: None,
            commit_limits: HistoryCommitLimits::default(),
            clock: None,
            history_ledger: CrawlHistoryLedger::default(),
        }
    }

    /// Resume checkpoint for an unfinished crawl whose prefix
    /// up to `persisted_cursor` already committed to the local index (#2688).
    pub fn resume(
        room_id: String,
        settings: SearchCrawlerSettings,
        settings_generation: u64,
        persisted_cursor: koushi_sdk::MatrixPersistedEventCursor,
        resume: &crate::store::search_progress::RoomCrawlResumeCheckpoint,
        counts: (u64, u64),
    ) -> Self {
        Self {
            processed: counts.0,
            indexed: counts.1,
            first_page: false,
            latest_event_id_at_start: Some(resume.latest_event_id_at_start.clone()),
            store_tail_event_id: resume
                .store_tail_event_id
                .clone()
                .or_else(|| Some(resume.latest_event_id_at_start.clone())),
            deferred_resume: None,
            history_source: CrawlHistorySource::Store,
            persisted_cursor: Some(persisted_cursor),
            persisted_cursor_anchor_event_id: Some(resume.anchor_event_id.clone()),
            resume_cursor_needs_validation: true,
            resumed_from_durable: true,
            pending_redactions: resume.pending_redactions.iter().cloned().collect(),
            ..Self::new(room_id, settings, settings_generation, false)
        }
    }

    /// Catch-up checkpoint for a completed room whose latest event changed
    /// (#996). Counts carry over so the room row keeps its totals.
    pub fn catch_up(
        room_id: String,
        settings: SearchCrawlerSettings,
        settings_generation: u64,
        after_event_id: String,
        processed: u64,
        indexed: u64,
    ) -> Self {
        Self {
            processed,
            indexed,
            catch_up_after: Some(after_event_id),
            ..Self::new(room_id, settings, settings_generation, false)
        }
    }

    /// Whether this checkpoint reads the room from its newest event, so it
    /// covers any change that arrived before its first page ran.
    ///
    /// A continuation, a resumed durable checkpoint, a catch-up, or a crawl
    /// whose page already ran starts from a position it reached earlier and
    /// cannot cover what it passed (#1781).
    pub fn starts_over(&self) -> bool {
        self.first_page
            && self.processed == 0
            && self.catch_up_after.is_none()
            && !self.resumed_from_durable
    }
}

pub(crate) enum HistoryCrawlPageResult {
    Success {
        checkpoint: HistoryCrawlCheckpoint,
        messages: Vec<SearchIndexMessage>,
        completed: bool,
        work_permit: Option<AccountWorkPermit>,
    },
    Failed {
        checkpoint: HistoryCrawlCheckpoint,
        kind: SearchCrawlerFailureKind,
    },
    /// The gate cancelled this page so a user-visible pagination could run.
    /// The checkpoint is unchanged and must be re-queued (no progress lost).
    Preempted { checkpoint: HistoryCrawlCheckpoint },
    /// The local indexing policy excluded the room (#2780), so this page read or
    /// committed nothing that counts. The checkpoint is the last committed one:
    /// it never moves past history that was not indexed.
    Rejected { checkpoint: HistoryCrawlCheckpoint },
}

/// One page of persisted history plus what the caller needs to continue.
struct CrawlPage {
    /// Events the persisted walk returned, newest first.
    events: Vec<matrix_sdk::deserialized_responses::TimelineEvent>,
    /// Chunk cursor for each event in `events`.
    event_cursors: Vec<koushi_sdk::MatrixPersistedEventCursor>,
    /// Persisted cursor to resume from.
    next: Option<koushi_sdk::MatrixPersistedEventCursor>,
    /// Position in `events` at which the walk crossed a gap chunk, i.e. where
    /// the page stops being contiguous with what the crawl already consumed.
    gap_at: Option<usize>,
    gap_position: Option<koushi_sdk::MatrixPersistedGapPosition>,
}

enum CrawlPageOutcome {
    Page(CrawlPage),
    /// The server did not answer, or its answer left the gap as it was.
    GapUnresolved,
    /// A persisted cursor was invalidated under the store read lock (for
    /// example after a timeline reset): do not record completion; reset and
    /// re-scan from the newest event.
    CursorInvalidated,
    /// Newer events or a sync gap now exist above the committed cursor/tail:
    /// catch up the new tail (and repair any sync gap) before committing older
    /// chunks so redactions inside the gap are never missed (#2688).
    TailAdvanced {
        newest_event_id: Option<String>,
    },
}

fn reset_invalidated_persisted_cursor(checkpoint: &mut HistoryCrawlCheckpoint) {
    checkpoint.first_page = true;
    checkpoint.persisted_cursor = None;
    checkpoint.persisted_cursor_anchor_event_id = None;
    checkpoint.store_tail_event_id = None;
    checkpoint.deferred_resume = None;
    checkpoint.processed = 0;
    checkpoint.indexed = 0;
    checkpoint.pending_redactions.clear();
    checkpoint.resume_cursor_needs_validation = false;
    checkpoint.resumed_from_durable = false;
    checkpoint.history_source = CrawlHistorySource::Store;
    checkpoint.gap_position = None;
}

const RECENT_CURSOR_READS: usize = 64;

pub(crate) type CursorReadKey = (u64, u64, u64);

static RECENT_CURSOR_READS_LEDGER: std::sync::OnceLock<std::sync::Mutex<VecDeque<CursorReadKey>>> =
    std::sync::OnceLock::new();

fn hash_optional(value: Option<&str>) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

fn cursor_read_key(
    room_id: &str,
    cursor: Option<koushi_sdk::MatrixPersistedEventCursor>,
    anchor: Option<&str>,
) -> CursorReadKey {
    let room = hash_optional(Some(room_id));
    let cursor_id = cursor
        .map(|cursor| hash_optional(Some(&cursor.as_stable_id())))
        .unwrap_or(u64::MAX);
    (room, cursor_id, hash_optional(anchor))
}

/// Record one cursor read in `recent`, returning whether it repeated a key
/// still in the bounded ring.
fn note_crawler_cursor_read_in(
    recent: &mut VecDeque<CursorReadKey>,
    room_id: &str,
    cursor: Option<koushi_sdk::MatrixPersistedEventCursor>,
    anchor: Option<&str>,
) -> bool {
    let key = cursor_read_key(room_id, cursor, anchor);
    if recent.contains(&key) {
        return true;
    }
    if recent.len() >= RECENT_CURSOR_READS {
        recent.pop_front();
    }
    recent.push_back(key);
    false
}

fn note_crawler_cursor_read(
    room_id: &str,
    cursor: Option<koushi_sdk::MatrixPersistedEventCursor>,
    anchor: Option<&str>,
) {
    let ledger = RECENT_CURSOR_READS_LEDGER.get_or_init(|| std::sync::Mutex::new(VecDeque::new()));
    let mut recent = ledger.lock().unwrap_or_else(|poison| poison.into_inner());
    if note_crawler_cursor_read_in(&mut recent, room_id, cursor, anchor) {
        increment_history_metric(
            HistoryOrigin::Crawler,
            HistoryMetric::CrawlerRepeatedCursorReads,
        );
    }
}

/// Forget that a page started to read the store from `checkpoint`'s position,
/// and tell whether one did.
#[cfg(test)]
pub(crate) fn take_started_store_read_for_test(checkpoint: &HistoryCrawlCheckpoint) -> bool {
    let key = cursor_read_key(
        &checkpoint.room_id,
        checkpoint.persisted_cursor,
        checkpoint.persisted_cursor_anchor_event_id.as_deref(),
    );
    let Some(ledger) = RECENT_CURSOR_READS_LEDGER.get() else {
        return false;
    };
    let mut recent = ledger.lock().unwrap_or_else(|poison| poison.into_inner());
    let before = recent.len();
    recent.retain(|read| *read != key);
    recent.len() != before
}

/// Deterministic repeat-detection entry point over a local ring and ledger.
#[cfg(test)]
pub(crate) fn note_crawler_cursor_read_in_for_test(
    recent: &mut VecDeque<CursorReadKey>,
    ledger: &koushi_diagnostics::HistoryCounterLedger,
    room_id: &str,
    cursor: Option<koushi_sdk::MatrixPersistedEventCursor>,
    anchor: Option<&str>,
) {
    if note_crawler_cursor_read_in(recent, room_id, cursor, anchor) {
        ledger.increment(
            HistoryOrigin::Crawler,
            HistoryMetric::CrawlerRepeatedCursorReads,
        );
    }
}

fn trace_crawler_page(
    level: DiagnosticLevel,
    outcome: &'static str,
    source: CrawlHistorySource,
    processed: u64,
    indexed: u64,
    page_items: u64,
) {
    let (history_source, timeline_reuse) = match source {
        CrawlHistorySource::Store => ("persisted_chunks", "not_hydrated"),
        CrawlHistorySource::Network => ("sdk_stored_gap", "not_hydrated"),
    };
    record(
        DiagnosticEvent::new(level, "core.startup", "crawler_page")
            .field(DiagnosticField::token("outcome", outcome))
            .field(DiagnosticField::token("history_source", history_source))
            .field(DiagnosticField::token("timeline_reuse", timeline_reuse))
            .field(DiagnosticField::token("persistence", "sdk_linked_chunks"))
            .field(DiagnosticField::count("processed", processed))
            .field(DiagnosticField::count("indexed", indexed))
            .field(DiagnosticField::count("page_items", page_items)),
    );
}

pub(crate) fn spawn_history_crawl_page(
    session: Arc<koushi_sdk::MatrixClientSession>,
    account_work: AccountWorkScheduler,
    checkpoint: HistoryCrawlCheckpoint,
) -> executor::JoinHandle<HistoryCrawlPageResult> {
    executor::spawn(run_history_crawl_page(session, account_work, checkpoint))
}

pub(crate) async fn run_history_crawl_page(
    session: Arc<koushi_sdk::MatrixClientSession>,
    account_work: AccountWorkScheduler,
    checkpoint: HistoryCrawlCheckpoint,
) -> HistoryCrawlPageResult {
    let ledger = checkpoint.history_ledger.clone();
    let room_id = checkpoint.room_id.clone();
    let paused = checkpoint.settings.speed == SearchCrawlerSpeed::Paused;
    let mut turn = CrawlTurn::default();
    let result = run_crawl_turn(session, account_work, checkpoint, &mut turn).await;
    if !paused {
        ledger.record(&room_id, turn, &result);
    }
    result
}

async fn run_crawl_turn(
    session: Arc<koushi_sdk::MatrixClientSession>,
    account_work: AccountWorkScheduler,
    mut checkpoint: HistoryCrawlCheckpoint,
    turn: &mut CrawlTurn,
) -> HistoryCrawlPageResult {
    if checkpoint.settings.speed == SearchCrawlerSpeed::Paused {
        return HistoryCrawlPageResult::Success {
            checkpoint,
            messages: Vec::new(),
            completed: true,
            work_permit: None,
        };
    }
    increment_history_metric(HistoryOrigin::Crawler, HistoryMetric::CrawlerAttempts);

    let parsed_room_id = match checkpoint.room_id.parse::<matrix_sdk::ruma::OwnedRoomId>() {
        Ok(id) => id,
        Err(_) => {
            turn.retry = Some(CrawlRetryReason::RoomMissing);
            return HistoryCrawlPageResult::Failed {
                checkpoint,
                kind: SearchCrawlerFailureKind::RoomNotFound,
            };
        }
    };

    if session.client().get_room(&parsed_room_id).is_none() {
        turn.retry = Some(CrawlRetryReason::RoomMissing);
        return HistoryCrawlPageResult::Failed {
            checkpoint,
            kind: SearchCrawlerFailureKind::RoomNotFound,
        };
    }

    let batch_size = crawl_batch_size(checkpoint.settings.speed);
    let mut catch_up_after = checkpoint.catch_up_after.clone();
    // History comes from the room's persisted chunks, which the SDK owns and
    // which the encrypted store keeps on disk. Reading them does not insert
    // anything into the shared linked chunk, so indexing does not leave the
    // room's history resident. History the local store does not hold (a gap) is
    // fetched into the store, and then read from there like the rest.
    let work_permit = account_work.acquire_crawl_page(checkpoint.manual).await;
    // A durable resume without both a cursor and its anchor cannot be
    // validated under the store read lock; reset and re-scan without recording
    // completion (#2688).
    if checkpoint.resume_cursor_needs_validation
        && (checkpoint.persisted_cursor.is_none()
            || checkpoint.persisted_cursor_anchor_event_id.is_none())
    {
        increment_history_metric(
            HistoryOrigin::Crawler,
            HistoryMetric::CrawlerResumeUnvalidatedResets,
        );
        turn.retry = Some(CrawlRetryReason::PositionInvalid);
        reset_invalidated_persisted_cursor(&mut checkpoint);
        return HistoryCrawlPageResult::Success {
            checkpoint,
            messages: Vec::new(),
            completed: false,
            work_permit: Some(work_permit),
        };
    }

    let batch_source = checkpoint.history_source;
    // Snapshot the last committed checkpoint so a preemption or an index commit
    // failure never advances the checkpoint past committed pages.
    let mut committed_checkpoint = checkpoint.clone();
    let gap_at_start = checkpoint.gap_position.clone();

    let default_clock;
    let configured_clock = checkpoint.clock.clone();
    let clock: &dyn CrawlClock = match configured_clock.as_deref() {
        Some(clock) => clock,
        None => {
            default_clock = ExecutorCrawlClock::new();
            &default_clock
        }
    };
    let batch_started = clock.now();
    let limits = checkpoint.commit_limits;
    let max_pages = limits.max_pages.max(1);

    let max_events = limits.max_events.max(1);
    let max_bytes = limits.max_bytes.max(1);
    let mut seen_event_ids = HashSet::new();
    let mut index_messages = Vec::new();
    let mut index_events = Vec::new();
    let mut committed_bytes = 0usize;
    let mut total_chunk_len = 0u64;
    let mut completed = false;
    // One request per permit, however many persisted pages the turn goes on to
    // read.
    let mut gap_to_resolve = match batch_source {
        CrawlHistorySource::Network => checkpoint.gap_position.clone(),
        CrawlHistorySource::Store => None,
    };
    let mut resolved = None;

    let mut pages_read = 0usize;
    while pages_read < max_pages {
        // #2780: nothing is read for search, from the store or the network, for
        // a room the policy excludes. The policy can change while this page
        // waits for its permit or between two persisted pages.
        if !session.search_indexing_allows_room(&committed_checkpoint.room_id) {
            return HistoryCrawlPageResult::Rejected {
                checkpoint: committed_checkpoint,
            };
        }
        let persisted_cursor = checkpoint.persisted_cursor;
        let persisted_anchor = checkpoint.persisted_cursor_anchor_event_id.clone();
        let expected_tail = if persisted_cursor.is_some()
            && catch_up_after.is_none()
            && checkpoint.deferred_resume.is_none()
        {
            checkpoint
                .store_tail_event_id
                .clone()
                .or_else(|| checkpoint.latest_event_id_at_start.clone())
        } else {
            None
        };
        let page_started = Some(startup_trace::now());
        let page_result = tokio::select! {
            biased;
            // A waiting timeline pagination cancels the crawler: yield the gate
            // immediately and return the last committed checkpoint so no
            // uncommitted pages advance progress or hold the permit across a
            // Tantivy commit.
            _ = work_permit.cancelled() => {
                increment_history_metric(HistoryOrigin::Crawler, HistoryMetric::CrawlerRetries);
                startup_trace::trace_crawler_preempted();
                forget_resolved_gap(&mut committed_checkpoint, resolved);
                turn.gap = match resolved {
                    Some(transition) => gap_state_after(transition),
                    None if turn.counts.interrupted_requests > 0 => Some(CrawlGapState::Unknown),
                    None => None,
                };
                return HistoryCrawlPageResult::Preempted {
                    checkpoint: committed_checkpoint,
                };
            }
            result = async {
                if let Some(gap) = gap_to_resolve.take() {
                    turn.counts.interrupted_requests = 1;
                    let gap_started = std::time::Instant::now();
                    let gap_before = koushi_sdk::persisted_read_sample(&session).await;
                    let outcome = koushi_sdk::resolve_persisted_gap(
                        &session,
                        &checkpoint.room_id,
                        &gap,
                        batch_size as u16,
                    )
                    .await;
                    let gap_after = koushi_sdk::persisted_read_sample(&session).await;
                    koushi_sdk::record_persisted_read_delta(
                        HistoryOrigin::GapRepair,
                        gap_before,
                        gap_after,
                        gap_started.elapsed(),
                        outcome
                            .as_ref()
                            .map_or(0, |outcome| outcome.counts.server_events),
                    );
                    let outcome = outcome.map_err(|_| ())?;
                    turn.counts.interrupted_requests = 0;
                    turn.counts.server += outcome.counts;
                    resolved = Some(outcome.transition);
                    if matches!(
                        outcome.transition,
                        RoomStoredGapTransition::Unchanged
                            | RoomStoredGapTransition::RequestFailed
                    ) {
                        // The store is as the crawl left it: nothing to read.
                        return Ok(CrawlPageOutcome::GapUnresolved);
                    }
                }
                // Re-validate the cursor against its anchor under the exact
                // same store lock that reads the page (#2688).
                note_crawler_cursor_read(
                    &checkpoint.room_id,
                    persisted_cursor,
                    persisted_anchor.as_deref(),
                );
                let validated_cursor = match (persisted_cursor, persisted_anchor.as_deref()) {
                    (Some(cursor), Some(anchor)) => Some((cursor, anchor)),
                    (Some(_), None) => {
                        return Ok::<_, ()>(CrawlPageOutcome::CursorInvalidated);
                    }
                    (None, _) => None,
                };
                let outcome = koushi_sdk::persisted_room_event_page_validated(
                    &session,
                    &checkpoint.room_id,
                    validated_cursor,
                    expected_tail.as_deref(),
                    batch_size as usize,
                    checkpoint.read_origin,
                )
                .await
                .map_err(|_| ())?;
                Ok::<_, ()>(match outcome {
                    koushi_sdk::MatrixPersistedEventPageOutcome::Page(page) => {
                        turn.note_page(
                            &checkpoint.room_id,
                            persisted_cursor,
                            persisted_anchor.as_deref(),
                            &page,
                        );
                        CrawlPageOutcome::Page(CrawlPage {
                            events: page.events,
                            event_cursors: page.event_cursors,
                            next: page.next,
                            gap_at: page.gap_at,
                            gap_position: page.gap_position,
                        })
                    }
                    koushi_sdk::MatrixPersistedEventPageOutcome::CursorInvalidated => {
                        CrawlPageOutcome::CursorInvalidated
                    }
                    koushi_sdk::MatrixPersistedEventPageOutcome::TailAdvanced {
                        newest_event_id,
                    } => CrawlPageOutcome::TailAdvanced { newest_event_id },
                })
            } => result,
        };
        startup_trace::trace_phase(StartupPhase::CrawlerPage, page_started);
        forget_resolved_gap(&mut committed_checkpoint, resolved);
        let page = match page_result {
            Ok(CrawlPageOutcome::Page(page)) => {
                checkpoint.resume_cursor_needs_validation = false;
                pages_read += 1;
                page
            }
            Ok(CrawlPageOutcome::TailAdvanced { newest_event_id }) => {
                increment_history_metric(
                    HistoryOrigin::Crawler,
                    HistoryMetric::CrawlerTailAdvanced,
                );
                // Newer events or a sync gap arrived above the committed
                // cursor/tail (e.g. while stopped). Catch up from the current
                // tail down to the prior tail boundary — repairing any sync gap
                // so redactions inside it are collected — BEFORE committing
                // older chunks below the cursor (#2688).
                if let (Some(cursor), Some(anchor), Some(boundary)) = (
                    committed_checkpoint.persisted_cursor,
                    committed_checkpoint
                        .persisted_cursor_anchor_event_id
                        .clone(),
                    committed_checkpoint
                        .store_tail_event_id
                        .clone()
                        .or_else(|| committed_checkpoint.latest_event_id_at_start.clone()),
                ) {
                    let original_latest = committed_checkpoint
                        .latest_event_id_at_start
                        .clone()
                        .unwrap_or_else(|| boundary.clone());
                    let original_store_tail = committed_checkpoint.store_tail_event_id.clone();
                    let deferred = DeferredResumeCheckpoint {
                        persisted_cursor: cursor,
                        anchor_event_id: anchor,
                        original_latest_event_id_at_start: original_latest,
                        original_store_tail_event_id: original_store_tail,
                    };
                    checkpoint = committed_checkpoint.clone();
                    checkpoint.deferred_resume = Some(deferred);
                    checkpoint.catch_up_after = Some(boundary);
                    checkpoint.latest_event_id_at_start = newest_event_id
                        .clone()
                        .or(checkpoint.latest_event_id_at_start);
                    checkpoint.store_tail_event_id = newest_event_id;
                    checkpoint.first_page = true;
                    checkpoint.persisted_cursor = None;
                    checkpoint.persisted_cursor_anchor_event_id = None;
                    checkpoint.resume_cursor_needs_validation = false;
                    if pages_read == 0 {
                        catch_up_after = checkpoint.catch_up_after.clone();
                        continue;
                    }
                    return HistoryCrawlPageResult::Success {
                        checkpoint,
                        messages: Vec::new(),
                        completed: false,
                        work_permit: Some(work_permit),
                    };
                }
                reset_invalidated_persisted_cursor(&mut checkpoint);
                return HistoryCrawlPageResult::Success {
                    checkpoint,
                    messages: Vec::new(),
                    completed: false,
                    work_permit: Some(work_permit),
                };
            }
            Ok(CrawlPageOutcome::CursorInvalidated) => {
                increment_history_metric(
                    HistoryOrigin::Crawler,
                    HistoryMetric::CrawlerCursorInvalidations,
                );
                // Do not commit a partial pre-reset batch and do not record
                // `backfill_complete`: reset to a fresh scan from newest.
                turn.retry = Some(CrawlRetryReason::PositionInvalid);
                if gap_at_start.is_some() {
                    turn.gap = Some(CrawlGapState::InvalidAfterReset);
                }
                turn.coverage = Some(CrawlCoverage::Unknown);
                reset_invalidated_persisted_cursor(&mut checkpoint);
                trace_crawler_page(
                    DiagnosticLevel::Warn,
                    "cursor_invalidated",
                    batch_source,
                    0,
                    0,
                    0,
                );
                return HistoryCrawlPageResult::Success {
                    checkpoint,
                    messages: Vec::new(),
                    completed: false,
                    work_permit: Some(work_permit),
                };
            }
            Ok(CrawlPageOutcome::GapUnresolved) => {
                let answered = resolved == Some(RoomStoredGapTransition::Unchanged);
                (turn.retry, turn.gap) = if answered {
                    increment_history_metric(
                        HistoryOrigin::Crawler,
                        HistoryMetric::CrawlerEmptyPageFailures,
                    );
                    (
                        Some(CrawlRetryReason::GapUnchanged),
                        Some(CrawlGapState::Unchanged),
                    )
                } else {
                    (
                        Some(CrawlRetryReason::ServerFailed),
                        Some(CrawlGapState::Unknown),
                    )
                };
                turn.coverage = Some(CrawlCoverage::Incomplete);
                increment_history_metric(HistoryOrigin::Crawler, HistoryMetric::CrawlerRetries);
                trace_crawler_page(
                    DiagnosticLevel::Warn,
                    if answered { "gap_unchanged" } else { "failed" },
                    batch_source,
                    committed_checkpoint.processed,
                    committed_checkpoint.indexed,
                    0,
                );
                return HistoryCrawlPageResult::Failed {
                    checkpoint: committed_checkpoint,
                    kind: SearchCrawlerFailureKind::Sdk,
                };
            }
            Err(_) => {
                turn.retry = Some(CrawlRetryReason::StoreFailed);
                if gap_at_start.is_some() {
                    turn.gap = Some(CrawlGapState::Unknown);
                }
                increment_history_metric(HistoryOrigin::Crawler, HistoryMetric::CrawlerRetries);
                trace_crawler_page(
                    DiagnosticLevel::Warn,
                    "failed",
                    batch_source,
                    committed_checkpoint.processed,
                    committed_checkpoint.indexed,
                    0,
                );
                return HistoryCrawlPageResult::Failed {
                    checkpoint: committed_checkpoint,
                    kind: SearchCrawlerFailureKind::Sdk,
                };
            }
        };

        let CrawlPage {
            events: page_events_owned,
            event_cursors: page_event_cursors,
            next,
            gap_at,
            mut gap_position,
        } = page;
        let page_events = page_events_owned.as_slice();
        // Catch-up completes when a page holds the boundary and the range from
        // the newest event down to it is continuous. Page events are newest
        // first, so the boundary and everything older were indexed before.
        let boundary_in_page = catch_up_after.as_deref().and_then(|boundary| {
            page_events
                .iter()
                .position(|event| event.event_id().is_some_and(|id| id.as_str() == boundary))
        });
        // A boundary found in a page is only proof of catch-up when the range
        // from the tail down to it is continuous. A page can cross a gap chunk,
        // in which case the events inside that gap were never delivered locally
        // and must not be skipped: the crawl repairs the gap through
        // back-pagination instead of acknowledging catch-up.
        let boundary_is_continuous =
            boundary_in_page.is_some_and(|position| gap_at.is_none_or(|gap| position < gap));
        let reached_catch_up_boundary = catch_up_after.is_some() && boundary_is_continuous;
        // Never commit events older than an unrepaired store gap before the
        // gap itself is fetched via back-pagination: a redaction inside that
        // gap could otherwise be missed while older originals become
        // searchable (#2688).
        let store_gap_stop = if reached_catch_up_boundary {
            None
        } else {
            gap_at
        };
        let effective_end = match (boundary_in_page, store_gap_stop) {
            (Some(position), Some(gap)) => position.min(gap),
            (Some(position), None) => position,
            (None, Some(gap)) => gap,
            (None, None) => page_events.len(),
        };
        let page_events = &page_events[..effective_end];
        // The newest event the crawl reads is the tail it later resumes above.
        if persisted_cursor.is_none() && checkpoint.store_tail_event_id.is_none() {
            checkpoint.store_tail_event_id = page_events
                .first()
                .and_then(|event| event.event_id().map(ToString::to_string));
            if checkpoint.deferred_resume.is_some() && checkpoint.latest_event_id_at_start.is_none()
            {
                checkpoint.latest_event_id_at_start = checkpoint.store_tail_event_id.clone();
            }
        }
        // The walk reached the oldest stored chunk without meeting a gap.
        let reached_start = next.is_none() && gap_at.is_none();
        let page_completed = reached_catch_up_boundary || reached_start;

        // Process page events in order, enforcing the count and 2 MiB byte caps
        // strictly on what is actually committed (the first N entries of a
        // page), never on scanned non-indexable events (#2688).
        let mut consumed = 0usize;
        let mut hit_commit_cap = false;
        for (idx, timeline_event) in page_events.iter().enumerate() {
            let event_id = timeline_event.event_id().map(ToString::to_string);
            if event_id
                .as_ref()
                .is_some_and(|id| seen_event_ids.contains(id))
            {
                consumed = idx + 1;
                continue;
            }
            let json = timeline_event.kind.raw().json().get();
            let parsed_value = if timeline_event.kind.is_utd() {
                None
            } else {
                serde_json::from_str::<Value>(json).ok()
            };
            let will_commit = parsed_value
                .as_ref()
                .is_some_and(|value| is_sdk_indexable_event(value, &checkpoint.pending_redactions));
            let event_bytes = json.len();

            if will_commit
                && !index_events.is_empty()
                && (index_events.len() >= max_events
                    || committed_bytes.saturating_add(event_bytes) > max_bytes)
            {
                let can_stop_here = consumed == 0 || page_events[consumed - 1].event_id().is_some();
                if can_stop_here {
                    hit_commit_cap = true;
                    break;
                }
            }

            if let Some(id) = event_id {
                seen_event_ids.insert(id);
            }
            checkpoint.processed += 1;
            consumed = idx + 1;

            let Some(value) = parsed_value else {
                continue;
            };
            let message = event_value_to_index_message(
                &checkpoint.room_id,
                &value,
                &checkpoint.settings,
                &mut checkpoint.pending_redactions,
            );
            if will_commit {
                committed_bytes = committed_bytes.saturating_add(event_bytes);
                index_events.push(timeline_event.clone());
            }

            let Some(message) = message else {
                continue;
            };
            if message_already_redacted(&message, &checkpoint.pending_redactions) {
                continue;
            }

            checkpoint.indexed += 1;
            index_messages.push(message);
        }

        total_chunk_len += consumed as u64;

        if hit_commit_cap {
            if consumed > 0 {
                checkpoint.first_page = false;
                advance_cursor(
                    &mut checkpoint,
                    &page_events[..consumed],
                    &page_event_cursors,
                );
            }
            // More of the persisted history is left to read before any gap.
            checkpoint.history_source = CrawlHistorySource::Store;
            break;
        }

        checkpoint.first_page = false;
        let stopped_at_gap = !page_completed && store_gap_stop.is_some();
        if stopped_at_gap {
            // Keep the position of what was consumed: the gap is repaired below
            // it, and the walk continues from there.
            advance_cursor(&mut checkpoint, page_events, &page_event_cursors);
            checkpoint.history_source = CrawlHistorySource::Network;
            checkpoint.gap_position = gap_position.take();
        } else {
            checkpoint.persisted_cursor = next;
            checkpoint.persisted_cursor_anchor_event_id = next.and_then(|_| {
                page_events_owned
                    .last()
                    .and_then(|event| event.event_id().map(ToString::to_string))
            });
            if !page_completed {
                checkpoint.history_source = CrawlHistorySource::Store;
            }
        }

        if page_completed {
            if reached_catch_up_boundary && let Some(deferred) = checkpoint.deferred_resume.take() {
                // Tail catch-up (including any sync gap created while stopped)
                // reached the prior start boundary continuously. Restore the
                // older resume cursor while keeping every redaction discovered
                // in the new tail/gap and the updated tail boundary (#2688).
                checkpoint.history_source = CrawlHistorySource::Store;
                checkpoint.persisted_cursor = Some(deferred.persisted_cursor);
                checkpoint.persisted_cursor_anchor_event_id = Some(deferred.anchor_event_id);
                checkpoint.catch_up_after = None;
                checkpoint.first_page = false;
                checkpoint.resume_cursor_needs_validation = true;
                // Go on below the restored cursor in the same turn: a room that
                // receives an event between every two turns would otherwise
                // only ever catch up and never reach older history.
                catch_up_after = None;
                if pages_read < max_pages
                    && index_events.len() < max_events
                    && committed_bytes < max_bytes
                    && clock.now().saturating_sub(batch_started) < limits.max_elapsed
                {
                    continue;
                }
                // The catch-up page can see the remaining gap below its
                // boundary, even when the batch cap prevents reading from
                // the restored cursor. Ask about it next in that case, or a
                // room that receives an event between every two turns would
                // only ever read the same persisted page again.
                if batch_source == CrawlHistorySource::Network && gap_position.is_some() {
                    checkpoint.history_source = CrawlHistorySource::Network;
                    checkpoint.gap_position = gap_position;
                }
                break;
            }
            checkpoint.deferred_resume = None;
            checkpoint.catch_up_after = None;
            completed = true;
            break;
        }
        if stopped_at_gap {
            break;
        }
        if index_events.len() >= max_events
            || committed_bytes >= max_bytes
            || clock.now().saturating_sub(batch_started) >= limits.max_elapsed
        {
            break;
        }
    }

    note_gap_and_coverage(
        turn,
        &committed_checkpoint,
        &checkpoint,
        gap_at_start.as_ref(),
        resolved,
        completed,
    );

    trace_crawler_page(
        DiagnosticLevel::Debug,
        if completed { "completed" } else { "progress" },
        checkpoint.history_source,
        checkpoint.processed,
        checkpoint.indexed,
        total_chunk_len,
    );

    // A crawl may only advance its checkpoint once the index has committed this
    // batch. The SDK's own indexing runs in a background subscriber that can
    // lag or drop failures, so advancing without this acknowledgement can lose
    // history for search permanently.
    let index_items = index_events.len() as u64;
    let committed_this_turn = match index_page_events(
        &session,
        &checkpoint.room_id,
        index_events,
        limits,
        checkpoint.read_origin,
    )
    .await
    {
        Ok(committed) => committed,
        Err(error) => {
            if matches!(error, koushi_sdk::MatrixSearchError::IndexingDisabled) {
                // Disabled after the read: the history is not in the index, so the
                // checkpoint stays where the last commit left it (#2780).
                return HistoryCrawlPageResult::Rejected {
                    checkpoint: committed_checkpoint,
                };
            }
            turn.retry = Some(CrawlRetryReason::IndexFailed);
            turn.coverage = Some(CrawlCoverage::Incomplete);
            turn.counts.local_cursor_moves = 0;
            trace_crawler_page(
                DiagnosticLevel::Warn,
                "index_failed",
                batch_source,
                committed_checkpoint.processed,
                committed_checkpoint.indexed,
                total_chunk_len,
            );
            return HistoryCrawlPageResult::Failed {
                checkpoint: committed_checkpoint,
                kind: map_search_error(error),
            };
        }
    };
    turn.counts.indexed_items = index_items;
    if committed_this_turn {
        increment_history_metric(HistoryOrigin::Crawler, HistoryMetric::CrawlerCommits);
    }
    // The room's history is indexed: leave one segment for searches to open
    // (#2645). A catch-up only added a few events, and rewriting the room for
    // them would cost more than it saves.
    if completed
        && catch_up_after.is_none()
        && koushi_sdk::merge_room_index_for_origin(
            &session,
            &checkpoint.room_id,
            checkpoint.read_origin,
        )
        .await
        .is_err()
    {
        // The events are committed and searchable all the same.
        trace_crawler_page(
            DiagnosticLevel::Warn,
            "merge_failed",
            checkpoint.history_source,
            checkpoint.processed,
            checkpoint.indexed,
            total_chunk_len,
        );
    }

    if completed || checkpoint.history_source == CrawlHistorySource::Store {
        checkpoint.gap_position = None;
    }
    HistoryCrawlPageResult::Success {
        checkpoint,
        messages: index_messages,
        completed,
        work_permit: Some(work_permit),
    }
}

/// A gap that was resolved, by this turn or before it, is not asked about again
/// when the turn itself has to be repeated: the store has the answer.
fn forget_resolved_gap(
    checkpoint: &mut HistoryCrawlCheckpoint,
    resolved: Option<RoomStoredGapTransition>,
) {
    if matches!(
        resolved,
        Some(
            RoomStoredGapTransition::Advanced
                | RoomStoredGapTransition::Closed
                | RoomStoredGapTransition::Stale
        )
    ) {
        checkpoint.history_source = CrawlHistorySource::Store;
        checkpoint.gap_position = None;
    }
}

fn gap_state_after(transition: RoomStoredGapTransition) -> Option<CrawlGapState> {
    Some(match transition {
        RoomStoredGapTransition::Unchanged => CrawlGapState::Unchanged,
        RoomStoredGapTransition::Advanced => CrawlGapState::Advanced,
        RoomStoredGapTransition::Closed => CrawlGapState::Closed,
        RoomStoredGapTransition::Stale => CrawlGapState::Disappeared,
        RoomStoredGapTransition::RequestFailed => CrawlGapState::Unknown,
    })
}

/// Tell what a turn that read the store learned about the gap it started from,
/// and about the history that is left.
fn note_gap_and_coverage(
    turn: &mut CrawlTurn,
    before: &HistoryCrawlCheckpoint,
    after: &HistoryCrawlCheckpoint,
    gap_before: Option<&koushi_sdk::MatrixPersistedGapPosition>,
    resolved: Option<RoomStoredGapTransition>,
    completed: bool,
) {
    let stopped_at = (!completed && after.history_source == CrawlHistorySource::Network)
        .then_some(after.gap_position.as_ref())
        .flatten();
    // Whether the turn read on from where the gap was. A turn that only caught
    // up with newer events knows nothing about it.
    let read_on = after.deferred_resume.is_none() && !after.resume_cursor_needs_validation;
    turn.gap = match (resolved, gap_before) {
        (Some(transition), _) => gap_state_after(transition),
        (None, Some(_)) if read_on && stopped_at != gap_before => Some(CrawlGapState::Disappeared),
        (None, Some(_)) => None,
        (None, None) => stopped_at.map(|_| CrawlGapState::Found),
    };
    if resolved == Some(RoomStoredGapTransition::Closed)
        && stopped_at.is_some()
        && after.processed == before.processed
    {
        turn.counts.adjacent_gaps = 1;
    }
    turn.counts.local_cursor_moves = u64::from(
        after.persisted_cursor != before.persisted_cursor
            || after.persisted_cursor_anchor_event_id != before.persisted_cursor_anchor_event_id,
    );
    turn.coverage = Some(if completed {
        CrawlCoverage::Complete
    } else {
        CrawlCoverage::Incomplete
    });
}

/// Move the cursor to the chunk of the oldest consumed event that can anchor it.
fn advance_cursor(
    checkpoint: &mut HistoryCrawlCheckpoint,
    consumed: &[matrix_sdk::deserialized_responses::TimelineEvent],
    cursors: &[koushi_sdk::MatrixPersistedEventCursor],
) {
    let anchored = consumed
        .iter()
        .zip(cursors)
        .rev()
        .find_map(|(event, cursor)| Some((*cursor, event.event_id()?.to_string())));
    if let Some((cursor, anchor)) = anchored {
        checkpoint.persisted_cursor = Some(cursor);
        checkpoint.persisted_cursor_anchor_event_id = Some(anchor);
    }
}

fn message_already_redacted(
    message: &SearchIndexMessage,
    pending_redactions: &HashSet<String>,
) -> bool {
    match message {
        SearchIndexMessage::Upsert { event_id, .. } => pending_redactions.contains(event_id),
        SearchIndexMessage::Edit {
            edit_event_id,
            target_event_id,
            ..
        } => {
            pending_redactions.contains(edit_event_id)
                || pending_redactions.contains(target_event_id)
        }
        SearchIndexMessage::Redact { .. } => false,
    }
}

/// Commit one crawled batch's events to the persistent index, enforcing
/// `limits.max_events` and `limits.max_bytes` per commit transaction (#2688).
///
/// Batches already arrive within `limits`, so they commit in one transaction;
/// one that could not stop at an anchorable event is sub-chunked here.
///
/// The caller must not advance its in-session crawl checkpoint unless this returns
/// `Ok`.
async fn index_page_events(
    session: &Arc<koushi_sdk::MatrixClientSession>,
    room_id: &str,
    events: Vec<matrix_sdk::deserialized_responses::TimelineEvent>,
    limits: HistoryCommitLimits,
    origin: HistoryOrigin,
) -> Result<bool, koushi_sdk::MatrixSearchError> {
    if events.is_empty() {
        return Ok(false);
    }

    let max_events = limits.max_events.max(1);
    let max_bytes = limits.max_bytes.max(1);
    let mut batch = Vec::new();
    let mut batch_bytes = 0usize;
    let mut committed = false;

    for event in events {
        let event_bytes = event.kind.raw().json().get().len();
        if !batch.is_empty()
            && (batch.len() >= max_events || batch_bytes.saturating_add(event_bytes) > max_bytes)
        {
            let to_commit = std::mem::take(&mut batch);
            batch_bytes = 0;
            committed |= koushi_sdk::index_room_events_now_for_origin_committed(
                session, room_id, to_commit, origin,
            )
            .await?;
        }
        batch_bytes = batch_bytes.saturating_add(event_bytes);
        batch.push(event);
    }

    if !batch.is_empty() {
        committed |=
            koushi_sdk::index_room_events_now_for_origin_committed(session, room_id, batch, origin)
                .await?;
    }
    Ok(committed)
}

fn map_search_error(error: koushi_sdk::MatrixSearchError) -> SearchCrawlerFailureKind {
    match error {
        koushi_sdk::MatrixSearchError::IndexUnavailable => {
            SearchCrawlerFailureKind::IndexUnavailable
        }
        koushi_sdk::MatrixSearchError::Query => SearchCrawlerFailureKind::RoomNotFound,
        // A policy refusal is settled as `Rejected` before this mapping.
        koushi_sdk::MatrixSearchError::Internal
        | koushi_sdk::MatrixSearchError::IndexingDisabled => SearchCrawlerFailureKind::Sdk,
    }
}

/// The shared scheduler controls work rate; this controls one bounded fetch
/// page's size. Local index commits are batched separately across persisted
/// pages via [`HistoryCommitLimits`].
fn crawl_batch_size(speed: SearchCrawlerSpeed) -> u32 {
    match speed {
        SearchCrawlerSpeed::Fast => BATCH_SIZE_FAST,
        SearchCrawlerSpeed::Paused | SearchCrawlerSpeed::Slow | SearchCrawlerSpeed::Standard => {
            BATCH_SIZE_STANDARD
        }
    }
}

/// Whether `parse_timeline_event` in `matrix-sdk` can emit an index operation
/// for this event, skipping events already suppressed by a newer redaction in
/// this backward crawl.
fn is_sdk_indexable_event(value: &Value, pending_redactions: &HashSet<String>) -> bool {
    if value.get("state_key").is_some() {
        return false;
    }
    let Some(event_type) = value.get("type").and_then(|v| v.as_str()) else {
        return false;
    };
    if event_type == "m.room.redaction" {
        return true;
    }
    if !matches!(
        event_type,
        "m.room.message" | "m.sticker" | "m.poll.start" | "org.matrix.msc3381.poll.start"
    ) {
        return false;
    }
    if let Some(event_id) = value.get("event_id").and_then(|v| v.as_str())
        && pending_redactions.contains(event_id)
    {
        return false;
    }
    if event_type == "m.room.message"
        && let Some(content) = value.get("content")
        && is_edit_event(content)
        && let Some(target_id) = edit_target_event_id(content)
        && pending_redactions.contains(&target_id)
    {
        return false;
    }
    true
}

pub(crate) fn event_json_to_index_message(
    room_id: &str,
    json: &str,
    settings: &SearchCrawlerSettings,
    pending_redactions: &mut HashSet<String>,
) -> Option<SearchIndexMessage> {
    let value: Value = serde_json::from_str(json).ok()?;
    event_value_to_index_message(room_id, &value, settings, pending_redactions)
}

fn event_value_to_index_message(
    room_id: &str,
    value: &Value,
    settings: &SearchCrawlerSettings,
    pending_redactions: &mut HashSet<String>,
) -> Option<SearchIndexMessage> {
    if value.get("state_key").is_some() {
        return None; // State events are not room messages or replacements.
    }
    let event_id = value.get("event_id")?.as_str()?.to_owned();
    let sender = value.get("sender")?.as_str()?.to_owned();
    let timestamp_ms = value.get("origin_server_ts")?.as_u64()?;

    let event_type = value.get("type")?.as_str()?;
    match event_type {
        "m.room.redaction" => {
            // The `redacts` field names the TARGET event to remove from the
            // index, not the redaction event itself.  In a backward crawl the
            // redaction arrives before the original, so record the target in
            // `pending_redactions` to suppress it when the original is seen.
            let target_id = value
                .get("redacts")
                .and_then(|v| v.as_str())
                .or_else(|| {
                    // MSC2174 / newer servers nest it inside content.
                    value
                        .get("content")
                        .and_then(|c| c.get("redacts"))
                        .and_then(|v| v.as_str())
                })
                .map(|s| s.to_owned())?;
            pending_redactions.insert(target_id.clone());
            Some(SearchIndexMessage::Redact {
                event_id: target_id,
            })
        }
        "m.room.message" => {
            let content = value.get("content")?;
            if is_edit_event(content) {
                let target_event_id = edit_target_event_id(content)?;
                let replacement_content = content.get("m.new_content")?;
                let msgtype = replacement_content.get("msgtype")?.as_str()?;
                let body = replacement_content.get("body")?.as_str()?;
                let (text_body, attachment_filename, attachment) =
                    project_message_content(msgtype, body, replacement_content, settings)?;
                // Even an opted-out text replacement can remove an existing
                // Files attachment. Only identity/provenance is forwarded then.
                return Some(SearchIndexMessage::Edit {
                    room_id: room_id.to_owned(),
                    edit_event_id: event_id,
                    target_event_id,
                    sender,
                    timestamp_ms,
                    body: text_body,
                    attachment_filename,
                    attachment,
                    // A crawl reports what history showed, not the current
                    // visible content.
                    canonical: false,
                });
            }
            let msgtype = content.get("msgtype")?.as_str()?;
            let body = content.get("body")?.as_str()?;
            let (text_body, attachment_filename, attachment) =
                project_message_content(msgtype, body, content, settings)?;
            if text_body.is_none() && attachment_filename.is_none() {
                return None;
            }
            Some(SearchIndexMessage::Upsert {
                room_id: room_id.to_owned(),
                event_id,
                sender,
                timestamp_ms,
                body: text_body,
                attachment_filename,
                attachment,
                canonical: false,
                edit: None,
            })
        }
        "m.sticker" => {
            let content = value.get("content")?;
            let body = content.get("body")?.as_str()?;
            let text_body = settings.include_media_captions.then(|| body.to_owned());
            let attachment_filename = settings.include_filenames.then(|| body.to_owned());
            let attachment = settings
                .include_filenames
                .then(|| build_attachment_document("m.sticker", content))
                .flatten();
            if text_body.is_none() && attachment_filename.is_none() {
                return None;
            }
            Some(SearchIndexMessage::Upsert {
                room_id: room_id.to_owned(),
                event_id,
                sender,
                timestamp_ms,
                body: text_body,
                attachment_filename,
                attachment,
                canonical: false,
                edit: None,
            })
        }
        _ => None,
    }
}

pub(crate) fn is_edit_event(content: &Value) -> bool {
    content
        .get("m.relates_to")
        .or_else(|| content.get("relates_to"))
        .and_then(|rel| rel.get("rel_type"))
        .and_then(|v| v.as_str())
        == Some("m.replace")
}

pub(crate) fn edit_target_event_id(content: &Value) -> Option<String> {
    content
        .get("m.relates_to")
        .or_else(|| content.get("relates_to"))
        .and_then(|rel| rel.get("event_id"))
        .and_then(|v| v.as_str())
        .map(ToOwned::to_owned)
}

fn project_message_content(
    msgtype: &str,
    body: &str,
    content: &Value,
    settings: &SearchCrawlerSettings,
) -> Option<(Option<String>, Option<String>, Option<AttachmentDocument>)> {
    match msgtype {
        "m.text" | "m.emote" | "m.notice" => Some((Some(body.to_owned()), None, None)),
        "m.image" | "m.video" | "m.audio" | "m.file" => {
            let filename = if msgtype == "m.file" {
                content
                    .get("filename")
                    .and_then(|v| v.as_str())
                    .unwrap_or(body)
                    .to_owned()
            } else {
                body.to_owned()
            };
            let text_body = settings.include_media_captions.then(|| body.to_owned());
            let attachment_filename = settings.include_filenames.then_some(filename);
            let attachment = settings
                .include_filenames
                .then(|| build_attachment_document(msgtype, content))
                .flatten();
            Some((text_body, attachment_filename, attachment))
        }
        _ => None,
    }
}

fn build_attachment_document(msgtype: &str, content: &Value) -> Option<AttachmentDocument> {
    let info = content.get("info").cloned().unwrap_or_default();
    let kind = attachment_kind(msgtype)?;
    let (source_url, encrypted, encryption_version) = media_source(content);
    let thumbnail_url = thumbnail_source(&info);
    let mimetype = info
        .get("mimetype")
        .and_then(|v| v.as_str())
        .map(ToOwned::to_owned);
    let size = info.get("size").and_then(|v| v.as_u64());
    let width = info
        .get("w")
        .and_then(|v| v.as_u64())
        .and_then(|w| u32::try_from(w).ok());
    let height = info
        .get("h")
        .and_then(|v| v.as_u64())
        .and_then(|h| u32::try_from(h).ok());

    Some(AttachmentDocument {
        kind,
        msgtype: msgtype.to_owned(),
        mimetype,
        size,
        source_mxc: source_url,
        thumbnail_mxc: thumbnail_url,
        filename: SensitiveString::new(
            content
                .get("filename")
                .and_then(|v| v.as_str())
                .or_else(|| content.get("body").and_then(|v| v.as_str()))
                .unwrap_or("")
                .to_owned(),
        ),
        thread_root: None,
        encrypted,
        encryption_version,
        width,
        height,
        is_edited: false,
    })
}

fn attachment_kind(msgtype: &str) -> Option<AttachmentKind> {
    match msgtype {
        "m.image" => Some(AttachmentKind::Image),
        "m.video" => Some(AttachmentKind::Video),
        "m.audio" => Some(AttachmentKind::Audio),
        "m.file" => Some(AttachmentKind::File),
        "m.sticker" => Some(AttachmentKind::Sticker),
        _ => None,
    }
}

fn media_source(content: &Value) -> (String, bool, Option<String>) {
    if let Some(file) = content.get("file") {
        let url = file
            .get("url")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_owned();
        let version = file
            .get("v")
            .or_else(|| file.get("version"))
            .and_then(|v| v.as_str())
            .map(ToOwned::to_owned);
        (url, true, version)
    } else if let Some(url) = content.get("url").and_then(|v| v.as_str()) {
        (url.to_owned(), false, None)
    } else {
        (String::new(), false, None)
    }
}

fn thumbnail_source(info: &Value) -> Option<String> {
    if let Some(file) = info.get("thumbnail_file") {
        file.get("url")
            .and_then(|v| v.as_str())
            .map(ToOwned::to_owned)
    } else {
        info.get("thumbnail_url")
            .and_then(|v| v.as_str())
            .map(ToOwned::to_owned)
    }
}

#[cfg(test)]
pub(crate) mod tests;
