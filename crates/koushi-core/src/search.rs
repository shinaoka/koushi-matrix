//! SearchActor: encrypted ngram-index search with canonical-text verification.
//!
//! ## Ownership
//! One `SearchActor` per account, owned by `AccountActor`. The actor starts
//! when a store-backed session is established and stops before sync in the
//! ordered shutdown (canon, overview.md Async rule 12 step 3: timelines →
//! search → sync).
//!
//! ## Indexing pipeline
//! The SDK client is built with a `MatrixSearchIndexStoreConfig` (encrypted
//! ngram index; configured by `StoreActor::account_search_index_config`).
//! The SDK's sync loop feeds the ngram index automatically as events arrive.
//!
//! The `SearchDocumentStore` (from `koushi-search`) holds attachment metadata
//! for the Files view only; it retains no message body and no edit text.
//! Timeline diffs still arrive via an `mpsc` channel (`SearchIndexMessage`)
//! forwarded from the `TimelineManagerActor`/`TimelineActor`.
//!
//! ## Query pipeline (overview.md Security Model — Search)
//! `SearchCommand::Query` → `MatrixLiteralSearchPager` over the persistent
//! ngram index (literal, newest-first, offset-free) → resolve each candidate's
//! current content from the encrypted event cache (edits and redactions
//! applied) → verify with `koushi_search::verify_candidate()` → emit
//! `SearchEvent::Results`. Candidates that fail verification (false positives,
//! stale index entries) are silently dropped — never surfaced as results.
//!
//! ## Fail-closed
//! If the search index key cannot be derived (credential store unreachable),
//! `Query` commands emit `SearchFailed { kind: IndexUnavailable }`. Query
//! parser and internal SDK failures keep separate coarse kinds. The actor never
//! falls back to a plaintext index (Security Model).
//!
//! ## Document-level mutations (overview.md Async rule 4, Security Model Search)
//! The SDK ngram index is fed by sync and crawl automatically; these paths only
//! maintain the Files view's attachment metadata.
//! - **Upsert**: a message carrying an attachment is recorded as a Files row;
//!   messages without one are not stored.
//! - **Edit**: `SearchDocumentStore::upsert_edit` updates the row's filename or
//!   attachment and marks it edited. Edit text is never retained.
//! - **Redact**: `SearchDocumentStore::redact` removes the row.
//! - **Unresolved replacement** (edit before original): held as a pending edit
//!   in `SearchDocumentStore` until the attachment row arrives.
//!
//! ## Debug redaction
//! Search queries and snippets must not appear in Debug of internal messages
//! (they can appear in `SearchEvent::Results` payloads — those are visible UI
//! state). `SearchActorMessage::Query` redacts the query in Debug.

mod attachment_admission;
#[cfg(test)]
mod crawl_invalidation;
#[cfg(test)]
mod crawl_retry;
#[cfg(test)]
mod crawl_scheduling;
#[cfg(test)]
mod gap_catch_up;
#[cfg(test)]
mod history_scale;
#[cfg(test)]
mod site_scenes;

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};

use koushi_diagnostics::{
    DiagnosticEvent, DiagnosticField, DiagnosticLevel, HistoryMetric, HistoryOrigin,
    increment_history_metric, record, record_history_metric,
};
use koushi_sdk::MatrixClientSession;
use koushi_search::{
    AttachmentDocument, SearchCandidate, SearchDocumentStore, SearchEdit, SearchEditKey,
    SearchRoomFilter, SearchableEvent, SensitiveString, cjk_search_query_variants,
};
use koushi_state::{
    AppAction, AttachmentFilter, AttachmentScope, AttachmentSort, SearchCrawlerFailureKind,
    SearchCrawlerSettings, SearchCrawlerSpeed,
};
use tokio::sync::{broadcast, mpsc, oneshot};

use crate::account_work::AccountWorkScheduler;
use crate::command_policy::{SEARCH_UNAVAILABLE_MESSAGE, search_scope_to_state};

use crate::executor;
use crate::search_crawler::{HistoryCrawlCheckpoint, HistoryCrawlPageResult};
use crate::store::search_progress::{
    RoomCrawlResumeCheckpoint, SearchProgress, SearchProgressIdentity,
};
use koushi_protocol::command::{SearchCommand, SearchScope};
use koushi_protocol::event::{CoreEvent, SearchEvent, SearchResultItem};
use koushi_protocol::failure::{CoreFailure, SearchFailureKind};
use koushi_protocol::ids::RequestId;

/// Maximum number of candidates requested from the SDK ngram index.
/// Verification filters this down; the final result set may be smaller.
const SEARCH_CANDIDATE_LIMIT: usize = 50;
/// Candidates requested per index page while verifying a query variant.
const SEARCH_CANDIDATE_PAGE: usize = 50;
/// Upper bound on candidates examined for one query variant, so a query whose
/// matches mostly fail verification still terminates with bounded work.
const SEARCH_CANDIDATE_SCAN_BUDGET: usize = 500;
/// Search index mutation queue capacity (canon, overview.md: 512).
pub const SEARCH_INDEX_MUTATION_QUEUE: usize = 512;

/// Send bound for the #1344 export-time retention sampling request.
const SEND_RETENTION_DIAGNOSTICS_TIMEOUT_MS: u64 = 1_000;
/// Reply bound for the #1344 export-time retention sampling: a stalled SDK
/// read settles as unavailable instead of holding the actor mailbox.
const REPLY_RETENTION_DIAGNOSTICS_TIMEOUT_MS: u64 = 2_000;
/// How long a room list waits for the search actor to save the rereads its new
/// exclusions owe before the SDK worker is held instead (#2780).
const ROOM_LIST_POLICY_SAVE_TIMEOUT: Duration = Duration::from_secs(5);
const SEARCH_ACTOR_SHUTDOWN_SEND_TIMEOUT: Duration = Duration::from_secs(1);
const SEARCH_ACTOR_SHUTDOWN_JOIN_TIMEOUT: Duration = Duration::from_secs(2);

/// Automatic history crawling is held off for this long after the crawler first
/// has work, so it does not contend with user-visible pagination during the
/// startup window. Crawler timing is Rust-owned (not a user setting). The
/// maintainer confirmed a ~1 minute delay is fully acceptable (#123).
///
/// Published so a QA waiter that proves automatic crawl completion can size its
/// own deadline against the documented product hold instead of a frozen number
/// (#1198): a deadline inside this hold expires while every crawl is still
/// queued. Manual `StartHistoryCrawl` checkpoints are not held.
pub const CRAWLER_STARTUP_DELAY: std::time::Duration = std::time::Duration::from_secs(60);

/// First wait after a failed catch-up attempt for one room (#2724 part 5).
/// Consecutive failures double it up to `CATCH_UP_RETRY_MAX_DELAY`; completing
/// the catch-up clears it.
const CATCH_UP_RETRY_BASE_DELAY: Duration = Duration::from_secs(30);
const CATCH_UP_RETRY_MAX_DELAY: Duration = Duration::from_secs(15 * 60);
/// Reload live batching policy periodically even without a room notification.
const CATCH_UP_POLICY_RECHECK: Duration = Duration::from_secs(60);
/// How soon to re-check a completed room whose deferred live-search queue was
/// due but has not been acknowledged yet (#2844).
const LIVE_COMPLETION_RECHECK: Duration = Duration::from_secs(1);

/// How many skipped rooms and persisted pages one Files query rebuilds.
///
/// A room the restart skips has no attachment rows yet, and its history stays on
/// disk, so the rows are rebuilt on demand. The query is bounded so opening the
/// Files view never walks an account's whole history, and successive queries
/// continue where the previous one stopped.
const FILES_REBUILD_ROOMS_PER_QUERY: usize = 4;
const FILES_REBUILD_PAGES_PER_QUERY: usize = 8;
const FILES_REBUILD_PAGE_EVENTS: usize = 100;

fn search_scope_trace_label(scope: &SearchScope) -> &'static str {
    match scope {
        SearchScope::AllRooms => "all_rooms",
        SearchScope::CurrentRoom { .. } => "current_room",
        SearchScope::CurrentSpace { .. } => "current_space",
    }
}

fn search_room_filter_debug(filter: &SearchRoomFilter) -> (&'static str, usize) {
    match filter {
        SearchRoomFilter::AllRooms => ("all_rooms", 0),
        SearchRoomFilter::OnlyRooms(room_ids) => ("only_rooms", room_ids.len()),
    }
}

fn trace_search_start(
    request_id: RequestId,
    scope: &SearchScope,
    queued_ms: u128,
    query_bytes: usize,
    query_chars: usize,
    variants: usize,
    normalized_diff: bool,
) {
    record(
        DiagnosticEvent::new(DiagnosticLevel::Debug, "core.search", "start")
            .field(DiagnosticField::request_id(
                "request_id",
                request_id.connection_id.0,
                request_id.sequence,
            ))
            .field(DiagnosticField::token(
                "scope",
                search_scope_trace_label(scope),
            ))
            .field(DiagnosticField::milliseconds("queued", queued_ms))
            .field(DiagnosticField::count("query_bytes", query_bytes as u64))
            .field(DiagnosticField::count("query_chars", query_chars as u64))
            .field(DiagnosticField::count("variants", variants as u64))
            .field(DiagnosticField::boolean("normalized_diff", normalized_diff)),
    );
}

fn search_verify_diagnostic_event(
    request_id: RequestId,
    sdk_total_ms: u128,
    project_ms: u128,
    verification: &IndexCandidateVerification,
) -> DiagnosticEvent {
    DiagnosticEvent::new(DiagnosticLevel::Debug, "core.search", "verify")
        .field(DiagnosticField::request_id(
            "request_id",
            request_id.connection_id.0,
            request_id.sequence,
        ))
        .field(DiagnosticField::count(
            "candidates_in_scope",
            verification.in_scope as u64,
        ))
        .field(DiagnosticField::count(
            "rooms",
            verification.rooms.len() as u64,
        ))
        .field(DiagnosticField::count(
            "cache_resolved",
            verification.resolved as u64,
        ))
        .field(DiagnosticField::count(
            "verified",
            verification.verified as u64,
        ))
        .field(DiagnosticField::milliseconds("sdk_total_ms", sdk_total_ms))
        .field(DiagnosticField::milliseconds("project_ms", project_ms))
}

// ---------------------------------------------------------------------------
// Public message type (forwarded from TimelineActor)
// ---------------------------------------------------------------------------

/// Timeline-side events forwarded to `SearchActor` for document-store
/// maintenance. Sent over the internal mpsc from the `TimelineManagerActor`.
///
/// The body fields in Upsert/Edit carry visible message text; they must not
/// appear in log output. `Debug` is manually implemented to redact them.
pub enum SearchIndexMessage {
    /// A visible message arrived (new or late decrypt). Index it.
    Upsert {
        room_id: String,
        event_id: String,
        sender: String,
        timestamp_ms: u64,
        body: Option<String>,
        attachment_filename: Option<String>,
        attachment: Option<AttachmentDocument>,
        /// True when the timeline projection sends this: it always carries the
        /// message's current visible content. A history crawl sends `false`, and
        /// the store then keeps an attachment an edit already produced.
        canonical: bool,
        /// The edit that produced this content, when the message is edited, so
        /// the content and the edit that follows are one guarded update.
        edit: Option<SearchEditKey>,
    },
    /// A message was edited. Update the document store.
    Edit {
        room_id: String,
        edit_event_id: String,
        target_event_id: String,
        sender: String,
        timestamp_ms: u64,
        body: Option<String>,
        attachment_filename: Option<String>,
        attachment: Option<AttachmentDocument>,
        /// See [`SearchIndexMessage::Upsert::canonical`]. A canonical edit also
        /// outranks a history edit, so an edit rollback applies.
        canonical: bool,
    },
    /// A message was redacted. Remove it from the document store.
    Redact { event_id: String },
}

// Redact bodies, filenames and Matrix identifiers from Debug — bodies and
// filenames are visible UI state, and the identifiers are boundary values
// (spec: "SendText and EditText redact body in Debug and errors"; #1979).
impl std::fmt::Debug for SearchIndexMessage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Upsert { .. } => f
                .debug_struct("SearchIndexMessage::Upsert")
                .field("room_id", &"RoomId(..)")
                .field("event_id", &"EventId(..)")
                .field("sender", &"UserId(..)")
                .field("body", &"MessageBody(..)")
                .field("attachment", &"Attachment(..)")
                .finish(),
            Self::Edit { .. } => f
                .debug_struct("SearchIndexMessage::Edit")
                .field("room_id", &"RoomId(..)")
                .field("edit_event_id", &"EventId(..)")
                .field("target_event_id", &"EventId(..)")
                .field("sender", &"UserId(..)")
                .field("body", &"MessageBody(..)")
                .field("attachment", &"Attachment(..)")
                .finish(),
            Self::Redact { .. } => f
                .debug_struct("SearchIndexMessage::Redact")
                .field("event_id", &"EventId(..)")
                .finish(),
        }
    }
}

// ---------------------------------------------------------------------------
// Handle
// ---------------------------------------------------------------------------

/// Why a room's history crawl was queued, recorded token-only (#1634).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum CrawlEnqueueCause {
    /// A joined room the crawler has not crawled yet, or crawls again from
    /// the start after its completed rooms were invalidated.
    Initial,
    /// An unfinished durable crawl resumed from its committed cursor.
    Resume,
    /// A completed room whose latest event changed since (#996).
    CatchUp,
    /// An explicit `StartHistoryCrawl` command.
    Manual,
    /// A crawl restarted after a resolution reopened the room.
    Reopen,
}

/// A per-process keyed alias for one room in the token-only crawl enqueue
/// diagnostic (#1634). It is not stable across processes and never names the
/// room; QA uses it to correlate an enqueue with the room it is checking.
pub fn crawl_room_diagnostic_alias(room_id: &str) -> u64 {
    use std::collections::hash_map::RandomState;
    use std::hash::BuildHasher;

    static HASHER: std::sync::OnceLock<RandomState> = std::sync::OnceLock::new();
    HASHER.get_or_init(RandomState::new).hash_one(room_id)
}

impl CrawlEnqueueCause {
    fn token(self) -> &'static str {
        match self {
            Self::Initial => "initial",
            Self::Resume => "resume",
            Self::CatchUp => "catch_up",
            Self::Manual => "manual",
            Self::Reopen => "reopen",
        }
    }
}

/// Latest-wins snapshot of the joined rooms the crawler may index, from
/// `AppEffect::NotifySearchCrawlerRoomsAvailable`.
pub struct CrawlerRoomsNotification {
    pub room_ids: Vec<String>,
    /// Room id to the room's latest event id, for rooms that have one. A
    /// completed room whose latest event changed gets a catch-up crawl (#996).
    pub latest_event_ids: std::collections::BTreeMap<String, String>,
    /// #2780: joined rooms whose effective local indexing policy is disabled.
    pub disabled_room_ids: std::collections::BTreeSet<String>,
    /// #2780: rooms a superseded, undelivered notification had disabled and this
    /// one enables again. The SDK worker already dropped work for them, so they
    /// are caught up as if both notifications had arrived.
    pub reopened_room_ids: std::collections::BTreeSet<String>,
    /// #2780: whether indexing is held because the effective policy is not
    /// known. A held notification carries settings only and starts no crawl.
    pub indexing_held: bool,
    pub settings: SearchCrawlerSettings,
}

impl CrawlerRoomsNotification {
    /// Replace an undelivered notification without losing the rooms it had
    /// disabled: their work was already dropped by the SDK worker (#2780).
    pub(crate) fn supersede(&mut self, undelivered: Self) {
        self.reopened_room_ids.extend(undelivered.disabled_room_ids);
        self.reopened_room_ids.extend(undelivered.reopened_room_ids);
        self.reopened_room_ids
            .retain(|room_id| !self.disabled_room_ids.contains(room_id));
    }

    /// Apply a newer resolved policy to an undelivered notification (#2780).
    pub(crate) fn replace_policy(&mut self, disabled_room_ids: std::collections::BTreeSet<String>) {
        let superseded = std::mem::replace(&mut self.disabled_room_ids, disabled_room_ids);
        self.reopened_room_ids.extend(superseded);
        self.reopened_room_ids
            .retain(|room_id| !self.disabled_room_ids.contains(room_id));
    }
}

impl std::fmt::Debug for CrawlerRoomsNotification {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CrawlerRoomsNotification")
            .field("room_count", &self.room_ids.len())
            .field("latest_count", &self.latest_event_ids.len())
            .field("disabled_count", &self.disabled_room_ids.len())
            .field("settings", &self.settings)
            .finish()
    }
}

/// Messages routed to the `SearchActor`.
pub(crate) enum SearchActorMessage {
    /// A `SearchCommand::Query` from the command boundary.
    Query {
        request_id: RequestId,
        query: String,
        scope: SearchScope,
        room_filter: SearchRoomFilter,
        /// The account's content policy at submission. Adopting it here keeps
        /// verification on the same policy the state accepted the query under,
        /// even when the crawler notification that also carries it is deferred.
        content_policy: Option<SearchCrawlerSettings>,
        enqueued_at: Instant,
    },
    /// A `SearchCommand::Attachments` from the command boundary.
    Attachments {
        request_id: RequestId,
        scope: AttachmentScope,
        filter: AttachmentFilter,
        sort: AttachmentSort,
        content_policy: Option<SearchCrawlerSettings>,
    },
    StartHistoryCrawl {
        request_id: RequestId,
        room_id: String,
        settings: SearchCrawlerSettings,
    },
    StopHistoryCrawl {
        request_id: RequestId,
        room_id: String,
    },
    /// Notify the SearchActor that the set of joined rooms has changed.
    /// The actor starts an idempotent background crawl for each newly-observed
    /// room when `settings.speed != Paused` and the room is not already
    /// `Running` or `Completed`.
    RoomsAvailable(CrawlerRoomsNotification),
    /// #2780: apply the effective local indexing policy. Disabled rooms stop
    /// their queued/active history crawl and manual work before the optional
    /// acknowledgement is sent. It says whether the rereads those rooms owe are
    /// on disk.
    SetIndexingPolicy {
        disabled_room_ids: std::collections::BTreeSet<String>,
        response: Option<oneshot::Sender<bool>>,
    },
    /// Content-indexing settings changed (include_media_captions or
    /// include_filenames toggled). The actor must drop all rooms from
    /// `completed_rooms` so the next `RoomsAvailable` notification re-crawls
    /// them with the updated settings.
    InvalidateCrawlerCache,
    /// Clear the in-memory search document store and crawl queues so joined
    /// rooms can be indexed from scratch.
    RebuildIndex,
    /// Content-free retention snapshot for the #1344 diagnostic export.
    /// Sampled at export time and answered by the actor with the SDK's owner
    /// counters; never cached between exports.
    RetentionDiagnostics {
        response: oneshot::Sender<Option<AccountRetentionDiagnostics>>,
    },
    /// A late decryption changed events of a room in place.
    ///
    /// The resolution adds nothing newer to the room, so no tail comparison can
    /// notice it: the room must be re-read from its persisted chunks.
    LateDecryptionResolved {
        room_id: String,
    },
    /// The redecryptor's room-key stream lagged, so any room may have missed a
    /// resolution.
    LateDecryptionLagging,
    /// #2780: work was skipped during the conservative startup hold, so every
    /// available room must be re-read to catch up.
    ReopenAllRooms,
    /// Attach the account's durable crawl progress to this session.
    ///
    /// Sent once, before the first room-availability notification, so the actor
    /// can skip rooms whose backfill is already committed instead of re-crawling
    /// them. The record is content-free: room ids, event ids, cursors and
    /// counters only.
    AdoptCrawlProgress {
        /// `Err` when a record may exist but could not be read.
        progress: Result<Option<SearchProgress>, ()>,
        index_instance: String,
        writer: Option<(crate::store::StoreActor, koushi_protocol::SessionKeyId)>,
    },
    Shutdown,
}

fn coalesce_contiguous_pending_queries(
    mut message: SearchActorMessage,
    pending: &mut VecDeque<SearchActorMessage>,
) -> (SearchActorMessage, usize) {
    debug_assert!(matches!(message, SearchActorMessage::Query { .. }));
    let mut dropped_queries = 0;

    while matches!(pending.front(), Some(SearchActorMessage::Query { .. })) {
        if let Some(next_query) = pending.pop_front() {
            message = next_query;
            dropped_queries += 1;
        }
    }

    (message, dropped_queries)
}

struct SearchSdkQueryResult {
    generation: u64,
    request_id: RequestId,
    query: String,
    scope: SearchScope,
    /// The filter the query was scoped with, so a re-verification under a new
    /// content policy can resume the same query.
    room_filter: SearchRoomFilter,
    /// The account's content policy generation when this query started.
    content_policy_generation: u64,
    projection: Result<SearchProjection, SearchFailureKind>,
    sdk_total_ms: u128,
}

/// Verified outcome of one SDK query task.
struct SearchProjection {
    results: Vec<koushi_state::SearchResult>,
    verification: IndexCandidateVerification,
    /// Milliseconds the task spent resolving and verifying candidates.
    project_ms: u128,
}

// Redact query text in Debug (queries may contain message content).
impl std::fmt::Debug for SearchActorMessage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Query {
                request_id,
                scope,
                room_filter,
                ..
            } => f
                .debug_struct("SearchActorMessage::Query")
                .field("request_id", request_id)
                .field("query", &"SearchQuery(..)")
                .field("scope", scope)
                .field("room_filter", &search_room_filter_debug(room_filter))
                .finish(),
            Self::Attachments {
                request_id,
                scope,
                filter,
                sort,
                ..
            } => f
                .debug_struct("SearchActorMessage::Attachments")
                .field("request_id", request_id)
                .field("scope", scope)
                .field("filter", filter)
                .field("sort", sort)
                .finish(),
            Self::StartHistoryCrawl {
                request_id,
                room_id: _,
                settings,
            } => f
                .debug_struct("SearchActorMessage::StartHistoryCrawl")
                .field("request_id", request_id)
                .field("room_id", &"RoomId(..)")
                .field("settings", settings)
                .finish(),
            Self::StopHistoryCrawl {
                request_id,
                room_id: _,
            } => f
                .debug_struct("SearchActorMessage::StopHistoryCrawl")
                .field("request_id", request_id)
                .field("room_id", &"RoomId(..)")
                .finish(),
            Self::RoomsAvailable(notification) => f
                .debug_struct("SearchActorMessage::RoomsAvailable")
                .field("room_count", &notification.room_ids.len())
                .field("latest_count", &notification.latest_event_ids.len())
                .field("settings", &notification.settings)
                .finish(),
            Self::SetIndexingPolicy { .. } => {
                write!(f, "SearchActorMessage::SetIndexingPolicy")
            }
            Self::InvalidateCrawlerCache => {
                write!(f, "SearchActorMessage::InvalidateCrawlerCache")
            }
            Self::RebuildIndex => write!(f, "SearchActorMessage::RebuildIndex"),
            Self::RetentionDiagnostics { .. } => {
                write!(f, "SearchActorMessage::RetentionDiagnostics")
            }
            Self::AdoptCrawlProgress { progress, .. } => f
                .debug_struct("SearchActorMessage::AdoptCrawlProgress")
                .field("present", &matches!(progress, Ok(Some(_))))
                .finish(),
            Self::LateDecryptionResolved { .. } => {
                write!(f, "SearchActorMessage::LateDecryptionResolved")
            }
            Self::LateDecryptionLagging => write!(f, "SearchActorMessage::LateDecryptionLagging"),
            Self::ReopenAllRooms => write!(f, "SearchActorMessage::ReopenAllRooms"),
            Self::Shutdown => write!(f, "SearchActorMessage::Shutdown"),
        }
    }
}

/// Per-room wait after failed catch-up attempts (#2724 part 5).
struct CatchUpBackoff {
    failures: u32,
    retry_at: executor::Instant,
    /// Taken when the retry is scheduled. Keep the failure count across
    /// partial successes, without retaining a second copy of the checkpoint.
    resume: Option<Box<HistoryCrawlCheckpoint>>,
}

fn catch_up_retry_delay(failures: u32) -> Duration {
    let shift = failures.saturating_sub(1).min(16);
    let base_ms = CATCH_UP_RETRY_BASE_DELAY.as_millis() as u64;
    let max_ms = CATCH_UP_RETRY_MAX_DELAY.as_millis() as u64;
    let delay_ms = base_ms.saturating_mul(1u64 << shift).min(max_ms);
    Duration::from_millis(delay_ms)
}

fn crawler_failure_metric(kind: SearchCrawlerFailureKind) -> Option<HistoryMetric> {
    match kind {
        // `MatrixSearchError::Query` is mapped to `RoomNotFound` before it
        // reaches the actor, so this kind cannot identify a missing room. The
        // indexing path records its concrete lookup stage instead.
        SearchCrawlerFailureKind::RoomNotFound | SearchCrawlerFailureKind::Decryption => None,
        SearchCrawlerFailureKind::Sdk => Some(HistoryMetric::CrawlerFailureSdk),
        SearchCrawlerFailureKind::IndexUnavailable => {
            Some(HistoryMetric::CrawlerFailureIndexUnavailable)
        }
    }
}

/// What the actor remembers about a room whose crawl completed this session.
#[derive(Clone)]
struct CompletedHistoryCrawl {
    /// Latest event id when the completed crawl started; a catch-up crawl
    /// stops at this event (#996).
    latest_event_id: Option<String>,
    completed_at_ms: u64,
    processed: u64,
    indexed: u64,
    /// The crawl resumed an earlier session's cursor, so the next newer event
    /// must be caught up even when live indexing already holds it (#2688).
    catch_up_required: bool,
}

/// Content-free search-index retention counters for the #1344 diagnostic
/// export. Core-owned mirror of the SDK snapshot; no identifiers or content.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct SearchRetentionCounters {
    pub rooms_total: u64,
    pub opened_files_total: u64,
    pub decrypted_bytes_total: u64,
    pub live_decrypted_len_bytes: u64,
    pub live_decrypted_capacity_bytes: u64,
}

/// Content-free event-cache retention counters (room-timeline linked-chunk
/// scope) for the #1344 diagnostic export.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct EventCacheRetentionCounters {
    pub rooms: u64,
    pub chunks: u64,
    pub gap_chunks: u64,
    pub events: u64,
    pub zero_subscriber_rooms: u64,
    pub zero_subscriber_rooms_with_events: u64,
    pub unloaded_rooms: u64,
    pub retained_rooms: u64,
    pub unretained_rooms_with_events: u64,
    pub unretained_idle_rooms_with_events: u64,
    pub unretained_events: u64,
    pub history_unloads: u64,
    pub history_rehydrations: u64,
    pub chunk_body_opens: u64,
    pub bounded_chunk_body_opens: u64,
    pub body_rows_decoded: u64,
    pub bounded_body_rows_decoded: u64,
    pub body_bytes_decoded: u64,
    pub body_read_cpu_nanos: u64,
}

/// #2780: aggregate local-indexing-policy counters.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct SearchIndexingPolicyCounters {
    pub excluded_rooms: u64,
    pub rejected_crawl_pages: u64,
    pub skipped_live_batches: u64,
    pub skipped_live_events: u64,
}

/// What the search catch-up and the timelines did to one room's history since
/// the account started (#2900). Counts and fixed tokens only.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct RoomHistoryDiagnostics {
    /// [`crawl_room_diagnostic_alias`] of the room.
    pub room_alias: u64,
    /// The search catch-up. `None` when it did not run for this room.
    pub crawler: Option<crate::search_crawler::CrawlRoomHistory>,
    /// Visible timelines and their gap repairs, and threads.
    pub room: matrix_sdk::event_cache::HistoryPaginationCounts,
    pub threads: matrix_sdk::event_cache::HistoryPaginationCounts,
    /// Syncs that brought a thread of this room a receipt and the room's token,
    /// but no event: all threads, and those left out of `receipt_threads`.
    pub thread_receipts: matrix_sdk::event_cache::ReceiptOnlyThreadCounts,
    pub receipt_updates_without_row: u64,
    /// Gaps added by sync; of those, without an event, and next to another gap.
    pub sync_gaps: u64,
    pub sync_gaps_without_events: u64,
    pub sync_adjacent_gaps: u64,
}

/// The receipt-only updates of one thread (#2900). `thread` is the order in
/// which the threads of the room had their first one, not an identifier.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ThreadReceiptDiagnostics {
    pub room_alias: u64,
    pub thread: u64,
    pub counts: matrix_sdk::event_cache::ReceiptOnlyThreadCounts,
}

/// The bounded per-room rows of one account.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct HistoryActivityDiagnostics {
    pub rooms: Vec<RoomHistoryDiagnostics>,
    pub receipt_threads: Vec<ThreadReceiptDiagnostics>,
    /// Rows that made place for another room, in either of the two sources.
    pub dropped_rooms: u64,
}

/// Per-account retention snapshot sampled at diagnostic export time.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct AccountRetentionDiagnostics {
    pub search: SearchRetentionCounters,
    pub event_cache: EventCacheRetentionCounters,
    pub indexing_policy: SearchIndexingPolicyCounters,
    pub history: HistoryActivityDiagnostics,
}

/// Handle to the `SearchActor` background task.
pub struct SearchActorHandle {
    tx: mpsc::Sender<SearchActorMessage>,
    /// Channel for forwarding timeline mutations (SearchIndexMessage).
    /// Cloned and handed to TimelineManagerActor on creation.
    index_tx: mpsc::Sender<SearchIndexMessage>,
    task: Option<executor::JoinHandle<()>>,
    /// Forwards the SDK's late-decryption reports into the actor mailbox.
    report_task: Option<executor::JoinHandle<()>>,
}

impl SearchActorHandle {
    #[cfg(test)]
    pub(crate) fn controlled_inbox_for_testing() -> (Self, mpsc::Receiver<SearchActorMessage>) {
        let (tx, rx) = mpsc::channel(1);
        let (index_tx, _) = mpsc::channel(1);
        (
            Self {
                tx,
                index_tx,
                task: None,
                report_task: None,
            },
            rx,
        )
    }

    /// Forward the caller's reply channel to the actor for an export-time
    /// retention sample (#1344).
    ///
    /// Bounded on the send only; the actor answers the given channel itself (a
    /// stalled SDK read settles as unavailable), so the forwarding account
    /// actor is never held by the measurement.
    pub async fn retention_diagnostics_forward(
        &self,
        response: oneshot::Sender<Option<AccountRetentionDiagnostics>>,
    ) -> bool {
        matches!(
            executor::timeout(
                std::time::Duration::from_millis(SEND_RETENTION_DIAGNOSTICS_TIMEOUT_MS),
                self.tx
                    .send(SearchActorMessage::RetentionDiagnostics { response }),
            )
            .await,
            Ok(Ok(()))
        )
    }

    pub async fn send_command(&self, command: SearchCommand) -> bool {
        self.send_query_command(command, None).await
    }

    /// Send a command, carrying the account's content policy when the caller has
    /// the authoritative one.
    pub async fn send_query_command(
        &self,
        command: SearchCommand,
        content_policy: Option<SearchCrawlerSettings>,
    ) -> bool {
        let msg = match command {
            SearchCommand::Query {
                request_id,
                query,
                scope,
                room_filter,
            } => SearchActorMessage::Query {
                request_id,
                query,
                scope,
                room_filter,
                content_policy,
                enqueued_at: Instant::now(),
            },
            SearchCommand::Attachments {
                request_id,
                scope,
                filter,
                sort,
            } => SearchActorMessage::Attachments {
                request_id,
                scope,
                filter,
                sort,
                content_policy,
            },
            SearchCommand::StartHistoryCrawl {
                request_id,
                room_id,
                settings,
            } => SearchActorMessage::StartHistoryCrawl {
                request_id,
                room_id,
                settings,
            },
            SearchCommand::StopHistoryCrawl {
                request_id,
                room_id,
            } => SearchActorMessage::StopHistoryCrawl {
                request_id,
                room_id,
            },
        };
        self.tx.send(msg).await.is_ok()
    }

    pub async fn shutdown(self) -> bool {
        self.shutdown_with_timeouts(
            SEARCH_ACTOR_SHUTDOWN_SEND_TIMEOUT,
            SEARCH_ACTOR_SHUTDOWN_JOIN_TIMEOUT,
        )
        .await
    }

    async fn shutdown_with_timeouts(
        mut self,
        send_timeout: Duration,
        join_timeout: Duration,
    ) -> bool {
        let sent = matches!(
            executor::timeout(send_timeout, self.tx.send(SearchActorMessage::Shutdown)).await,
            Ok(Ok(()))
        );
        let Some(mut task) = self.task.take() else {
            return sent;
        };
        let settled = sent && executor::timeout(join_timeout, &mut task).await.is_ok();
        if let Some(report_task) = self.report_task.take() {
            report_task.abort();
            let _ = report_task.await;
        }
        if settled {
            return true;
        }
        task.abort();
        let _ = task.await;
        false
    }

    /// Attach the account's durable crawl progress to this session.
    ///
    /// Reliable delivery: losing this record would re-crawl every room. It is
    /// sent before the first room-availability notification, so the actor can
    /// seed its completed set before it decides what to crawl.
    pub(crate) async fn adopt_crawl_progress(
        &self,
        progress: Result<Option<SearchProgress>, ()>,
        index_instance: String,
        writer: Option<(crate::store::StoreActor, koushi_protocol::SessionKeyId)>,
    ) {
        let _ = self
            .tx
            .send(SearchActorMessage::AdoptCrawlProgress {
                progress,
                index_instance,
                writer,
            })
            .await;
    }

    /// Try to notify the actor that the set of joined rooms has changed.
    /// Room availability is latest-wins background state; callers that get a
    /// full inbox keep the returned payload and retry later instead of blocking
    /// user-visible commands on crawler work.
    pub fn try_notify_rooms_available(
        &self,
        notification: CrawlerRoomsNotification,
    ) -> Result<(), CrawlerRoomsNotification> {
        match self
            .tx
            .try_send(SearchActorMessage::RoomsAvailable(notification))
        {
            Ok(()) => Ok(()),
            Err(tokio::sync::mpsc::error::TrySendError::Full(
                SearchActorMessage::RoomsAvailable(notification),
            )) => Err(notification),
            Err(tokio::sync::mpsc::error::TrySendError::Closed(
                SearchActorMessage::RoomsAvailable(notification),
            )) => Err(notification),
            Err(tokio::sync::mpsc::error::TrySendError::Full(_)) => {
                unreachable!("try_notify_rooms_available only sends RoomsAvailable messages")
            }
            Err(tokio::sync::mpsc::error::TrySendError::Closed(_)) => {
                unreachable!("try_notify_rooms_available only sends RoomsAvailable messages")
            }
        }
    }

    /// Apply the effective local indexing policy and wait until in-flight
    /// crawl work for newly disabled rooms has settled (#2780).
    ///
    /// Returns whether the rereads those rooms owe are on disk. Only then may
    /// their deferred live messages be dropped.
    pub async fn set_indexing_policy(
        &self,
        disabled_room_ids: std::collections::BTreeSet<String>,
    ) -> bool {
        let (tx, rx) = oneshot::channel();
        self.tx
            .send(SearchActorMessage::SetIndexingPolicy {
                disabled_room_ids,
                response: Some(tx),
            })
            .await
            .is_ok()
            && rx.await.unwrap_or(false)
    }

    /// Re-read every available room after work was skipped during the startup
    /// indexing hold (#2780).
    pub async fn reopen_all_rooms_for_indexing_policy(&self) {
        let _ = self.tx.send(SearchActorMessage::ReopenAllRooms).await;
    }

    /// Invalidate the actor's completed-room cache because content-indexing
    /// settings changed.  The actor drops all rooms from `completed_rooms` so
    /// the next `RoomsAvailable` notification triggers re-crawls.
    ///
    /// Uses `send` (not `try_send`) for reliable delivery.
    pub async fn invalidate_crawler_cache(&self) {
        let _ = self
            .tx
            .send(SearchActorMessage::InvalidateCrawlerCache)
            .await;
    }

    /// Clear indexed search documents and crawler progress in the actor.
    pub async fn rebuild_search_index(&self) {
        let _ = self.tx.send(SearchActorMessage::RebuildIndex).await;
    }

    /// Return a sender for forwarding timeline mutations (indexable events).
    /// The `TimelineManagerActor` holds this sender and forwards diffs here.
    pub fn index_sender(&self) -> mpsc::Sender<SearchIndexMessage> {
        self.index_tx.clone()
    }
}

/// Enforce a policy that disables rooms, and return once no index writer still
/// works under the previous one (#2780).
///
/// The search actor goes first: it saves that the newly disabled rooms owe a
/// reread. The SDK worker drops their deferred live messages as soon as its
/// policy names them, and a crawl may already have walked past those, so a crash
/// between the two steps would otherwise lose them. If the save fails, the SDK is
/// held instead: it indexes nothing and keeps its queue.
///
/// Returns whether the SDK is held. The next resolved room list tries again.
pub(crate) async fn fence_indexing_policy(
    session: &MatrixClientSession,
    search_actor: Option<&SearchActorHandle>,
    disabled_room_ids: std::collections::BTreeSet<String>,
    hold_all: bool,
) -> bool {
    let saved = match search_actor {
        Some(handle) => handle.set_indexing_policy(disabled_room_ids.clone()).await,
        None => false,
    };
    let hold_all = hold_all || (!saved && newly_excludes_a_room(session, &disabled_room_ids));
    session
        .apply_search_indexing_policy(&disabled_room_ids, hold_all)
        .await;
    // Commits that started before the policy update end here; all later writers
    // re-check it under this same lock.
    session.fence_search_index_writes().await;
    hold_all
}

/// Enforce the policy of a resolved room list, whose exclusions may have changed
/// with the Space graph (#2780). `held` says whether the SDK is held now.
///
/// The same order as [`fence_indexing_policy`], but a list that excludes no
/// further room drops nothing and does not wait for the search actor. That wait is
/// bounded because the caller also serves foreground commands; an answer that comes
/// too late counts as a failed save. The SDK takes the policy once a queue it is
/// just removing is gone, and never waits for an index commit.
///
/// Returns whether the SDK is held afterwards.
pub(crate) async fn apply_room_list_indexing_policy(
    session: &MatrixClientSession,
    search_actor: Option<&SearchActorHandle>,
    disabled_room_ids: &std::collections::BTreeSet<String>,
    held: bool,
) -> bool {
    let may_drop_work = !disabled_room_ids.is_empty()
        && (held || newly_excludes_a_room(session, disabled_room_ids));
    let saved = match search_actor {
        _ if !may_drop_work => true,
        Some(handle) => executor::timeout(
            ROOM_LIST_POLICY_SAVE_TIMEOUT,
            handle.set_indexing_policy(disabled_room_ids.clone()),
        )
        .await
        .unwrap_or(false),
        None => false,
    };
    session
        .apply_search_indexing_policy(disabled_room_ids, !saved)
        .await;
    !saved
}

/// Whether the SDK still indexes a room the new policy excludes, so that applying
/// it makes the SDK drop that room's deferred messages. False while it is held.
fn newly_excludes_a_room(
    session: &MatrixClientSession,
    disabled_room_ids: &std::collections::BTreeSet<String>,
) -> bool {
    disabled_room_ids
        .iter()
        .any(|room_id| session.search_indexing_allows_room(room_id))
}

impl Drop for SearchActorHandle {
    fn drop(&mut self) {
        if let Some(task) = &self.task {
            task.abort();
        }
        if let Some(task) = &self.report_task {
            task.abort();
        }
    }
}

// ---------------------------------------------------------------------------
// Actor
// ---------------------------------------------------------------------------

pub(crate) struct SearchActor {
    session: Arc<MatrixClientSession>,
    document_store: SearchDocumentStore,
    // Body-free retries are bounded by the mutation queue and settled by a Files
    // query; they do not gate the background crawl. A single completed crawl
    // page waits separately: no next page starts while its index queue is
    // pending.
    attachment_retries: VecDeque<SearchIndexMessage>,
    queued_crawl_index: VecDeque<SearchIndexMessage>,
    action_tx: mpsc::Sender<Vec<AppAction>>,
    event_tx: broadcast::Sender<CoreEvent>,
    msg_rx: mpsc::Receiver<SearchActorMessage>,
    /// Read-ahead actor messages drained from `msg_rx` while coalescing a burst
    /// of pending search queries. Non-query messages stay in order here.
    deferred_messages: VecDeque<SearchActorMessage>,
    /// Current search generation. Every submitted query increments this and any
    /// SDK supplement finishing with an older generation is dropped in actor.
    active_query_generation: u64,
    active_sdk_search: Option<executor::JoinHandle<SearchSdkQueryResult>>,
    account_work: AccountWorkScheduler,
    /// Element-style checkpoint queue for history crawling. The actor starts
    /// exactly one bounded `/messages` page at a time; unfinished rooms are
    /// pushed to the back so other rooms get a turn before the next page.
    crawl_queue: VecDeque<HistoryCrawlCheckpoint>,
    /// Room ids currently present in `crawl_queue`.
    queued_crawl_rooms: HashSet<String>,
    /// Current joined-room set from the latest `RoomsAvailable` notification.
    /// Manual probes are allowed outside this set; auto crawls are pruned
    /// against it whenever room membership changes.
    available_crawl_rooms: HashSet<String>,
    /// Rooms whose stored events changed after their scan began, so the page or
    /// continuation that read them may have passed the change. One follow-up
    /// full reread is owed per room, served when that scan ends (#1781).
    pending_reread: HashMap<String, HistoryOrigin>,
    /// Active one-page crawl task.
    active_crawl_page: Option<executor::JoinHandle<HistoryCrawlPageResult>>,
    /// Checkpoint currently owned by `active_crawl_page`. Kept separately so a
    /// room-list update can abort a page whose room disappeared before the task
    /// returns stale progress.
    active_crawl_checkpoint: Option<HistoryCrawlCheckpoint>,
    /// Rooms whose history has been fully crawled at least once this session.
    /// `handle_rooms_available` skips their auto-start unless their latest
    /// event changed since completion, which queues a catch-up (#996).
    completed_rooms: HashMap<String, CompletedHistoryCrawl>,
    /// Completed rooms whose UI status waits for the SDK's deferred live-search
    /// queue to drain (#2844): room id -> indexed count to report.
    pending_live_completion: HashMap<String, u64>,
    /// Earliest deadline at which to re-check `pending_live_completion`.
    live_completion_timer: Option<executor::Instant>,
    /// Current recheck backoff for pending live completions whose deadline has
    /// passed but whose queue has not drained yet (#2844).
    live_completion_recheck_delay: Duration,
    /// Per-room wait after failed catch-up attempts. Bounded by the joined-room
    /// set and pruned when a room leaves or the policy changes.
    catch_up_backoff: HashMap<String, CatchUpBackoff>,
    /// What each room's crawl did since the account started (#2900). Bounded,
    /// and kept while a room waits for its next attempt.
    crawl_history: crate::search_crawler::CrawlHistoryLedger,
    /// Room id to latest event id from the newest `RoomsAvailable` snapshot.
    latest_event_ids: std::collections::BTreeMap<String, String>,
    /// Monotonically increasing generation counter. Incremented each time
    /// content-indexing settings change (via `InvalidateCrawlerCache`). Every
    /// queued checkpoint records the current generation, and stale page results
    /// are discarded before they can update the index or reducer state.
    crawl_settings_generation: u64,
    /// Durable crawl progress for this account, when one was loaded.
    search_progress: Option<SearchProgress>,
    /// Rooms whose attachment rows still have to be rebuilt from persisted store,
    /// with the cursor each rebuild stopped at.
    ///
    /// A room the restart skipped has no rows in the body-free document store,
    /// and rebuilding them from the store is what keeps the Files view honest
    /// without replaying the room's history at startup.
    files_rebuild_pending: HashMap<String, Option<koushi_sdk::MatrixPersistedEventCursor>>,
    /// The index-directory instance the loaded record must name to be trusted.
    search_progress_index_instance: String,
    /// Where to write the record. Absent for sessions without a store.
    search_progress_writer: Option<(crate::store::StoreActor, koushi_protocol::SessionKeyId)>,
    /// True while the durable record holds changes whose write failed.
    ///
    /// A reopen that never reached disk must be retried, or a restart would
    /// trust the older settled record and skip the room (#1781).
    search_progress_unsaved: bool,
    /// Identity the running index and content policy produce; resolved on the
    /// first settings the actor sees, because the policy arrives with the room
    /// list rather than at spawn.
    search_progress_identity: Option<SearchProgressIdentity>,
    /// True once the startup delay has elapsed (automatic crawls may start).
    crawl_delay_elapsed: bool,
    /// Last `(queued_crawl_index, attachment_retries)` counts emitted as a
    /// token-only `crawl_pump_held` diagnostic, so an unchanged backlog is
    /// recorded once instead of on every pump call (#1276).
    last_crawl_backlog_counts: Option<(usize, usize)>,
    /// One-shot startup-delay timer; its completion is awaited in `run`.
    crawl_delay_timer: Option<executor::JoinHandle<()>>,
    catch_up_timer: Option<executor::Instant>,
    /// Bumped whenever the account's content policy changes.
    ///
    /// A query verifies candidates with the policy captured when it started, so
    /// its result is only publishable while this still matches: otherwise it
    /// could surface a caption or filename the account has since opted out of.
    content_policy_generation: u64,
    /// Content-indexing settings the verifier must apply.
    ///
    /// The crawler honours these when it indexes, but the persistent index also
    /// receives events from sync, so verification is the enforcement point: a
    /// query must never match a caption or filename the account opted out of.
    /// Seeded restrictively until the account's own settings arrive with the
    /// first `RoomsAvailable` notification, so an opted-out value can never be
    /// exposed in the window before that.
    crawler_settings: SearchCrawlerSettings,
    /// #2780: joined rooms whose effective local indexing policy is disabled.
    disabled_indexing_rooms: std::collections::BTreeSet<String>,
    /// #2780: rooms whose page the SDK policy refused before this actor learned
    /// of the change. The next policy that allows them queues them again.
    policy_rejected_rooms: std::collections::BTreeSet<String>,
}

/// Outcome of verifying index candidates against the event cache.
#[derive(Default)]
struct IndexCandidateVerification {
    /// Candidates inside the Rust-resolved scope filter.
    in_scope: usize,
    /// Rooms the examined candidates came from.
    rooms: HashSet<String>,
    /// Candidates whose current content was available in the cache.
    resolved: usize,
    /// Candidates that matched the query, in pager order and deduplicated by
    /// resolved identity.
    verified: usize,
    results: Vec<VerifiedCandidate>,
}

/// The `(timestamp, event_id)` key the persistent index pages a room's matches
/// by, descending.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
struct IndexOrderKey {
    timestamp_millis: i64,
    event_id: String,
}

/// A verified candidate together with the key its candidate scan was ordered by.
///
/// Verification filters candidates, so the newest results are the newest *by
/// this key*: the scan can only have seen candidates at or below it. The
/// resolved content's timestamp (an edit's, for example) need not agree with it,
/// so selection must not re-order by that timestamp before capping the results.
struct VerifiedCandidate {
    index_key: IndexOrderKey,
    result: koushi_state::SearchResult,
}

impl SearchActor {
    fn new(
        session: Arc<MatrixClientSession>,
        action_tx: mpsc::Sender<Vec<AppAction>>,
        event_tx: broadcast::Sender<CoreEvent>,
        msg_rx: mpsc::Receiver<SearchActorMessage>,
        account_work: AccountWorkScheduler,
    ) -> Self {
        Self {
            session,
            document_store: SearchDocumentStore::default(),
            attachment_retries: VecDeque::new(),
            queued_crawl_index: VecDeque::new(),
            action_tx,
            event_tx,
            msg_rx,
            deferred_messages: VecDeque::new(),
            active_query_generation: 0,
            active_sdk_search: None,
            account_work,
            crawl_queue: VecDeque::new(),
            queued_crawl_rooms: HashSet::new(),
            available_crawl_rooms: HashSet::new(),
            pending_reread: HashMap::new(),
            active_crawl_page: None,
            active_crawl_checkpoint: None,
            completed_rooms: HashMap::new(),
            pending_live_completion: HashMap::new(),
            live_completion_timer: None,
            live_completion_recheck_delay: LIVE_COMPLETION_RECHECK,
            catch_up_backoff: HashMap::new(),
            crawl_history: Default::default(),
            latest_event_ids: std::collections::BTreeMap::new(),
            crawl_settings_generation: 0,
            search_progress: None,
            files_rebuild_pending: HashMap::new(),
            search_progress_index_instance: String::new(),
            search_progress_writer: None,
            search_progress_unsaved: false,
            search_progress_identity: None,
            crawl_delay_elapsed: false,
            last_crawl_backlog_counts: None,
            crawl_delay_timer: None,
            catch_up_timer: None,
            content_policy_generation: 0,
            crawler_settings: restricted_crawler_settings(),
            disabled_indexing_rooms: std::collections::BTreeSet::new(),
            policy_rejected_rooms: std::collections::BTreeSet::new(),
        }
    }

    /// Spawn the actor and return its handle.
    pub fn spawn(
        session: Arc<MatrixClientSession>,
        action_tx: mpsc::Sender<Vec<AppAction>>,
        event_tx: broadcast::Sender<CoreEvent>,
        account_work: AccountWorkScheduler,
    ) -> SearchActorHandle {
        let (tx, msg_rx) = mpsc::channel(64);
        let (index_tx, index_rx) = mpsc::channel(SEARCH_INDEX_MUTATION_QUEUE);

        let actor = Self::new(session, action_tx, event_tx, msg_rx, account_work);

        let report_session = actor.session.clone();
        // Spawn the actor task.
        let task = executor::spawn(actor.run(index_rx));

        // Observe the SDK's late-decryption reports for every room. A room that
        // resolves a UTD in place must not stay marked as fully indexed: its
        // stored event changed without anything newer being added. The forwarder
        // ends when the actor's mailbox closes.
        let report_tx = tx.clone();
        let report_task = executor::spawn(async move {
            use futures_util::StreamExt;
            use matrix_sdk::event_cache::RedecryptorReport;
            let mut reports = koushi_sdk::late_decryption_report_stream(&report_session);
            while let Some(report) = reports.next().await {
                let message = match report {
                    // The stream lagging means reports were dropped, which is
                    // exactly the case where a room's resolved UTD could go
                    // unnoticed: reopen every joined room rather than ignore it.
                    Err(_) => SearchActorMessage::LateDecryptionLagging,
                    Ok(RedecryptorReport::ResolvedUtds { room_id, events }) => {
                        record_history_metric(
                            HistoryOrigin::LateDecryption,
                            HistoryMetric::LateDecryptionSdkIndexEvents,
                            events.len() as u64,
                        );
                        SearchActorMessage::LateDecryptionResolved {
                            room_id: room_id.to_string(),
                        }
                    }
                    Ok(RedecryptorReport::Lagging) => SearchActorMessage::LateDecryptionLagging,
                    Ok(RedecryptorReport::BackupAvailable) => continue,
                };
                if report_tx.send(message).await.is_err() {
                    break;
                }
            }
        });

        SearchActorHandle {
            tx,
            index_tx,
            task: Some(task),
            report_task: Some(report_task),
        }
    }

    async fn run(mut self, mut index_rx: mpsc::Receiver<SearchIndexMessage>) {
        loop {
            if let Some(msg) = self.deferred_messages.pop_front() {
                if !Box::pin(self.handle_actor_message(msg)).await {
                    break;
                }
                continue;
            }

            tokio::select! {
                biased;
                msg = self.msg_rx.recv() => {
                    let Some(msg) = msg else { break };
                    if !Box::pin(self.handle_actor_message(msg)).await {
                        break;
                    }
                }
                crawl_result = async {
                    self.active_crawl_page.as_mut().unwrap().await
                }, if self.active_crawl_page.is_some() => {
                    self.active_crawl_page = None;
                    self.active_crawl_checkpoint = None;
                    if let Ok(result) = crawl_result {
                        self.handle_history_crawl_page_result(result).await;
                    }
                    self.start_next_history_crawl_page();
                }
                _ = async {
                    self.crawl_delay_timer.as_mut().unwrap().await.ok();
                }, if self.crawl_delay_timer.is_some() => {
                    self.crawl_delay_timer = None;
                    self.crawl_delay_elapsed = true;
                    self.start_next_history_crawl_page();
                }
                _ = async {
                    executor::sleep_until(self.catch_up_timer.unwrap()).await;
                }, if self.catch_up_timer.is_some() => {
                    self.catch_up_timer = None;
                    Box::pin(self.queue_due_catch_up()).await;
                    self.start_next_history_crawl_page();
                }
                _ = async {
                    executor::sleep_until(self.live_completion_timer.unwrap()).await;
                }, if self.live_completion_timer.is_some() => {
                    self.live_completion_timer = None;
                    Box::pin(self.settle_pending_live_completions()).await;
                }
                sdk_result = async {
                    self.active_sdk_search.as_mut().unwrap().await
                }, if self.active_sdk_search.is_some() => {
                    self.active_sdk_search = None;
                    if let Ok(result) = sdk_result {
                        self.handle_sdk_query_result(result).await;
                    }
                }
                _ = std::future::ready(()), if !self.queued_crawl_index.is_empty()
                    && self.attachment_retries.len() < SEARCH_INDEX_MUTATION_QUEUE => {
                    let message = self.queued_crawl_index.pop_front().unwrap();
                    Box::pin(self.handle_index_for_origin(
                        message,
                        HistoryOrigin::Crawler,
                    ))
                    .await;
                    self.start_next_history_crawl_page();
                }
                index_msg = index_rx.recv(), if self.attachment_retries.len() < SEARCH_INDEX_MUTATION_QUEUE => {
                    let Some(index_msg) = index_msg else {
                        // Timeline sender dropped — that's fine (e.g. on shutdown).
                        continue;
                    };
                    Box::pin(self.handle_index_for_origin(
                        index_msg,
                        HistoryOrigin::LiveIndexing,
                    ))
                    .await;
                    // Index work can leave body-free retries or an unapplied page
                    // queue behind; re-run the pump so the crawler resumes as soon
                    // as the index lane goes quiet (#1276).
                    self.start_next_history_crawl_page();
                }
            }
        }
    }

    async fn handle_actor_message(&mut self, msg: SearchActorMessage) -> bool {
        match msg {
            SearchActorMessage::Shutdown => {
                if let Some(task) = self.active_sdk_search.take() {
                    abort_and_await_task(task).await;
                }
                self.stop_all_history_crawls().await;
                false
            }
            SearchActorMessage::Query {
                request_id,
                query,
                scope,
                room_filter,
                content_policy,
                enqueued_at,
            } => {
                self.drain_available_actor_messages();
                let (latest_query, dropped_queries) = coalesce_contiguous_pending_queries(
                    SearchActorMessage::Query {
                        request_id,
                        query,
                        scope,
                        room_filter,
                        content_policy,
                        enqueued_at,
                    },
                    &mut self.deferred_messages,
                );
                if let SearchActorMessage::Query {
                    request_id,
                    query,
                    scope,
                    room_filter,
                    content_policy,
                    enqueued_at,
                } = latest_query
                {
                    if dropped_queries > 0 {
                        record(
                            DiagnosticEvent::new(DiagnosticLevel::Debug, "core.search", "coalesce")
                                .field(DiagnosticField::request_id(
                                    "request_id",
                                    request_id.connection_id.0,
                                    request_id.sequence,
                                ))
                                .field(DiagnosticField::count(
                                    "dropped_queries",
                                    dropped_queries as u64,
                                ))
                                .field(DiagnosticField::count(
                                    "deferred_messages",
                                    self.deferred_messages.len() as u64,
                                )),
                        );
                    }
                    self.handle_query(
                        request_id,
                        &query,
                        scope,
                        room_filter,
                        content_policy,
                        enqueued_at,
                    )
                    .await;
                }
                true
            }
            SearchActorMessage::Attachments {
                request_id,
                scope,
                filter,
                sort,
                content_policy,
            } => {
                if let Some(settings) = content_policy {
                    self.set_crawler_settings(settings);
                }
                Box::pin(self.handle_attachments(request_id, scope, filter, sort)).await;
                true
            }
            SearchActorMessage::StartHistoryCrawl {
                request_id,
                room_id,
                settings,
            } => {
                self.handle_start_history_crawl(request_id, room_id, settings)
                    .await;
                true
            }
            SearchActorMessage::StopHistoryCrawl {
                request_id,
                room_id,
            } => {
                self.handle_stop_history_crawl(request_id, room_id).await;
                true
            }
            SearchActorMessage::RoomsAvailable(notification) => {
                self.handle_rooms_available(notification).await;
                true
            }
            SearchActorMessage::SetIndexingPolicy {
                disabled_room_ids,
                response,
            } => {
                let (stopped, newly_enabled) =
                    self.apply_indexing_policy_work(disabled_room_ids).await;
                // Settle the fence before emitting rows or enqueueing resumed
                // crawls: the waiting command actor must be able to resume
                // draining its action queue so these sends cannot deadlock on
                // a full channel.
                if let Some(response) = response {
                    let _ = response.send(!self.search_progress_unsaved);
                }
                self.emit_history_crawl_stopped_many(stopped).await;
                self.resume_enabled_rooms(newly_enabled).await;
                true
            }
            SearchActorMessage::InvalidateCrawlerCache => {
                // Content-indexing settings changed — bump the generation and
                // drop queued/in-flight checkpoints so the next `RoomsAvailable`
                // notification re-crawls all rooms with the new settings.
                self.crawl_settings_generation = self.crawl_settings_generation.wrapping_add(1);
                self.invalidate_history_crawler_cache().await;
                true
            }
            SearchActorMessage::RebuildIndex => {
                self.rebuild_search_index().await;
                true
            }
            SearchActorMessage::LateDecryptionResolved { room_id } => {
                self.mark_room_needs_reread(&room_id, HistoryOrigin::LateDecryption)
                    .await;
                true
            }
            SearchActorMessage::LateDecryptionLagging => {
                self.sweep_reread_all_rooms(Some(HistoryOrigin::LateDecryption))
                    .await;
                true
            }
            SearchActorMessage::ReopenAllRooms => {
                self.sweep_reread_all_rooms(None).await;
                true
            }
            SearchActorMessage::AdoptCrawlProgress {
                progress,
                index_instance,
                writer,
            } => {
                self.search_progress_index_instance = index_instance;
                self.search_progress_writer = writer;
                self.search_progress = progress.unwrap_or_else(|()| {
                    // This session crawls again, so the unread record must not
                    // outlive it: a later session could resume from a position
                    // that no longer covers what was dropped since (#2780). An
                    // empty record that is still owed its write replaces it.
                    self.search_progress_unsaved = true;
                    Some(SearchProgress::new(
                        self.crawl_progress_identity(&self.crawler_settings),
                    ))
                });
                // The identity needs the content policy, which arrives with the
                // room list; the first settings the actor sees resolves it.
                self.search_progress_identity = None;
                true
            }
            SearchActorMessage::RetentionDiagnostics { response } => {
                // Bounded SDK read: a long-held index lock settles as
                // unavailable instead of stalling the actor mailbox.
                let diagnostics = crate::executor::timeout(
                    std::time::Duration::from_millis(REPLY_RETENTION_DIAGNOSTICS_TIMEOUT_MS),
                    koushi_sdk::retention_diagnostics(&self.session),
                )
                .await
                .ok()
                .map(|sdk| AccountRetentionDiagnostics {
                    history: self.history_activity_diagnostics(),
                    ..Self::map_retention_diagnostics(sdk)
                });
                let _ = response.send(diagnostics);
                true
            }
        }
    }

    /// Join what the crawler and the SDK counted per room, both in memory.
    pub(crate) fn history_activity_diagnostics(&self) -> HistoryActivityDiagnostics {
        let sdk = koushi_sdk::room_history_activity(&self.session);
        let (crawled, dropped_rooms) = self.crawl_history.snapshot();
        let mut rooms = crawled
            .into_iter()
            .map(|(room_id, crawler)| {
                let row = RoomHistoryDiagnostics {
                    room_alias: crawl_room_diagnostic_alias(&room_id),
                    crawler: Some(crawler),
                    ..Default::default()
                };
                (room_id, row)
            })
            .collect::<HashMap<_, _>>();
        let mut receipt_threads = Vec::new();
        for activity in sdk.rooms {
            let room_id = activity.room_id.to_string();
            let room_alias = crawl_room_diagnostic_alias(&room_id);
            let row = rooms.entry(room_id).or_default();
            row.room_alias = room_alias;
            row.room = activity.room;
            row.threads = activity.threads;
            row.thread_receipts = activity.thread_receipts;
            row.receipt_updates_without_row = activity.receipt_updates_without_row;
            receipt_threads.extend(activity.receipt_threads.into_iter().map(|thread| {
                ThreadReceiptDiagnostics {
                    room_alias,
                    thread: thread.ordinal,
                    counts: thread.counts,
                }
            }));
            row.sync_gaps = activity.sync_gaps;
            row.sync_gaps_without_events = activity.sync_gaps_without_events;
            row.sync_adjacent_gaps = activity.sync_adjacent_gaps;
        }
        HistoryActivityDiagnostics {
            rooms: rooms.into_values().collect(),
            receipt_threads,
            dropped_rooms: dropped_rooms.saturating_add(sdk.dropped_rooms),
        }
    }

    fn map_retention_diagnostics(
        sdk: koushi_sdk::MatrixRetentionDiagnostics,
    ) -> AccountRetentionDiagnostics {
        AccountRetentionDiagnostics {
            history: HistoryActivityDiagnostics::default(),
            search: SearchRetentionCounters {
                rooms_total: sdk.search.rooms_total,
                opened_files_total: sdk.search.opened_files_total,
                decrypted_bytes_total: sdk.search.decrypted_bytes_total,
                live_decrypted_len_bytes: sdk.search.live_decrypted_len_bytes,
                live_decrypted_capacity_bytes: sdk.search.live_decrypted_capacity_bytes,
            },
            indexing_policy: SearchIndexingPolicyCounters {
                excluded_rooms: sdk.search_indexing.excluded_rooms,
                rejected_crawl_pages: sdk.search_indexing.rejected_crawl_pages,
                skipped_live_batches: sdk.search_indexing.skipped_live_batches,
                skipped_live_events: sdk.search_indexing.skipped_live_events,
            },
            event_cache: EventCacheRetentionCounters {
                rooms: sdk.event_cache.rooms,
                chunks: sdk.event_cache.chunks,
                gap_chunks: sdk.event_cache.gap_chunks,
                events: sdk.event_cache.events,
                zero_subscriber_rooms: sdk.event_cache.zero_subscriber_rooms,
                zero_subscriber_rooms_with_events: sdk
                    .event_cache
                    .zero_subscriber_rooms_with_events,
                unloaded_rooms: sdk.event_cache.unloaded_rooms,
                retained_rooms: sdk.event_cache.retained_rooms,
                unretained_rooms_with_events: sdk.event_cache.unretained_rooms_with_events,
                unretained_idle_rooms_with_events: sdk
                    .event_cache
                    .unretained_idle_rooms_with_events,
                unretained_events: sdk.event_cache.unretained_events,
                history_unloads: sdk.event_cache.history_unloads,
                history_rehydrations: sdk.event_cache.history_rehydrations,
                chunk_body_opens: sdk.event_cache.chunk_body_opens,
                bounded_chunk_body_opens: sdk.event_cache.bounded_chunk_body_opens,
                body_rows_decoded: sdk.event_cache.body_rows_decoded,
                bounded_body_rows_decoded: sdk.event_cache.bounded_body_rows_decoded,
                body_bytes_decoded: sdk.event_cache.body_bytes_decoded,
                body_read_cpu_nanos: sdk.event_cache.body_read_cpu_nanos,
            },
        }
    }

    fn drain_available_actor_messages(&mut self) {
        while let Ok(msg) = self.msg_rx.try_recv() {
            self.deferred_messages.push_back(msg);
        }
    }

    async fn handle_query(
        &mut self,
        request_id: RequestId,
        query: &str,
        scope: SearchScope,
        room_filter: SearchRoomFilter,
        content_policy: Option<SearchCrawlerSettings>,
        enqueued_at: Instant,
    ) {
        // The submission's policy is authoritative for this query, so adopt it
        // before capturing the generation the result will be checked against.
        if let Some(settings) = content_policy {
            self.set_crawler_settings(settings);
        }
        self.active_query_generation = self.active_query_generation.wrapping_add(1);
        let generation = self.active_query_generation;
        if let Some(task) = self.active_sdk_search.take() {
            abort_and_await_task(task).await;
            record_stale_sdk_drop(
                request_id,
                generation.saturating_sub(1),
                generation,
                "aborted",
            );
        }

        let query = query.trim();
        if query.trim().is_empty() {
            // The state admits and publishes the empty result set.
            self.emit_search_succeeded(request_id, query, &scope, Vec::new())
                .await;
            return;
        }

        let queued_ms = enqueued_at.elapsed().as_millis();
        let variants = cjk_search_query_variants(query);
        trace_search_start(
            request_id,
            &scope,
            queued_ms,
            query.len(),
            query.chars().count(),
            variants.len(),
            variants.iter().any(|variant| variant != query),
        );

        // Search is index-first: there is no in-process history to scan, so the
        // first emission is the verified SDK page. Emitting an empty placeholder
        // first would look like a settled empty answer to callers.
        if matches!(&room_filter, SearchRoomFilter::OnlyRooms(room_ids) if room_ids.is_empty()) {
            self.emit_search_succeeded(request_id, query, &scope, Vec::new())
                .await;
            return;
        }

        let session = self.session.clone();
        let query = query.to_owned();
        let sdk_scope = matrix_sdk_search_scope(&scope, &room_filter);
        let settings = self.crawler_settings.clone();
        let content_policy_generation = self.content_policy_generation;
        self.active_sdk_search = Some(executor::spawn(run_sdk_query(
            session,
            generation,
            request_id,
            query,
            scope,
            room_filter,
            sdk_scope,
            settings,
            content_policy_generation,
            variants,
        )));
    }

    async fn handle_sdk_query_result(&mut self, result: SearchSdkQueryResult) {
        if result.generation != self.active_query_generation {
            record_stale_sdk_drop(
                result.request_id,
                result.generation,
                self.active_query_generation,
                "completed",
            );
            return;
        }

        if result.content_policy_generation != self.content_policy_generation {
            // The account's content policy changed while this query ran, so its
            // verification used a policy that is no longer current: publishing it
            // could show a caption or filename the account has opted out of.
            // Verify the same query again under the current policy.
            record(
                DiagnosticEvent::new(DiagnosticLevel::Debug, "core.search", "policy_changed")
                    .field(DiagnosticField::request_id(
                        "request_id",
                        result.request_id.connection_id.0,
                        result.request_id.sequence,
                    ))
                    .field(DiagnosticField::count(
                        "captured_generation",
                        result.content_policy_generation,
                    ))
                    .field(DiagnosticField::count(
                        "current_generation",
                        self.content_policy_generation,
                    )),
            );
            let SearchSdkQueryResult {
                generation,
                request_id,
                query,
                scope,
                room_filter,
                ..
            } = result;
            let variants = cjk_search_query_variants(&query);
            let sdk_scope = matrix_sdk_search_scope(&scope, &room_filter);
            let settings = self.crawler_settings.clone();
            let content_policy_generation = self.content_policy_generation;
            self.active_sdk_search = Some(executor::spawn(run_sdk_query(
                self.session.clone(),
                generation,
                request_id,
                query,
                scope,
                room_filter,
                sdk_scope,
                settings,
                content_policy_generation,
                variants,
            )));
            return;
        }

        let projection = match result.projection {
            Ok(projection) => projection,
            Err(kind) => {
                record_search_sdk_failure(result.request_id, kind, result.sdk_total_ms);
                self.emit_search_failed(result.request_id, &result.query, &result.scope, kind)
                    .await;
                return;
            }
        };
        record(search_verify_diagnostic_event(
            result.request_id,
            result.sdk_total_ms,
            projection.project_ms,
            &projection.verification,
        ));
        let projected_results = projection.results;
        record_search_finish(
            result.request_id,
            "finish",
            &projected_results,
            result.sdk_total_ms,
        );

        // The state publishes an admitted result set (it is the only owner of
        // the account's content policy and of the accepted query identity), so
        // the actor only asks for it here.
        self.emit_search_succeeded(
            result.request_id,
            &result.query,
            &result.scope,
            projected_results,
        )
        .await;
    }

    async fn handle_attachments(
        &mut self,
        request_id: RequestId,
        scope: AttachmentScope,
        filter: AttachmentFilter,
        sort: AttachmentSort,
    ) {
        if !Box::pin(self.reconcile_attachment_redactions()).await {
            let _ = self
                .action_tx
                .send(vec![AppAction::FilesViewQueryFailed {
                    request_id: request_id.sequence,
                    message: SEARCH_UNAVAILABLE_MESSAGE.to_owned(),
                }])
                .await;
            self.emit(CoreEvent::Search(SearchEvent::AttachmentsFailed {
                request_id,
                message: SEARCH_UNAVAILABLE_MESSAGE.to_owned(),
            }));
            return;
        }
        self.start_next_history_crawl_page();
        Box::pin(self.rebuild_files_rows(&scope)).await;
        let results = self.document_store.attachments(&scope, &filter, sort);

        let _ = self
            .action_tx
            .send(vec![AppAction::FilesViewQuerySucceeded {
                request_id: request_id.sequence,
                items: results.clone(),
            }])
            .await;

        self.emit(CoreEvent::Search(SearchEvent::AttachmentsResults {
            request_id,
            results,
        }));
    }

    /// Rooms whose attachment rows this query may rebuild, bounded and scoped.
    fn files_rebuild_rooms_for_scope(&self, scope: &AttachmentScope) -> Vec<String> {
        let mut rooms = self
            .files_rebuild_pending
            .keys()
            // #2780: a disabled room's history is not read for search.
            .filter(|room_id| !self.disabled_indexing_rooms.contains(*room_id))
            .filter(|room_id| match scope {
                AttachmentScope::Room { room_id: scoped } => scoped == *room_id,
                AttachmentScope::Space { child_room_ids, .. } => {
                    child_room_ids.iter().any(|child| child == *room_id)
                }
                AttachmentScope::Account => true,
            })
            .cloned()
            .collect::<Vec<_>>();
        rooms.sort_unstable();
        rooms.truncate(FILES_REBUILD_ROOMS_PER_QUERY);
        rooms
    }

    /// Rebuild attachment rows from persisted store for the queried rooms.
    ///
    /// Rows are only ever added or refreshed: a focused or thread projection and
    /// a concurrent tail insertion are not evidence that an existing row is
    /// stale, so removing rows stays with the positive-redaction reconciliation
    /// the Files query already runs.
    async fn rebuild_files_rows(&mut self, scope: &AttachmentScope) {
        let mut pages_left = FILES_REBUILD_PAGES_PER_QUERY;
        for room_id in self.files_rebuild_rooms_for_scope(scope) {
            while pages_left > 0 {
                let cursor = self.files_rebuild_pending.get(&room_id).cloned().flatten();
                let page = match koushi_sdk::persisted_room_event_page(
                    &self.session,
                    &room_id,
                    cursor,
                    FILES_REBUILD_PAGE_EVENTS,
                    koushi_diagnostics::HistoryOrigin::Maintenance,
                )
                .await
                {
                    Ok(page) => page,
                    // A failed read leaves the room pending; the next query retries.
                    Err(_) => break,
                };
                pages_left -= 1;
                Box::pin(self.apply_rebuilt_rows(&room_id, &page.events)).await;
                match page.next {
                    Some(next) => {
                        self.files_rebuild_pending
                            .insert(room_id.clone(), Some(next));
                    }
                    None => {
                        self.files_rebuild_pending.remove(&room_id);
                        break;
                    }
                }
            }
        }
    }

    /// Apply one rebuilt page to the body-free document store.
    async fn apply_rebuilt_rows(
        &mut self,
        room_id: &str,
        events: &[matrix_sdk::deserialized_responses::TimelineEvent],
    ) {
        let settings = self.crawler_settings.clone();
        let mut pending_redactions = HashSet::new();
        for event in events {
            if event.kind.is_utd() {
                continue;
            }
            let json = event.kind.raw().json().get();
            let Some(message) = crate::search_crawler::event_json_to_index_message(
                room_id,
                json,
                &settings,
                &mut pending_redactions,
            ) else {
                continue;
            };
            Box::pin(self.handle_index_for_origin(message, HistoryOrigin::Maintenance)).await;
        }
    }

    /// Ask the state to admit a result set and publish it.
    async fn emit_search_succeeded(
        &self,
        request_id: RequestId,
        query: &str,
        scope: &SearchScope,
        results: Vec<koushi_state::SearchResult>,
    ) {
        let _ = self
            .action_tx
            .send(vec![AppAction::SearchSucceeded {
                request_id: request_id.sequence,
                connection_id: request_id.connection_id.0,
                query: query.to_owned(),
                scope: search_scope_to_state(scope),
                results,
            }])
            .await;
    }

    /// Settle a query that could not produce results, so the UI stops waiting.
    async fn emit_search_failed(
        &self,
        request_id: RequestId,
        query: &str,
        scope: &SearchScope,
        kind: SearchFailureKind,
    ) {
        let _ = self
            .action_tx
            .send(vec![AppAction::SearchFailed {
                request_id: request_id.sequence,
                connection_id: request_id.connection_id.0,
                query: query.to_owned(),
                scope: search_scope_to_state(scope),
                message: SEARCH_UNAVAILABLE_MESSAGE.to_owned(),
            }])
            .await;
        self.emit(CoreEvent::OperationFailed {
            request_id,
            failure: CoreFailure::SearchFailed { kind },
        });
    }

    /// Whether the account's content policy excludes this attachment metadata.
    ///
    /// The Files view lists attachments by filename, which the account can opt
    /// out of indexing. The timeline projection sends attachment metadata without
    /// consulting the policy, so the policy is applied here, once, for every
    /// producer.
    fn attachment_policy_excludes(
        &self,
        attachment: &Option<AttachmentDocument>,
        attachment_filename: Option<&str>,
    ) -> bool {
        !self.crawler_settings.include_filenames
            && (attachment.is_some() || attachment_filename.is_some())
    }

    /// Apply one index message to the document store.
    ///
    /// Returns the row it changed, for the `IndexUpdated` wake-up, when there is
    /// one. Callers that rebuild rows in bulk (the Files-view refresh) use this
    /// directly so a bulk rebuild does not emit one event per message.
    fn apply_index_message(&mut self, msg: SearchIndexMessage) -> Option<(String, String)> {
        match msg {
            SearchIndexMessage::Upsert {
                room_id,
                event_id,
                sender,
                timestamp_ms,
                body,
                attachment_filename,
                attachment,
                canonical,
                edit,
            } => {
                if self.disabled_indexing_rooms.contains(&room_id)
                    || self.attachment_policy_excludes(&attachment, attachment_filename.as_deref())
                {
                    return None;
                }
                // Capture the visible-state identifiers before the payload is
                // consumed by the document store, so `IndexUpdated` can wake
                // pollers (room/event ids only — never the body).
                let indexed_room_id = room_id.clone();
                let indexed_event_id = event_id.clone();
                let event = SearchableEvent {
                    room_id,
                    event_id,
                    sender,
                    timestamp_ms,
                    body: body.map(SensitiveString::new),
                    attachment_filename: attachment_filename.map(SensitiveString::new),
                    attachment,
                };
                self.document_store.upsert_message(event, canonical, edit);
                Some((indexed_room_id, indexed_event_id))
            }
            SearchIndexMessage::Edit {
                room_id,
                edit_event_id,
                target_event_id,
                sender,
                timestamp_ms,
                body,
                attachment_filename,
                attachment,
                canonical,
            } => {
                if self.disabled_indexing_rooms.contains(&room_id)
                    || self.attachment_policy_excludes(&attachment, attachment_filename.as_deref())
                {
                    return None;
                }
                // The Edit payload only names the target event id; resolve its
                // room id from the document store so `IndexUpdated` stays honest
                // (no fabricated room id). An edit whose original is not yet
                // indexed is stored as a pending edit and emits no event.
                let edited_room_id = self
                    .document_store
                    .room_id_of(&target_event_id)
                    .map(str::to_owned);
                let edited_event_id = target_event_id.clone();
                let edit = SearchEdit {
                    room_id,
                    edit_event_id,
                    target_event_id,
                    sender,
                    timestamp_ms,
                    body: body.map(SensitiveString::new),
                    attachment_filename: attachment_filename.map(SensitiveString::new),
                    attachment,
                };
                self.document_store.upsert_edit(edit, canonical);
                edited_room_id.map(|room_id| (room_id, edited_event_id))
            }
            SearchIndexMessage::Redact { event_id } => {
                self.document_store.redact(&event_id);
                None
            }
        }
    }

    async fn handle_start_history_crawl(
        &mut self,
        request_id: RequestId,
        room_id: String,
        settings: SearchCrawlerSettings,
    ) {
        // The command's settings configure this crawl only. The verifier and the
        // Files projection follow the account's policy, which arrives with a
        // query and with the room-list notification, so a caller-supplied crawl
        // policy cannot widen what a search may match.
        if self.disabled_indexing_rooms.contains(&room_id) {
            record(
                DiagnosticEvent::new(DiagnosticLevel::Debug, "core.search", "indexing_skipped")
                    .field(DiagnosticField::token("cause", "manual_disabled_room"))
                    .field(DiagnosticField::ordinal_alias(
                        "room_alias",
                        "room",
                        crawl_room_diagnostic_alias(&room_id),
                    )),
            );
            self.emit_history_crawl_stopped(room_id).await;
            return;
        }
        self.remove_history_crawl_room(&room_id).await;
        if settings.speed == SearchCrawlerSpeed::Paused {
            self.emit_history_crawl_stopped(room_id).await;
            return;
        }
        self.enqueue_history_crawl(
            HistoryCrawlCheckpoint::new(
                room_id,
                settings.clone(),
                self.crawl_settings_generation,
                true,
            ),
            request_id.sequence,
            CrawlEnqueueCause::Manual,
        )
        .await;
        if settings.speed != SearchCrawlerSpeed::Paused {
            self.start_next_history_crawl_page();
        }
    }

    async fn handle_stop_history_crawl(&mut self, _request_id: RequestId, room_id: String) {
        // A room that has finished crawling and only waits for the deferred
        // live-search queue keeps its durable progress: stopping the wait is
        // not a request to wipe it (#2844).
        let waiting_only = self.pending_live_completion.contains_key(&room_id)
            && !self.queued_crawl_rooms.contains(&room_id)
            && self
                .active_crawl_checkpoint
                .as_ref()
                .is_none_or(|checkpoint| checkpoint.room_id != room_id);
        if waiting_only {
            self.pending_live_completion.remove(&room_id);
            self.reset_live_completion_if_idle();
            self.emit_history_crawl_stopped(room_id).await;
            return;
        }
        self.remove_history_crawl_room(&room_id).await;
        self.emit_history_crawl_stopped(room_id).await;
    }

    /// Apply the effective local indexing policy (#2780).
    ///
    /// Disabled rooms lose queued/active crawls and pending body-free work; an
    /// active page is aborted and awaited before the policy is acknowledged.
    /// Completed markers and durable progress stay so re-enabling catches up
    /// from the last trustworthy checkpoint.
    async fn apply_indexing_policy_work(
        &mut self,
        disabled_room_ids: std::collections::BTreeSet<String>,
    ) -> (Vec<String>, Vec<String>) {
        let previous =
            std::mem::replace(&mut self.disabled_indexing_rooms, disabled_room_ids.clone());
        let mut stopped_room_ids = std::collections::BTreeSet::new();
        let mut record_changed = false;
        for room_id in disabled_room_ids.difference(&previous) {
            // While a room is disabled its deferred roots and edits are dropped,
            // including roots an unfinished crawl already walked past and left
            // to the live queue. No recorded position is trustworthy then, so
            // every recorded room owes a durable reread, not only a settled one.
            // This also hands its Files rows to that reread instead of the
            // on-demand rebuild.
            let was_settled = self.completed_rooms.contains_key(room_id)
                || self.search_progress.as_ref().is_some_and(|progress| {
                    progress
                        .room(room_id)
                        .is_some_and(|room| room.backfill_complete)
                });
            if was_settled {
                stopped_room_ids.insert(room_id.clone());
            }
            record_changed |= self.note_reread_needed(room_id);
        }
        // A write that failed earlier is retried here even when this policy adds
        // nothing: the caller drops deferred work only when it succeeded.
        if record_changed || self.search_progress_unsaved {
            self.persist_search_progress().await;
        }

        let before = self.crawl_queue.len();
        self.crawl_queue.retain(|checkpoint| {
            if disabled_room_ids.contains(&checkpoint.room_id) {
                stopped_room_ids.insert(checkpoint.room_id.clone());
                false
            } else {
                true
            }
        });
        if self.crawl_queue.len() != before {
            self.queued_crawl_rooms = self
                .crawl_queue
                .iter()
                .map(|checkpoint| checkpoint.room_id.clone())
                .collect();
        }
        self.pending_reread
            .retain(|room_id, _| !disabled_room_ids.contains(room_id));
        self.pending_live_completion
            .retain(|room_id, _| !disabled_room_ids.contains(room_id));
        self.reset_live_completion_if_idle();
        self.catch_up_backoff
            .retain(|room_id, _| !disabled_room_ids.contains(room_id));
        self.queued_crawl_index
            .retain(|message| !message_room_is_disabled(message, &disabled_room_ids));
        self.attachment_retries
            .retain(|message| !message_room_is_disabled(message, &disabled_room_ids));

        if let Some(checkpoint) = self.active_crawl_checkpoint.as_ref()
            && disabled_room_ids.contains(&checkpoint.room_id)
        {
            let room_id = checkpoint.room_id.clone();
            if let Some(handle) = self.active_crawl_page.take() {
                abort_and_await_task(handle).await;
            }
            self.active_crawl_checkpoint = None;
            stopped_room_ids.insert(room_id);
        }

        let rejected = std::mem::take(&mut self.policy_rejected_rooms);
        let newly_enabled = previous
            .union(&rejected)
            .filter(|room_id| {
                !disabled_room_ids.contains(*room_id)
                    && self.available_crawl_rooms.contains(*room_id)
            })
            .cloned()
            .collect();
        (stopped_room_ids.into_iter().collect(), newly_enabled)
    }

    async fn emit_history_crawl_stopped_many(&self, room_ids: Vec<String>) {
        for room_id in room_ids {
            self.emit_history_crawl_stopped(room_id).await;
        }
    }

    /// Enqueue catch-up work for rooms returning to enabled after the policy
    /// fence has been acknowledged.
    async fn resume_enabled_rooms(&mut self, newly_enabled: Vec<String>) {
        let settings = self.crawler_settings.clone();
        if settings.speed == SearchCrawlerSpeed::Paused {
            return;
        }
        for room_id in newly_enabled {
            if let Some(checkpoint) = self.catch_up_checkpoint(&room_id, &settings) {
                self.enqueue_history_crawl(checkpoint, 0, CrawlEnqueueCause::CatchUp)
                    .await;
            } else if !self.history_crawl_room_is_known(&room_id) {
                let (checkpoint, cause) = match self.resumable_crawl_checkpoint(&room_id, &settings)
                {
                    Some(checkpoint) => (checkpoint, CrawlEnqueueCause::Resume),
                    None => (
                        HistoryCrawlCheckpoint::new(
                            room_id,
                            settings.clone(),
                            self.crawl_settings_generation,
                            false,
                        ),
                        CrawlEnqueueCause::Initial,
                    ),
                };
                self.enqueue_history_crawl(checkpoint, 0, cause).await;
            }
        }
        self.start_next_history_crawl_page();
    }

    /// Auto-start idempotent background crawls when the account observes a new
    /// set of joined rooms.
    ///
    /// This mirrors Element's Seshat crawler shape: maintain a checkpoint queue
    /// and process one `/messages` page at a time. If a page has a continuation
    /// token, push_back(next_checkpoint) so other rooms get a turn first.
    ///
    /// Automatic crawls are held while a record write is owed (#2688), so this
    /// notification, through its policy, is where the write is retried.
    async fn handle_rooms_available(&mut self, notification: CrawlerRoomsNotification) {
        let CrawlerRoomsNotification {
            room_ids,
            latest_event_ids,
            disabled_room_ids,
            reopened_room_ids,
            indexing_held,
            settings,
        } = notification;
        if indexing_held {
            // #2780: the effective policy is unknown, so nothing may be read or
            // indexed yet. Queries still follow the account's content policy.
            self.set_crawler_settings(settings);
            return;
        }
        self.available_crawl_rooms = room_ids.iter().cloned().collect();
        self.latest_event_ids = latest_event_ids;
        // The account's content policy applies to queries even while the
        // crawler is paused, so record it before the speed check.
        self.set_crawler_settings(settings.clone());
        if !reopened_room_ids.is_empty() {
            let passed_through = disabled_room_ids
                .union(&reopened_room_ids)
                .cloned()
                .collect();
            let (stopped, _) = self.apply_indexing_policy_work(passed_through).await;
            self.emit_history_crawl_stopped_many(stopped).await;
        }
        let (stopped, newly_enabled) = self.apply_indexing_policy_work(disabled_room_ids).await;
        self.emit_history_crawl_stopped_many(stopped).await;
        self.resume_enabled_rooms(newly_enabled).await;

        // Membership changes prune the crawl set (and its durable record) even
        // while the crawler is paused; otherwise a departed room stays
        // committed and the restart after it rejoins skips its crawl.
        let mut stopped_room_ids = self.retain_history_crawl_rooms().await;
        if let Some(room_id) = self.abort_active_history_crawl_if_retired().await {
            stopped_room_ids.push(room_id);
        }
        for room_id in stopped_room_ids {
            self.emit_history_crawl_stopped(room_id).await;
        }

        if settings.speed == SearchCrawlerSpeed::Paused {
            self.stop_all_history_crawls().await;
            return;
        }
        for room_id in room_ids {
            if self.disabled_indexing_rooms.contains(&room_id) {
                continue;
            }
            if let Some(checkpoint) = self.catch_up_checkpoint(&room_id, &settings) {
                self.enqueue_history_crawl(checkpoint, 0, CrawlEnqueueCause::CatchUp)
                    .await;
                continue;
            }
            if self.history_crawl_room_is_known(&room_id) {
                continue;
            }
            let (checkpoint, cause) = match self.resumable_crawl_checkpoint(&room_id, &settings) {
                Some(checkpoint) => (checkpoint, CrawlEnqueueCause::Resume),
                None => (
                    HistoryCrawlCheckpoint::new(
                        room_id,
                        settings.clone(),
                        self.crawl_settings_generation,
                        false,
                    ),
                    CrawlEnqueueCause::Initial,
                ),
            };
            self.enqueue_history_crawl(checkpoint, 0, cause).await;
        }
        // `set_crawler_settings` is also called by held notifications, query
        // content policies, and attachment content policies, any of which may
        // have switched the crawler from paused to active before this
        // notification arrived. Re-arm the wait whenever it is still pending
        // without a timer, not only when this notification itself unpaused.
        // Run after catch-up enqueues so a superseded room never publishes a
        // stale Complete just before Started.
        if !self.pending_live_completion.is_empty() && self.live_completion_timer.is_none() {
            self.resume_pending_live_completions().await;
        }
        self.start_next_history_crawl_page();
    }

    async fn enqueue_history_crawl(
        &mut self,
        checkpoint: HistoryCrawlCheckpoint,
        request_id: u64,
        cause: CrawlEnqueueCause,
    ) {
        // New crawl work supersedes any deferred completion for this room: the
        // UI must not publish a stale Complete mid-crawl or overwrite Failed
        // (#2844).
        self.pending_live_completion.remove(&checkpoint.room_id);
        self.reset_live_completion_if_idle();
        if self.queued_crawl_rooms.insert(checkpoint.room_id.clone()) {
            // #1634: token-only, so a caller can tell a catch-up from a crawl
            // that starts over.
            record(
                DiagnosticEvent::new(DiagnosticLevel::Debug, "core.search", "crawl_enqueued")
                    .field(DiagnosticField::token("cause", cause.token()))
                    .field(DiagnosticField::ordinal_alias(
                        "room_alias",
                        "room",
                        crawl_room_diagnostic_alias(&checkpoint.room_id),
                    )),
            );
            self.crawl_queue.push_back(checkpoint);
            let Some(queued) = self.crawl_queue.back() else {
                return;
            };
            let _ = self
                .action_tx
                .send(vec![AppAction::HistoryCrawlStarted {
                    request_id,
                    room_id: queued.room_id.clone(),
                    timestamp_ms: crate::time::current_epoch_ms(),
                }])
                .await;
        }
    }

    async fn emit_history_crawl_stopped(&self, room_id: String) {
        let _ = self
            .action_tx
            .send(vec![AppAction::HistoryCrawlStopped { room_id }])
            .await;
    }

    fn arm_live_completion_timer(&mut self, deadline: executor::Instant) {
        self.live_completion_timer = Some(
            self.live_completion_timer
                .map_or(deadline, |old| old.min(deadline)),
        );
    }

    fn reset_live_completion_if_idle(&mut self) {
        if self.pending_live_completion.is_empty() {
            self.live_completion_timer = None;
            self.live_completion_recheck_delay = LIVE_COMPLETION_RECHECK;
        }
    }

    fn next_live_completion_recheck_delay(&mut self) -> Duration {
        let delay = self.live_completion_recheck_delay;
        self.live_completion_recheck_delay = delay.saturating_mul(2).min(CATCH_UP_POLICY_RECHECK);
        delay
    }

    async fn emit_history_crawl_completed(&self, room_id: String, indexed: u64) {
        let _ = self
            .action_tx
            .send(vec![AppAction::HistoryCrawlCompleted {
                room_id: room_id.clone(),
                indexed,
                timestamp_ms: crate::time::current_epoch_ms(),
            }])
            .await;
        self.emit(CoreEvent::Search(SearchEvent::HistoryCrawlCompleted {
            room_id,
            indexed,
        }));
    }

    async fn emit_history_crawl_waiting_for_live_search(&self, room_id: String, processed: u64) {
        let _ = self
            .action_tx
            .send(vec![AppAction::HistoryCrawlWaitingForLiveSearch {
                room_id,
                processed,
                timestamp_ms: crate::time::current_epoch_ms(),
            }])
            .await;
    }

    fn room_blocks_live_completion(&self, room_id: &str) -> bool {
        self.disabled_indexing_rooms.contains(room_id)
            || !self.completed_rooms.contains_key(room_id)
            || self.queued_crawl_rooms.contains(room_id)
            || self
                .active_crawl_checkpoint
                .as_ref()
                .is_some_and(|checkpoint| checkpoint.room_id == room_id)
            || self.catch_up_backoff.contains_key(room_id)
    }

    /// Publish `Complete (N indexed)` for rooms whose deferred live-search queue
    /// has drained, and re-arm for rooms still waiting (#2844).
    async fn settle_pending_live_completions(&mut self) {
        if self.pending_live_completion.is_empty() {
            self.reset_live_completion_if_idle();
            return;
        }
        if self.crawler_is_paused() {
            self.live_completion_timer = None;
            return;
        }
        let now_ms = crate::time::current_epoch_ms();
        let deadlines = match koushi_sdk::live_search_pending_deadlines(&self.session).await {
            Ok(deadlines) => deadlines,
            Err(_) => {
                let wait = self.next_live_completion_recheck_delay();
                self.arm_live_completion_timer(executor::Instant::now() + wait);
                return;
            }
        };
        let mut earliest_due_ms: Option<u64> = None;
        let rooms: Vec<String> = self.pending_live_completion.keys().cloned().collect();
        for room_id in rooms {
            let Some(indexed) = self.pending_live_completion.get(&room_id).copied() else {
                continue;
            };
            if self.room_blocks_live_completion(&room_id) {
                self.pending_live_completion.remove(&room_id);
                continue;
            }
            if let Some(due_ms) = deadlines.get(&room_id).copied() {
                earliest_due_ms =
                    Some(earliest_due_ms.map_or(due_ms, |current| current.min(due_ms)));
                continue;
            }
            self.pending_live_completion.remove(&room_id);
            self.live_completion_recheck_delay = LIVE_COMPLETION_RECHECK;
            self.emit_history_crawl_completed(room_id, indexed).await;
        }
        if self.pending_live_completion.is_empty() {
            self.reset_live_completion_if_idle();
            return;
        }
        if let Some(due_ms) = earliest_due_ms {
            let wait = if due_ms > now_ms {
                Duration::from_millis(due_ms - now_ms).min(CATCH_UP_POLICY_RECHECK)
            } else {
                self.next_live_completion_recheck_delay()
            };
            self.arm_live_completion_timer(executor::Instant::now() + wait);
        } else {
            self.live_completion_timer = None;
        }
    }

    /// Re-publish the waiting state for deferred completions after a pause and
    /// immediately settle any whose queue drained while paused (#2844).
    async fn resume_pending_live_completions(&mut self) {
        if self.pending_live_completion.is_empty() {
            return;
        }
        let deadlines = koushi_sdk::live_search_pending_deadlines(&self.session)
            .await
            .ok();
        let rooms: Vec<String> = self.pending_live_completion.keys().cloned().collect();
        for room_id in rooms {
            if self.room_blocks_live_completion(&room_id) {
                self.pending_live_completion.remove(&room_id);
                continue;
            }
            let should_wait = deadlines
                .as_ref()
                .is_none_or(|deadlines| deadlines.contains_key(&room_id));
            if should_wait {
                let processed = self
                    .completed_rooms
                    .get(&room_id)
                    .map_or(0, |completed| completed.processed);
                self.emit_history_crawl_waiting_for_live_search(room_id, processed)
                    .await;
            }
        }
        self.reset_live_completion_if_idle();
        if !self.pending_live_completion.is_empty() {
            Box::pin(self.settle_pending_live_completions()).await;
        }
    }

    fn arm_catch_up_timer(&mut self, deadline: executor::Instant) {
        self.catch_up_timer = Some(
            self.catch_up_timer
                .map_or(deadline, |old| old.min(deadline)),
        );
    }

    fn note_catch_up_failure(&mut self, mut checkpoint: HistoryCrawlCheckpoint) {
        if checkpoint.manual
            || self.crawler_is_paused()
            || !self.completed_rooms.contains_key(&checkpoint.room_id)
        {
            return;
        }
        // The crawler returns the last *committed* checkpoint on failure.
        // Re-check the anchor in SQLite first, since timeline pagination may
        // already have repaired the gap. That reads on from the anchor only.
        checkpoint.history_source = crate::search_crawler::CrawlHistorySource::Store;
        checkpoint.resume_cursor_needs_validation = checkpoint.persisted_cursor.is_some();
        let failures = self
            .catch_up_backoff
            .get(&checkpoint.room_id)
            .map_or(1, |entry| entry.failures.saturating_add(1));
        let retry_at = executor::Instant::now() + catch_up_retry_delay(failures);
        self.catch_up_backoff.insert(
            checkpoint.room_id.clone(),
            CatchUpBackoff {
                failures,
                retry_at,
                resume: Some(Box::new(checkpoint)),
            },
        );
        self.arm_catch_up_timer(retry_at);
    }

    /// Catch up from a completed room's recorded history boundary (#996).
    fn catch_up_checkpoint(
        &mut self,
        room_id: &str,
        settings: &SearchCrawlerSettings,
    ) -> Option<HistoryCrawlCheckpoint> {
        if self.disabled_indexing_rooms.contains(room_id) {
            return None;
        }
        let completed = self.completed_rooms.get(room_id)?;
        let latest = self.latest_event_ids.get(room_id)?;
        if completed.latest_event_id.as_deref() == Some(latest.as_str())
            || self.queued_crawl_rooms.contains(room_id)
            || self
                .active_crawl_checkpoint
                .as_ref()
                .is_some_and(|checkpoint| checkpoint.room_id == room_id)
        {
            return None;
        }
        let backoff = self.catch_up_backoff.get_mut(room_id);
        let delay = koushi_sdk::live_search_batch_delay(&self.session, room_id);
        // A live hit on the newest message cannot discharge a failed scan
        // of earlier messages. Still respect changes to the batching policy.
        if backoff.is_none()
            && delay.is_none()
            && !completed.catch_up_required
            && self.document_store.contains(latest)
        {
            return None;
        }
        let now = executor::Instant::now();
        let live_remaining = delay
            .map(|delay| {
                let elapsed = Duration::from_millis(
                    crate::time::current_epoch_ms().saturating_sub(completed.completed_at_ms),
                );
                delay.saturating_sub(elapsed)
            })
            .unwrap_or_default();
        let retry_at = backoff.as_ref().map_or(now, |entry| entry.retry_at);
        if retry_at > now || !live_remaining.is_zero() {
            if retry_at > now && retry_at >= now + live_remaining {
                increment_history_metric(
                    HistoryOrigin::Crawler,
                    HistoryMetric::CrawlerRetriesSuppressed,
                );
            }
            self.arm_catch_up_timer(
                retry_at.max(now + live_remaining.min(CATCH_UP_POLICY_RECHECK)),
            );
            return None;
        }
        if let Some(mut checkpoint) = backoff.and_then(|entry| entry.resume.take()) {
            checkpoint.settings = settings.clone();
            return Some(*checkpoint);
        }
        let checkpoint = match &completed.latest_event_id {
            Some(after_event_id) => HistoryCrawlCheckpoint::catch_up(
                room_id.to_owned(),
                settings.clone(),
                self.crawl_settings_generation,
                after_event_id.clone(),
                completed.processed,
                completed.indexed,
            ),
            // No boundary was known when the room completed (it had no latest
            // event), so the only safe catch-up is a fresh crawl.
            None => HistoryCrawlCheckpoint::new(
                room_id.to_owned(),
                settings.clone(),
                self.crawl_settings_generation,
                false,
            ),
        };
        Some(checkpoint)
    }

    async fn queue_due_catch_up(&mut self) {
        if self.crawler_is_paused() {
            return;
        }
        let settings = self.crawler_settings.clone();
        let rooms: Vec<_> = self.completed_rooms.keys().cloned().collect();
        for room_id in rooms {
            if self.available_crawl_rooms.contains(&room_id)
                && let Some(checkpoint) = self.catch_up_checkpoint(&room_id, &settings)
            {
                self.enqueue_history_crawl(checkpoint, 0, CrawlEnqueueCause::CatchUp)
                    .await;
            }
        }
    }

    /// Build a resume checkpoint from durable progress when an unfinished
    /// persisted-store crawl already committed earlier pages (#2688).
    fn resumable_crawl_checkpoint(
        &self,
        room_id: &str,
        settings: &SearchCrawlerSettings,
    ) -> Option<HistoryCrawlCheckpoint> {
        let identity = self.search_progress_identity.as_ref()?;
        let room = self
            .search_progress
            .as_ref()?
            .rooms_for(identity)
            .get(room_id)?;
        if room.backfill_complete || room.needs_reread {
            return None;
        }
        let resume = room.resume_checkpoint.as_ref()?;
        let cursor =
            koushi_sdk::MatrixPersistedEventCursor::from_stable_id(&resume.persisted_cursor)?;
        Some(HistoryCrawlCheckpoint::resume(
            room_id.to_owned(),
            settings.clone(),
            self.crawl_settings_generation,
            cursor,
            resume,
            (room.processed, room.indexed),
        ))
    }

    fn history_crawl_room_is_known(&self, room_id: &str) -> bool {
        self.completed_rooms.contains_key(room_id)
            || self.queued_crawl_rooms.contains(room_id)
            || self
                .active_crawl_checkpoint
                .as_ref()
                .is_some_and(|checkpoint| checkpoint.room_id == room_id)
    }

    /// Record the pending body-free index backlog whenever the pump is consulted
    /// and the counts changed (#1276).
    ///
    /// The nightly `crawl_backfill_timeout` token reports these counts so a
    /// stalled crawler is decidable from the log alone. Counts only: no room,
    /// event, user, body, or query data can appear here.
    fn record_crawl_backlog(&mut self) {
        let counts = (self.queued_crawl_index.len(), self.attachment_retries.len());
        if self.last_crawl_backlog_counts == Some(counts) {
            return;
        }
        self.last_crawl_backlog_counts = Some(counts);
        if counts == (0, 0) {
            return;
        }
        record(
            DiagnosticEvent::new(DiagnosticLevel::Debug, "core.search", "crawl_pump_held")
                .field(DiagnosticField::count("queued_index", counts.0 as u64))
                .field(DiagnosticField::count("pending_retries", counts.1 as u64))
                .field(DiagnosticField::count(
                    "queued_rooms",
                    self.crawl_queue.len() as u64,
                )),
        );
    }

    fn start_next_history_crawl_page(&mut self) {
        self.record_crawl_backlog();
        // Serialization covers the crawler's own work only: at most one page in
        // flight, and no next page until the completed page's body-free index
        // queue has been applied. Pending Files-admission retries are a separate
        // concern: they are bounded by the mutation queue and settled by a Files
        // query, so letting them gate the background crawl starves it for as long
        // as no Files view is opened (#1276).
        if self.active_crawl_page.is_some() || !self.queued_crawl_index.is_empty() {
            return;
        }
        // Startup delay: hold AUTOMATIC crawls until the delay elapses; manual
        // (explicit StartHistoryCrawl) checkpoints bypass it. They are also held
        // while the durable record has an unwritten change, so at most one
        // committed batch is ever ahead of the saved checkpoint (#2688).
        if !self.crawl_delay_elapsed || self.search_progress_unsaved {
            // While held only MANUAL checkpoints (never recorded) may start. If one
            // is queued (even behind automatic work), pull it to the front so the
            // pop below starts it; otherwise arm the delay timer and wait.
            match self.crawl_queue.iter().position(|c| c.manual) {
                Some(pos) => {
                    if let Some(manual) = self.crawl_queue.remove(pos) {
                        self.crawl_queue.push_front(manual);
                    }
                }
                None => {
                    if !self.crawl_delay_elapsed
                        && !self.crawl_queue.is_empty()
                        && self.crawl_delay_timer.is_none()
                    {
                        self.crawl_delay_timer = Some(executor::spawn(async {
                            executor::sleep(CRAWLER_STARTUP_DELAY).await;
                        }));
                    }
                    return;
                }
            }
        }
        let Some(mut checkpoint) = self.crawl_queue.pop_front() else {
            return;
        };
        if self.disabled_indexing_rooms.contains(&checkpoint.room_id) {
            self.queued_crawl_rooms.remove(&checkpoint.room_id);
            self.start_next_history_crawl_page();
            return;
        }
        if checkpoint.first_page {
            checkpoint.latest_event_id_at_start =
                self.latest_event_ids.get(&checkpoint.room_id).cloned();
        }
        self.queued_crawl_rooms.remove(&checkpoint.room_id);
        if !checkpoint.manual && !self.available_crawl_rooms.contains(&checkpoint.room_id) {
            self.start_next_history_crawl_page();
            return;
        }
        checkpoint.history_ledger = self.crawl_history.clone();
        let handle = crate::search_crawler::spawn_history_crawl_page(
            self.session.clone(),
            self.account_work.clone(),
            checkpoint.clone(),
        );
        self.active_crawl_checkpoint = Some(checkpoint);
        self.active_crawl_page = Some(handle);
    }

    async fn handle_history_crawl_page_result(&mut self, result: HistoryCrawlPageResult) {
        match result {
            HistoryCrawlPageResult::Success {
                checkpoint,
                messages,
                completed,
                work_permit,
            } => {
                if self.disabled_indexing_rooms.contains(&checkpoint.room_id) {
                    return;
                }
                if checkpoint.settings_generation != self.crawl_settings_generation {
                    return;
                }
                if !checkpoint.manual && !self.available_crawl_rooms.contains(&checkpoint.room_id) {
                    return;
                }
                // Completing the catch-up clears this room's failed-attempt wait.
                // A partial page is still the same failing cycle, so keeping the
                // wait lets repeated partial-success/failure cycles keep doubling.
                if completed {
                    self.catch_up_backoff.remove(&checkpoint.room_id);
                }
                // The permit covers page/index work, not Files cache admission.
                drop(work_permit);
                // A change that arrived while this scan ran is not covered by
                // it, so the scan's end may not settle the room: one fresh scan
                // serves the obligation instead (#1781). Only the scan's end
                // consumes it, so a partial page keeps making progress and a
                // stale completion never clears a newer obligation.
                let owes_follow_up = self.pending_reread.contains_key(&checkpoint.room_id);
                // The batch's Tantivy commit is already acknowledged, so the
                // durable record may advance. A crash between the commit and
                // this write replays at most this batch.
                self.record_crawl_page_progress(&checkpoint, completed, owes_follow_up)
                    .await;
                self.queue_crawl_messages(messages);
                if !completed || owes_follow_up {
                    let _ = self
                        .action_tx
                        .send(vec![AppAction::HistoryCrawlProgress {
                            room_id: checkpoint.room_id.clone(),
                            processed: checkpoint.processed,
                            indexed: checkpoint.indexed,
                            timestamp_ms: crate::time::current_epoch_ms(),
                        }])
                        .await;
                }
                if completed && owes_follow_up {
                    // The obligation is now served by a scan that starts after
                    // the change. A paused crawler admits none: the durable
                    // record keeps it and the resuming room list queues it.
                    let follow_up_origin = self
                        .pending_reread
                        .remove(&checkpoint.room_id)
                        .unwrap_or(HistoryOrigin::Crawler);
                    if !self.crawler_is_paused() {
                        if follow_up_origin == HistoryOrigin::LateDecryption {
                            record_history_metric(
                                HistoryOrigin::LateDecryption,
                                HistoryMetric::LateDecryptionCrawlerReopens,
                                1,
                            );
                        }
                        let follow_up = self.fresh_reread_checkpoint(
                            checkpoint.room_id.clone(),
                            checkpoint.manual,
                            follow_up_origin,
                        );
                        self.enqueue_history_crawl(follow_up, 0, CrawlEnqueueCause::Reopen)
                            .await;
                    }
                } else if completed {
                    let completed_at_ms = crate::time::current_epoch_ms();
                    let crawl = CompletedHistoryCrawl {
                        latest_event_id: checkpoint.latest_event_id_at_start.clone(),
                        completed_at_ms,
                        processed: checkpoint.processed,
                        indexed: checkpoint.indexed,
                        catch_up_required: checkpoint.resumed_from_durable,
                    };
                    self.completed_rooms
                        .insert(checkpoint.room_id.clone(), crawl);
                    let pending_live_due =
                        match koushi_sdk::live_search_pending_deadlines(&self.session).await {
                            Ok(deadlines) => deadlines.get(&checkpoint.room_id).copied(),
                            // Cannot prove the room searchable: keep Complete
                            // off until the queue can be read again.
                            Err(_) => Some(completed_at_ms),
                        };
                    if let Some(due_ms) = pending_live_due {
                        if self.pending_live_completion.is_empty() {
                            self.live_completion_recheck_delay = LIVE_COMPLETION_RECHECK;
                        }
                        self.pending_live_completion
                            .insert(checkpoint.room_id.clone(), checkpoint.indexed);
                        let wait = if due_ms > completed_at_ms {
                            Duration::from_millis(due_ms - completed_at_ms)
                                .min(CATCH_UP_POLICY_RECHECK)
                        } else {
                            self.next_live_completion_recheck_delay()
                        };
                        self.arm_live_completion_timer(executor::Instant::now() + wait);
                        self.emit_history_crawl_waiting_for_live_search(
                            checkpoint.room_id.clone(),
                            checkpoint.processed,
                        )
                        .await;
                    } else {
                        let _ = self
                            .action_tx
                            .send(vec![AppAction::HistoryCrawlProgress {
                                room_id: checkpoint.room_id.clone(),
                                processed: checkpoint.processed,
                                indexed: checkpoint.indexed,
                                timestamp_ms: crate::time::current_epoch_ms(),
                            }])
                            .await;
                        self.emit_history_crawl_completed(
                            checkpoint.room_id.clone(),
                            checkpoint.indexed,
                        )
                        .await;
                    }
                    // An event that arrived while this crawl ran (or while the
                    // app was closed before a durable resume) has no later
                    // notification to trigger its catch-up; check now.
                    if self.available_crawl_rooms.contains(&checkpoint.room_id)
                        && let Some(catch_up) =
                            self.catch_up_checkpoint(&checkpoint.room_id, &checkpoint.settings)
                    {
                        self.enqueue_history_crawl(catch_up, 0, CrawlEnqueueCause::CatchUp)
                            .await;
                    }
                } else {
                    let next_checkpoint = checkpoint;
                    self.queued_crawl_rooms
                        .insert(next_checkpoint.room_id.clone());
                    // Nothing is held for a room between its turns, so it
                    // yields to the queued rooms after each of them.
                    self.crawl_queue.push_back(next_checkpoint);
                }
            }
            HistoryCrawlPageResult::Failed { checkpoint, kind } => {
                if self.disabled_indexing_rooms.contains(&checkpoint.room_id) {
                    return;
                }
                if checkpoint.settings_generation != self.crawl_settings_generation {
                    return;
                }
                if !checkpoint.manual && !self.available_crawl_rooms.contains(&checkpoint.room_id) {
                    return;
                }
                if let Some(metric) = crawler_failure_metric(kind) {
                    increment_history_metric(HistoryOrigin::Crawler, metric);
                }
                let room_id = checkpoint.room_id.clone();
                self.note_catch_up_failure(checkpoint);
                // This page is gone, so nothing here serves the obligation: it
                // stays set (and durable) until a scan that starts after the
                // change completes.
                let _ = self
                    .action_tx
                    .send(vec![AppAction::HistoryCrawlFailed {
                        room_id,
                        kind,
                        timestamp_ms: crate::time::current_epoch_ms(),
                    }])
                    .await;
            }
            HistoryCrawlPageResult::Preempted { checkpoint } => {
                if self.disabled_indexing_rooms.contains(&checkpoint.room_id) {
                    return;
                }
                if checkpoint.settings_generation != self.crawl_settings_generation {
                    return;
                }
                if !checkpoint.manual && !self.available_crawl_rooms.contains(&checkpoint.room_id) {
                    return;
                }
                // No progress was made; retry this checkpoint next. The crawler's
                // next acquire blocks behind the waiting timeline (waiting_timeline),
                // so this does not livelock. The pending obligation stays set, so a
                // later page cannot settle the room before a fresh scan runs (#1781).
                self.queued_crawl_rooms.insert(checkpoint.room_id.clone());
                self.crawl_queue.push_front(checkpoint);
            }
            HistoryCrawlPageResult::Rejected { checkpoint } => {
                if self.disabled_indexing_rooms.contains(&checkpoint.room_id) {
                    return;
                }
                if checkpoint.settings_generation != self.crawl_settings_generation {
                    return;
                }
                if !checkpoint.manual && !self.available_crawl_rooms.contains(&checkpoint.room_id) {
                    return;
                }
                if self
                    .session
                    .search_indexing_allows_room(&checkpoint.room_id)
                {
                    // Allowed again already: no later notification is owed for
                    // it, so continue from the last committed checkpoint.
                    self.queued_crawl_rooms.insert(checkpoint.room_id.clone());
                    self.crawl_queue.push_back(checkpoint);
                    return;
                }
                // A room-list notification updates the SDK policy before this
                // actor hears of it. The one on its way either names the room as
                // disabled or enables it again; the room is queued from it (#2780).
                self.policy_rejected_rooms
                    .insert(checkpoint.room_id.clone());
                self.emit_history_crawl_stopped(checkpoint.room_id).await;
            }
        }
    }

    /// Adopt the account's content-indexing settings.
    ///
    /// A content-policy change invalidates any query that is verifying under the
    /// previous policy; a speed-only change does not.
    async fn sweep_reread_all_rooms(&mut self, origin: Option<HistoryOrigin>) {
        // Any room may have missed a resolution (or startup-held work);
        // there is no way to know which, so every joined room is re-read from
        // its persisted chunks rather than left with a stale index. The sweep
        // coalesces into one obligation per room and one record write for all of
        // them, so repeated reports over unchanged work publish nothing (#1781).
        let rooms = self
            .available_crawl_rooms
            .iter()
            .cloned()
            .collect::<Vec<_>>();
        let mut record_changed = false;
        for room_id in rooms {
            record_changed |= self.note_reread_needed(&room_id);
            if !self.disabled_indexing_rooms.contains(&room_id) {
                let room_origin = origin.unwrap_or(HistoryOrigin::Crawler);
                self.enqueue_reread(room_id, room_origin).await;
            }
        }
        if record_changed {
            self.persist_search_progress().await;
        }
        if !self.crawler_is_paused() {
            self.start_next_history_crawl_page();
        }
    }

    /// Reopen one room's indexing because its stored events changed in place.
    ///
    /// The room stops being skippable, and it is re-read now rather than at the
    /// next launch. Only joined rooms are recorded, so an unknown room cannot
    /// grow the durable record.
    async fn mark_room_needs_reread(&mut self, room_id: &str, origin: HistoryOrigin) {
        let record_changed = self.note_reread_needed(room_id);
        if self.available_crawl_rooms.contains(room_id)
            && !self.disabled_indexing_rooms.contains(room_id)
        {
            self.enqueue_reread(room_id.to_owned(), origin).await;
            if !self.crawler_is_paused() {
                self.start_next_history_crawl_page();
            }
        }
        if record_changed {
            self.persist_search_progress().await;
        }
    }

    fn crawler_is_paused(&self) -> bool {
        self.crawler_settings.speed == SearchCrawlerSpeed::Paused
    }

    /// Record one room's durable reread obligation without publishing it.
    ///
    /// Returns whether the persisted record has to be written again: a signal
    /// over a room that already owes a reread changes nothing, so a burst of
    /// them rewrites nothing (#1781).
    fn note_reread_needed(&mut self, room_id: &str) -> bool {
        let known = self.available_crawl_rooms.contains(room_id)
            || self
                .search_progress
                .as_ref()
                .is_some_and(|progress| progress.room(room_id).is_some());
        if !known {
            return false;
        }
        let recorded = self
            .search_progress
            .as_ref()
            .is_some_and(|progress| progress.room(room_id).is_some());
        let mut newly_owed = false;
        if let Some(progress) = self.search_progress.as_mut() {
            let room = progress.room_mut(room_id);
            newly_owed = !room.needs_reread || room.resume_checkpoint.is_some();
            room.needs_reread = true;
            room.resume_checkpoint = None;
        }
        self.completed_rooms.remove(room_id);
        self.pending_live_completion.remove(room_id);
        self.reset_live_completion_if_idle();
        // A fresh reread supersedes any catch-up retry wait for this room.
        self.catch_up_backoff.remove(room_id);
        // The re-read rebuilds the room's rows as it goes, so the on-demand
        // rebuild is no longer its owner.
        self.files_rebuild_pending.remove(room_id);
        // A record whose last write failed still owes that write: retrying it
        // here is what keeps a reopen durable across a restart (#1781).
        (newly_owed && recorded) || self.search_progress_unsaved
    }

    /// Queue what a reread obligation needs, or coalesce it into work that can
    /// still cover the change (#1781).
    async fn enqueue_reread(&mut self, room_id: String, origin: HistoryOrigin) {
        // A page already reading this room started before the change and may
        // have passed it, so it cannot settle the room: keep exactly one
        // follow-up, served when that scan ends. This is recorded while paused
        // too, so a page that outlives a pause cannot settle the room either.
        if self
            .active_crawl_checkpoint
            .as_ref()
            .is_some_and(|checkpoint| checkpoint.room_id == room_id)
        {
            self.pending_reread.insert(room_id, origin);
            return;
        }
        // `queued_crawl_rooms` is the queue's own index: a room it does not
        // name has no checkpoint to coalesce into, so a lag sweep over many
        // rooms does not scan the queue once per room.
        if self.queued_crawl_rooms.contains(&room_id) {
            let Some(position) = self
                .crawl_queue
                .iter()
                .position(|checkpoint| checkpoint.room_id == room_id)
            else {
                return;
            };
            // A queued full reread that has read nothing yet covers the change
            // by itself. A continuation or a catch-up starts from a position it
            // already reached, so it becomes a full scan instead of resuming
            // behind what it walked past.
            if !self.crawl_queue[position].starts_over() {
                let manual = self.crawl_queue[position].manual;
                let replacement = self.fresh_reread_checkpoint(room_id.clone(), manual, origin);
                self.crawl_queue[position] = replacement;
                if origin == HistoryOrigin::LateDecryption {
                    record_history_metric(
                        HistoryOrigin::LateDecryption,
                        HistoryMetric::LateDecryptionCrawlerReopens,
                        1,
                    );
                }
            } else if origin != HistoryOrigin::Crawler {
                self.crawl_queue[position].read_origin = origin;
            }
            // Whatever is queued now starts over, so it serves the obligation.
            self.pending_reread.remove(&room_id);
            return;
        }
        // Nothing is queued to absorb it. A paused crawler admits no new work:
        // the durable record keeps the obligation and the resuming room list
        // queues it.
        if self.crawler_is_paused() {
            return;
        }
        self.pending_reread.remove(&room_id);
        let checkpoint = self.fresh_reread_checkpoint(room_id, false, origin);
        if origin == HistoryOrigin::LateDecryption {
            record_history_metric(
                HistoryOrigin::LateDecryption,
                HistoryMetric::LateDecryptionCrawlerReopens,
                1,
            );
        }
        self.enqueue_history_crawl(checkpoint, 0, CrawlEnqueueCause::Reopen)
            .await;
    }

    /// A checkpoint that reads a room from its newest event, which is what a
    /// reread obligation needs.
    fn fresh_reread_checkpoint(
        &self,
        room_id: String,
        manual: bool,
        origin: HistoryOrigin,
    ) -> HistoryCrawlCheckpoint {
        let mut checkpoint = HistoryCrawlCheckpoint::new(
            room_id,
            self.crawler_settings.clone(),
            self.crawl_settings_generation,
            manual,
        );
        checkpoint.read_origin = origin;
        checkpoint
    }

    /// Apply a record a previous session loaded, without the store round trip.
    #[cfg(test)]
    pub(crate) fn adopt_loaded_progress(
        &mut self,
        progress: SearchProgress,
        index_instance: String,
    ) {
        self.search_progress = Some(progress);
        self.search_progress_index_instance = index_instance;
        self.search_progress_identity = None;
    }

    #[cfg(test)]
    pub(crate) fn new_for_crawl_test(
        session: Arc<MatrixClientSession>,
        action_tx: mpsc::Sender<Vec<AppAction>>,
        event_tx: broadcast::Sender<CoreEvent>,
        msg_rx: mpsc::Receiver<SearchActorMessage>,
        account_work: AccountWorkScheduler,
        progress_store: (
            crate::store::StoreActor,
            koushi_protocol::SessionKeyId,
            String,
        ),
    ) -> Self {
        let (store, key_id, index_instance) = progress_store;
        let mut actor = Self::new(session, action_tx, event_tx, msg_rx, account_work);
        actor.crawl_delay_elapsed = true;
        actor.search_progress_writer = Some((store, key_id));
        actor.search_progress_index_instance = index_instance;
        actor
    }

    #[cfg(test)]
    pub(crate) async fn handle_actor_message_for_test(&mut self, msg: SearchActorMessage) {
        let _ = self.handle_actor_message(msg).await;
    }

    #[cfg(test)]
    pub(crate) async fn handle_rooms_available_for_test(
        &mut self,
        notification: CrawlerRoomsNotification,
    ) {
        // The production handler with the pump held as during the startup
        // delay, so no background page spawns and callers can drive individual
        // crawl batches deterministically.
        let delay_elapsed = std::mem::replace(&mut self.crawl_delay_elapsed, false);
        self.handle_rooms_available(notification).await;
        self.crawl_delay_elapsed = delay_elapsed;
        if let Some(timer) = self.crawl_delay_timer.take() {
            abort_and_await_task(timer).await;
        }
    }

    /// Run the crawl pump once and report whether it started a page. The page
    /// is aborted so the test keeps driving batches itself.
    #[cfg(test)]
    pub(crate) async fn pump_starts_page_for_test(&mut self) -> bool {
        self.queued_crawl_index.clear();
        self.start_next_history_crawl_page();
        let Some(handle) = self.active_crawl_page.take() else {
            return false;
        };
        abort_and_await_task(handle).await;
        if let Some(checkpoint) = self.active_crawl_checkpoint.take() {
            self.queued_crawl_rooms.insert(checkpoint.room_id.clone());
            self.crawl_queue.push_front(checkpoint);
        }
        true
    }

    /// Make the queued page active with `work` as its task (#2780).
    #[cfg(test)]
    pub(crate) fn hold_active_page_for_test(
        &mut self,
        work: impl Future<Output = ()> + Send + 'static,
    ) {
        let checkpoint = self
            .pop_crawl_checkpoint_for_test()
            .expect("a queued crawl page");
        self.active_crawl_checkpoint = Some(checkpoint.clone());
        self.active_crawl_page = Some(executor::spawn(async move {
            work.await;
            HistoryCrawlPageResult::Preempted { checkpoint }
        }));
    }

    /// Project one event into the body-free document store, as live sync does.
    #[cfg(test)]
    pub(crate) fn project_live_event_for_test(&mut self, message: SearchIndexMessage) {
        self.apply_index_message(message);
    }

    #[cfg(test)]
    pub(crate) fn pop_crawl_checkpoint_for_test(&mut self) -> Option<HistoryCrawlCheckpoint> {
        let mut checkpoint = self.crawl_queue.pop_front()?;
        if checkpoint.first_page {
            checkpoint.latest_event_id_at_start =
                self.latest_event_ids.get(&checkpoint.room_id).cloned();
        }
        self.queued_crawl_rooms.remove(&checkpoint.room_id);
        checkpoint.history_ledger = self.crawl_history.clone();
        Some(checkpoint)
    }

    #[cfg(test)]
    pub(crate) async fn handle_crawl_result_for_test(&mut self, result: HistoryCrawlPageResult) {
        self.handle_history_crawl_page_result(result).await;
    }

    #[cfg(test)]
    pub(crate) async fn settle_pending_live_completions_for_test(&mut self) {
        self.live_completion_timer = None;
        self.settle_pending_live_completions().await;
    }

    #[cfg(test)]
    pub(crate) fn has_live_completion_timer_for_test(&self) -> bool {
        self.live_completion_timer.is_some()
    }

    #[cfg(test)]
    pub(crate) fn live_completion_timer_deadline_for_test(&self) -> Option<executor::Instant> {
        self.live_completion_timer
    }

    #[cfg(test)]
    pub(crate) fn has_pending_live_completion_for_test(&self, room_id: &str) -> bool {
        self.pending_live_completion.contains_key(room_id)
    }

    #[cfg(test)]
    pub(crate) fn spawn_run_for_crawl_test(
        self,
        index_rx: mpsc::Receiver<SearchIndexMessage>,
    ) -> executor::JoinHandle<()> {
        executor::spawn(self.run(index_rx))
    }

    #[cfg(test)]
    pub(crate) fn seed_pending_live_completion_for_test(
        &mut self,
        room_id: &str,
        latest_event_id: &str,
        processed: u64,
        indexed: u64,
    ) {
        self.available_crawl_rooms.insert(room_id.to_owned());
        self.latest_event_ids
            .insert(room_id.to_owned(), latest_event_id.to_owned());
        self.completed_rooms.insert(
            room_id.to_owned(),
            CompletedHistoryCrawl {
                latest_event_id: Some(latest_event_id.to_owned()),
                completed_at_ms: crate::time::current_epoch_ms(),
                processed,
                indexed,
                catch_up_required: false,
            },
        );
        self.pending_live_completion
            .insert(room_id.to_owned(), indexed);
        self.live_completion_recheck_delay = LIVE_COMPLETION_RECHECK;
        self.arm_live_completion_timer(executor::Instant::now() + LIVE_COMPLETION_RECHECK);
    }

    /// Record what a committed crawl batch means for the durable record.
    ///
    /// Only automatic crawls are recorded: a manual probe may name a room
    /// outside the joined set, and it is pruned on the next notification anyway.
    async fn record_crawl_page_progress(
        &mut self,
        checkpoint: &HistoryCrawlCheckpoint,
        completed: bool,
        owes_follow_up: bool,
    ) {
        if checkpoint.manual || self.search_progress.is_none() {
            return;
        }
        let completed_at_ms = crate::time::current_epoch_ms();
        if let Some(progress) = self.search_progress.as_mut() {
            let room = progress.room_mut(&checkpoint.room_id);
            room.processed = checkpoint.processed;
            room.indexed = checkpoint.indexed;
            if completed && !owes_follow_up {
                room.backfill_complete = true;
                room.latest_event_id = checkpoint.latest_event_id_at_start.clone();
                room.completed_at_ms = Some(completed_at_ms);
                // Written together with the cursor's removal: a crash before the
                // catch-up runs must not lose that it is owed (#2688).
                room.catch_up_required = checkpoint.resumed_from_durable;
                // A completed crawl has just read the whole room, so a late
                // decryption that reopened it is settled by this pass.
                room.needs_reread = false;
                room.resume_checkpoint = None;
            } else if !completed
                && !owes_follow_up
                && let Some(deferred) = checkpoint.deferred_resume.as_ref()
            {
                // While a resumed crawl is catching up newer events / sync gaps
                // before continuing older chunks, keep the older durable resume
                // cursor intact with any newly discovered pending redactions
                // merged in so a crash mid-catch-up replays safely (#2688).
                room.resume_checkpoint = Some(RoomCrawlResumeCheckpoint {
                    persisted_cursor: deferred.persisted_cursor.as_stable_id(),
                    anchor_event_id: deferred.anchor_event_id.clone(),
                    latest_event_id_at_start: deferred.original_latest_event_id_at_start.clone(),
                    store_tail_event_id: deferred.original_store_tail_event_id.clone(),
                    pending_redactions: checkpoint.pending_redactions.iter().cloned().collect(),
                });
            } else if !completed && !owes_follow_up && checkpoint.catch_up_after.is_none() {
                // Kept while a gap is being repaired: the committed cursor is
                // still the crawl's position (#2688).
                room.resume_checkpoint = match (
                    checkpoint.persisted_cursor,
                    checkpoint.persisted_cursor_anchor_event_id.as_ref(),
                    checkpoint.latest_event_id_at_start.as_ref(),
                ) {
                    (Some(cursor), Some(anchor), Some(latest_at_start)) => {
                        Some(RoomCrawlResumeCheckpoint {
                            persisted_cursor: cursor.as_stable_id(),
                            anchor_event_id: anchor.clone(),
                            latest_event_id_at_start: latest_at_start.clone(),
                            store_tail_event_id: checkpoint.store_tail_event_id.clone(),
                            pending_redactions: checkpoint
                                .pending_redactions
                                .iter()
                                .cloned()
                                .collect(),
                        })
                    }
                    _ => None,
                };
            } else {
                room.resume_checkpoint = None;
            }
            if room.resume_checkpoint.is_some() {
                // A committed batch of a reread has superseded the old
                // completion. Resume this pass after a restart. A new
                // invalidation clears the cursor and sets needs_reread again.
                room.backfill_complete = false;
                room.needs_reread = false;
            }
        }
        self.persist_search_progress().await;
    }

    /// The identity the running index and content policy produce.
    fn crawl_progress_identity(&self, settings: &SearchCrawlerSettings) -> SearchProgressIdentity {
        SearchProgressIdentity {
            index_contract_version: crate::store::SEARCH_INDEX_CONTRACT_VERSION,
            index_instance: self.search_progress_index_instance.clone(),
            include_media_captions: settings.include_media_captions,
            include_filenames: settings.include_filenames,
        }
    }

    /// Seed the in-session completed set from the durable record.
    ///
    /// Runs on the first settings the actor sees and whenever they change: a
    /// record written under another index instance or content policy describes a
    /// different index, so nothing from it is trusted. A room with queued
    /// late-decryption work is deliberately not seeded, so it is re-crawled.
    fn resolve_crawl_progress_identity(&mut self, settings: &SearchCrawlerSettings) {
        let identity = self.crawl_progress_identity(settings);
        if self.search_progress_identity.as_ref() == Some(&identity) {
            return;
        }
        self.search_progress_identity = Some(identity.clone());
        // A record the running index and content policy do not describe is a
        // migration, and an account that has never crawled has no file at all.
        // Either way the session holds a record under the running identity, so a
        // later page writes one instead of nothing.
        let mut progress = self
            .search_progress
            .take()
            .unwrap_or_else(|| SearchProgress::new(identity.clone()));
        progress.adopt_identity(identity.clone());
        self.search_progress = Some(progress);
        let progress = self.search_progress.as_ref().expect("progress just set");

        let settled = progress
            .rooms_for(&identity)
            .iter()
            .filter(|(_, room)| room.is_settled())
            .map(|(room_id, room)| {
                (
                    room_id.clone(),
                    CompletedHistoryCrawl {
                        latest_event_id: room.latest_event_id.clone(),
                        completed_at_ms: room.completed_at_ms.unwrap_or_default(),
                        processed: room.processed,
                        indexed: room.indexed,
                        catch_up_required: room.catch_up_required,
                    },
                )
            })
            .collect::<Vec<_>>();
        let resumable_rooms = progress
            .rooms_for(&identity)
            .iter()
            .filter(|(_, room)| {
                !room.backfill_complete && !room.needs_reread && room.resume_checkpoint.is_some()
            })
            .map(|(room_id, _)| room_id.clone())
            .collect::<Vec<_>>();
        for (room_id, completed) in settled {
            // A skipped room has no attachment rows in this session's body-free
            // document store; they are rebuilt from persisted store on demand.
            self.files_rebuild_pending
                .entry(room_id.clone())
                .or_insert(None);
            self.completed_rooms.insert(room_id, completed);
        }
        for room_id in resumable_rooms {
            // A resumed crawl skips chunks committed in an earlier session, so
            // any attachment rows in those chunks are rebuilt on demand.
            self.files_rebuild_pending.entry(room_id).or_insert(None);
        }
    }

    /// Write the durable record.
    ///
    /// Runs inline so the single-threaded actor never has two writes in flight,
    /// which is what keeps a later record from being replaced by an earlier one.
    async fn persist_search_progress(&mut self) {
        let Some((store, key_id)) = self.search_progress_writer.clone() else {
            return;
        };
        let Some(progress) = self.search_progress.clone() else {
            return;
        };
        let started = std::time::Instant::now();
        let saved =
            executor::spawn_blocking(move || store.save_search_progress(&key_id, &progress)).await;
        record_history_metric(
            HistoryOrigin::Maintenance,
            HistoryMetric::ElapsedMicros,
            started.elapsed().as_micros().min(u128::from(u64::MAX)) as u64,
        );
        increment_history_metric(HistoryOrigin::Maintenance, HistoryMetric::StatementWork);
        self.search_progress_unsaved = !matches!(saved, Ok(Ok(())));
        if self.search_progress_unsaved {
            // Losing the write costs a re-crawl of what it described, never a
            // skipped room, because the file only ever names committed rooms.
            record(
                DiagnosticEvent::new(
                    DiagnosticLevel::Debug,
                    "core.search",
                    "crawl_progress_save_failed",
                )
                .field(DiagnosticField::token("failure", "store_unavailable"))
                .field(DiagnosticField::token("outcome", "crawl_again")),
            );
        }
    }

    fn set_crawler_settings(&mut self, settings: SearchCrawlerSettings) {
        if content_policy_changed(&self.crawler_settings, &settings) {
            self.catch_up_backoff.clear();
            self.content_policy_generation = self.content_policy_generation.wrapping_add(1);
            // Rows admitted under the previous policy are no longer admissible: a
            // filename the account has just opted out of must not stay readable
            // through the Files view until some later message happens to replace
            // it. Subsequent admitted projections/crawls repopulate the metadata.
            self.document_store.clear();
            self.attachment_retries.clear();
            self.queued_crawl_index.clear();
        }
        self.crawler_settings = settings.clone();
        self.resolve_crawl_progress_identity(&settings);
    }

    async fn retain_history_crawl_rooms(&mut self) -> Vec<String> {
        let mut stopped_room_ids = std::collections::BTreeSet::new();
        for room_id in self.completed_rooms.keys() {
            if !self.available_crawl_rooms.contains(room_id) {
                stopped_room_ids.insert(room_id.clone());
            }
        }
        for checkpoint in &self.crawl_queue {
            if !checkpoint.manual && !self.available_crawl_rooms.contains(&checkpoint.room_id) {
                stopped_room_ids.insert(checkpoint.room_id.clone());
            }
        }
        self.completed_rooms
            .retain(|room_id, _| self.available_crawl_rooms.contains(room_id));
        self.pending_live_completion
            .retain(|room_id, _| self.available_crawl_rooms.contains(room_id));
        self.reset_live_completion_if_idle();
        self.catch_up_backoff
            .retain(|room_id, _| self.available_crawl_rooms.contains(room_id));
        self.crawl_queue.retain(|checkpoint| {
            checkpoint.manual || self.available_crawl_rooms.contains(&checkpoint.room_id)
        });
        self.queued_crawl_rooms = self
            .crawl_queue
            .iter()
            .map(|checkpoint| checkpoint.room_id.clone())
            .collect();
        // A departed room owes nothing: its obligation is settled by the crawl
        // set that dropped it (#1781).
        self.pending_reread
            .retain(|room_id, _| self.available_crawl_rooms.contains(room_id));

        // A departed room must not keep a completion, or the next session would
        // skip its backfill when it rejoins.
        let stopped = stopped_room_ids.into_iter().collect::<Vec<_>>();
        let forgets_recorded_room = self.search_progress.as_ref().is_some_and(|progress| {
            stopped
                .iter()
                .any(|room_id| progress.room(room_id).is_some())
        });
        if forgets_recorded_room {
            if let Some(progress) = self.search_progress.as_mut() {
                for room_id in &stopped {
                    progress.forget(room_id);
                }
            }
            for room_id in &stopped {
                self.files_rebuild_pending.remove(room_id);
            }
            self.persist_search_progress().await;
        }

        stopped
    }

    async fn abort_active_history_crawl_if_retired(&mut self) -> Option<String> {
        let retired_room_id = self
            .active_crawl_checkpoint
            .as_ref()
            .filter(|checkpoint| {
                !checkpoint.manual && !self.available_crawl_rooms.contains(&checkpoint.room_id)
            })
            .map(|checkpoint| checkpoint.room_id.clone());
        if retired_room_id.is_some() {
            if let Some(handle) = self.active_crawl_page.take() {
                abort_and_await_task(handle).await;
            }
            self.active_crawl_checkpoint = None;
        }
        retired_room_id
    }

    async fn remove_history_crawl_room(&mut self, room_id: &str) {
        let forgets_recorded_room = self
            .search_progress
            .as_ref()
            .is_some_and(|progress| progress.room(room_id).is_some());
        if forgets_recorded_room {
            if let Some(progress) = self.search_progress.as_mut() {
                progress.forget(room_id);
            }
            self.files_rebuild_pending.remove(room_id);
            self.persist_search_progress().await;
        }
        self.crawl_queue
            .retain(|checkpoint| checkpoint.room_id != room_id);
        self.queued_crawl_rooms.remove(room_id);
        self.pending_reread.remove(room_id);
        self.completed_rooms.remove(room_id);
        self.pending_live_completion.remove(room_id);
        self.reset_live_completion_if_idle();
        self.catch_up_backoff.remove(room_id);
        let active_matches = self
            .active_crawl_checkpoint
            .as_ref()
            .is_some_and(|checkpoint| checkpoint.room_id == room_id);
        if active_matches {
            if let Some(handle) = self.active_crawl_page.take() {
                abort_and_await_task(handle).await;
            }
            self.active_crawl_checkpoint = None;
        }
    }

    async fn stop_all_history_crawls(&mut self) {
        let mut stopped_room_ids = std::collections::BTreeSet::new();
        stopped_room_ids.extend(self.queued_crawl_rooms.iter().cloned());
        if self.live_completion_timer.is_some() {
            stopped_room_ids.extend(self.pending_live_completion.keys().cloned());
        }
        if let Some(checkpoint) = &self.active_crawl_checkpoint {
            stopped_room_ids.insert(checkpoint.room_id.clone());
        }
        self.crawl_queue.clear();
        self.queued_crawl_rooms.clear();
        self.pending_reread.clear();
        self.catch_up_backoff.clear();
        if let Some(handle) = self.active_crawl_page.take() {
            abort_and_await_task(handle).await;
        }
        self.active_crawl_checkpoint = None;
        if let Some(timer) = self.crawl_delay_timer.take() {
            abort_and_await_task(timer).await;
        }
        self.catch_up_timer = None;
        // Pause stops the deferred-completion wait, but keeps the pending room
        // so resuming can publish its status again (#2844).
        self.live_completion_timer = None;
        self.live_completion_recheck_delay = LIVE_COMPLETION_RECHECK;
        for room_id in stopped_room_ids {
            self.emit_history_crawl_stopped(room_id).await;
        }
    }

    async fn invalidate_history_crawler_cache(&mut self) {
        self.completed_rooms.clear();
        self.pending_live_completion.clear();
        self.live_completion_timer = None;
        self.live_completion_recheck_delay = LIVE_COMPLETION_RECHECK;
        // Attachment rows were built under the old content policy, and the
        // Files view must rebuild them under the new one.
        self.document_store.clear();
        self.attachment_retries.clear();
        self.queued_crawl_index.clear();
        self.files_rebuild_pending.clear();
        if let Some(progress) = self.search_progress.as_mut() {
            // An explicit invalidation says the recorded completions no longer
            // describe the index, so they go durably, not only in memory: a
            // restart before the recrawl finishes must not trust them again.
            progress.clear_rooms();
            self.persist_search_progress().await;
        }
        self.stop_all_history_crawls().await;
    }

    async fn rebuild_search_index(&mut self) {
        self.document_store.clear();
        self.crawl_settings_generation = self.crawl_settings_generation.wrapping_add(1);
        self.invalidate_history_crawler_cache().await;
    }

    fn emit(&self, event: CoreEvent) {
        let _ = self.event_tx.send(event);
    }
}

impl Drop for SearchActor {
    fn drop(&mut self) {
        if let Some(task) = &self.active_sdk_search {
            task.abort();
        }
        if let Some(task) = &self.active_crawl_page {
            task.abort();
        }
        if let Some(task) = &self.crawl_delay_timer {
            task.abort();
        }
    }
}

fn message_room_is_disabled(
    message: &SearchIndexMessage,
    disabled: &std::collections::BTreeSet<String>,
) -> bool {
    match message {
        SearchIndexMessage::Upsert { room_id, .. } | SearchIndexMessage::Edit { room_id, .. } => {
            disabled.contains(room_id)
        }
        SearchIndexMessage::Redact { .. } => false,
    }
}

async fn abort_and_await_task<T>(task: executor::JoinHandle<T>) {
    task.abort();
    let _ = task.await;
}

/// Failure classes for a direct (non-GUI) search request.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DirectSearchFailure {
    /// The account has no ready session to search.
    AccountInactive,
    /// The account already runs the maximum number of direct searches.
    Capacity,
    /// A requested room is not joined by this account.
    ForbiddenRoom,
    /// The encrypted index could not answer.
    Search(SearchFailureKind),
}

/// Run one search for a direct caller (#1524).
///
/// Shares the account's encrypted index and candidate verification with the GUI
/// search path, but owns no app state: the caller receives the compacted result
/// set directly and no `AppAction` is reduced, so a GUI search pane is never
/// touched and concurrent callers cannot supersede each other.
pub(crate) async fn run_direct_search(
    session: Arc<MatrixClientSession>,
    query: String,
    room_ids: Vec<String>,
    settings: SearchCrawlerSettings,
) -> Result<Vec<SearchResultItem>, DirectSearchFailure> {
    let room_filter = if room_ids.is_empty() {
        SearchRoomFilter::AllRooms
    } else {
        for room_id in &room_ids {
            let Ok(parsed) = matrix_sdk::ruma::RoomId::parse(room_id) else {
                return Err(DirectSearchFailure::ForbiddenRoom);
            };
            match session.client().get_room(&parsed) {
                Some(room) if room.state() == matrix_sdk::RoomState::Joined => {}
                _ => return Err(DirectSearchFailure::ForbiddenRoom),
            }
        }
        SearchRoomFilter::OnlyRooms(room_ids)
    };
    let query = query.trim().to_owned();
    if query.is_empty() {
        return Ok(Vec::new());
    }
    let scope = SearchScope::AllRooms;
    let sdk_scope = matrix_sdk_search_scope(&scope, &room_filter);
    let mut verified_by_identity: HashMap<(String, String), VerifiedCandidate> = HashMap::new();
    for variant in cjk_search_query_variants(&query) {
        let outcome =
            verify_literal_candidates(&session, &variant, &sdk_scope, &room_filter, &settings)
                .await
                .map_err(DirectSearchFailure::Search)?;
        for candidate in outcome.results {
            let identity = (
                candidate.result.room_id.clone(),
                candidate.result.event_id.clone(),
            );
            match verified_by_identity.entry(identity) {
                std::collections::hash_map::Entry::Occupied(mut entry) => {
                    if entry.get().index_key < candidate.index_key {
                        entry.insert(candidate);
                    }
                }
                std::collections::hash_map::Entry::Vacant(entry) => {
                    entry.insert(candidate);
                }
            }
        }
    }
    Ok(compact_search_results(&select_newest(
        verified_by_identity.into_values().collect(),
    )))
}

pub(crate) fn compact_search_results(
    results: &[koushi_state::SearchResult],
) -> Vec<SearchResultItem> {
    results
        .iter()
        .map(|result| SearchResultItem {
            room_id: result.room_id.clone(),
            event_id: result.event_id.clone(),
            snippet: result.snippet.clone(),
            sender_id: result.sender.clone(),
            timestamp_ms: result.timestamp_ms,
        })
        .collect()
}

fn record_search_finish(
    request_id: RequestId,
    stage: &'static str,
    projected_results: &[koushi_state::SearchResult],
    duration_ms: u128,
) {
    record(
        DiagnosticEvent::new(DiagnosticLevel::Debug, "core.search", stage)
            .field(DiagnosticField::request_id(
                "request_id",
                request_id.connection_id.0,
                request_id.sequence,
            ))
            .field(DiagnosticField::count(
                "results",
                projected_results.len() as u64,
            ))
            .field(DiagnosticField::count(
                "result_rooms",
                projected_results
                    .iter()
                    .map(|result| result.room_id.as_str())
                    .collect::<HashSet<_>>()
                    .len() as u64,
            ))
            .field(DiagnosticField::milliseconds("duration", duration_ms)),
    );
}

fn record_stale_sdk_drop(
    request_id: RequestId,
    generation: u64,
    active_generation: u64,
    reason: &'static str,
) {
    record(
        DiagnosticEvent::new(DiagnosticLevel::Debug, "core.search", "stale_sdk_drop")
            .field(DiagnosticField::request_id(
                "request_id",
                request_id.connection_id.0,
                request_id.sequence,
            ))
            .field(DiagnosticField::count("generation", generation))
            .field(DiagnosticField::count(
                "active_generation",
                active_generation,
            ))
            .field(DiagnosticField::token("reason", reason)),
    );
}

fn record_search_sdk_failure(request_id: RequestId, kind: SearchFailureKind, duration_ms: u128) {
    record(
        DiagnosticEvent::new(DiagnosticLevel::Debug, "core.search", "sdk_failed")
            .field(DiagnosticField::request_id(
                "request_id",
                request_id.connection_id.0,
                request_id.sequence,
            ))
            .field(DiagnosticField::token(
                "kind",
                search_failure_trace_label(kind),
            ))
            .field(DiagnosticField::milliseconds("duration", duration_ms)),
    );
}

fn search_failure_trace_label(kind: SearchFailureKind) -> &'static str {
    match kind {
        SearchFailureKind::IndexUnavailable => "index_unavailable",
        SearchFailureKind::Query => "query",
        SearchFailureKind::Internal => "internal",
    }
}

fn matrix_sdk_search_scope(
    scope: &SearchScope,
    room_filter: &SearchRoomFilter,
) -> koushi_sdk::MatrixSearchScope {
    match scope {
        SearchScope::CurrentRoom { room_id } => koushi_sdk::MatrixSearchScope::CurrentRoom {
            room_id: room_id.clone(),
        },
        SearchScope::CurrentSpace { .. } => match room_filter {
            SearchRoomFilter::OnlyRooms(room_ids) => koushi_sdk::MatrixSearchScope::RoomSet {
                room_ids: room_ids.clone(),
            },
            SearchRoomFilter::AllRooms => koushi_sdk::MatrixSearchScope::AllRooms,
        },
        SearchScope::AllRooms => koushi_sdk::MatrixSearchScope::AllRooms,
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "actor wiring: independent owned handles moved into one task"
)]
async fn run_sdk_query(
    session: Arc<MatrixClientSession>,
    generation: u64,
    request_id: RequestId,
    query: String,
    scope: SearchScope,
    room_filter: SearchRoomFilter,
    sdk_scope: koushi_sdk::MatrixSearchScope,
    settings: SearchCrawlerSettings,
    content_policy_generation: u64,
    variants: Vec<String>,
) -> SearchSdkQueryResult {
    let sdk_started = Instant::now();
    let mut verification = IndexCandidateVerification::default();
    let mut verified_by_identity: HashMap<(String, String), VerifiedCandidate> = HashMap::new();

    for (variant_index, query_variant) in variants.iter().enumerate() {
        let variant_started = Instant::now();
        let outcome = match verify_literal_candidates(
            &session,
            query_variant,
            &sdk_scope,
            &room_filter,
            &settings,
        )
        .await
        {
            Ok(outcome) => outcome,
            Err(kind) => {
                return SearchSdkQueryResult {
                    generation,
                    request_id,
                    query,
                    scope,
                    room_filter,
                    content_policy_generation,
                    projection: Err(kind),
                    sdk_total_ms: sdk_started.elapsed().as_millis(),
                };
            }
        };
        let elapsed_ms = variant_started.elapsed().as_millis();
        record(
            DiagnosticEvent::new(DiagnosticLevel::Debug, "core.search", "sdk_variant")
                .field(DiagnosticField::request_id(
                    "request_id",
                    request_id.connection_id.0,
                    request_id.sequence,
                ))
                .field(DiagnosticField::count("variant", variant_index as u64))
                .field(DiagnosticField::boolean(
                    "raw_variant",
                    query_variant == &query,
                ))
                .field(DiagnosticField::count(
                    "candidates",
                    outcome.in_scope as u64,
                ))
                .field(DiagnosticField::count("verified", outcome.verified as u64))
                .field(DiagnosticField::milliseconds("duration", elapsed_ms)),
        );

        verification.in_scope += outcome.in_scope;
        verification.resolved += outcome.resolved;
        verification.verified += outcome.verified;
        verification.rooms.extend(outcome.rooms);
        for candidate in outcome.results {
            let identity = (
                candidate.result.room_id.clone(),
                candidate.result.event_id.clone(),
            );
            match verified_by_identity.entry(identity) {
                // One message can match more than one query variant; keep the
                // newer index position of the two.
                std::collections::hash_map::Entry::Occupied(mut entry) => {
                    if entry.get().index_key < candidate.index_key {
                        entry.insert(candidate);
                    }
                }
                std::collections::hash_map::Entry::Vacant(entry) => {
                    entry.insert(candidate);
                }
            }
        }
    }

    let total_ms = sdk_started.elapsed().as_millis();
    SearchSdkQueryResult {
        generation,
        request_id,
        query,
        scope,
        room_filter,
        content_policy_generation,
        projection: Ok(SearchProjection {
            results: select_newest(verified_by_identity.into_values().collect()),
            verification,
            project_ms: total_ms,
        }),
        sdk_total_ms: total_ms,
    }
}

/// Cap verified candidates at the result limit and order them for display.
///
/// The cap must be applied in the order the candidate scan used -- the index's
/// `(timestamp, event_id)` key, descending -- because that is the only order in
/// which "newest" is knowable: re-ordering by the displayed (resolved) timestamp
/// first can drop a result the scan did see as newer. Callers deduplicate by
/// resolved identity before this point.
fn select_newest(mut candidates: Vec<VerifiedCandidate>) -> Vec<koushi_state::SearchResult> {
    candidates.sort_by(|left, right| {
        right
            .index_key
            .cmp(&left.index_key)
            .then_with(|| right.result.event_id.cmp(&left.result.event_id))
    });
    candidates.truncate(SEARCH_CANDIDATE_LIMIT);
    candidates.sort_by(|left, right| {
        right
            .result
            .timestamp_ms
            .cmp(&left.result.timestamp_ms)
            .then_with(|| right.index_key.cmp(&left.index_key))
    });
    candidates
        .into_iter()
        .map(|candidate| candidate.result)
        .collect()
}

/// Verify one query variant, paging the index until enough candidates match or
/// the scan budget is spent.
///
/// Verification filters candidates, so a single page can under-report when most
/// of it fails to match; refilling keeps the answer complete while the candidate
/// scan stays bounded and no offset is ever used.
async fn verify_literal_candidates(
    session: &Arc<MatrixClientSession>,
    query: &str,
    sdk_scope: &koushi_sdk::MatrixSearchScope,
    room_filter: &SearchRoomFilter,
    settings: &SearchCrawlerSettings,
) -> Result<IndexCandidateVerification, SearchFailureKind> {
    let mut pager =
        koushi_sdk::MatrixLiteralSearchPager::new(session, query, sdk_scope, SEARCH_CANDIDATE_PAGE);
    let mut verification = IndexCandidateVerification::default();
    let mut seen_identities: HashSet<(String, String)> = HashSet::new();

    while verification.results.len() < SEARCH_CANDIDATE_LIMIT
        && verification.in_scope < SEARCH_CANDIDATE_SCAN_BUDGET
    {
        let page = pager
            .next_page(session, SEARCH_CANDIDATE_PAGE)
            .await
            .map_err(|error| classify_matrix_search_error(&error))?;
        if page.is_empty() {
            break;
        }

        for candidate in page {
            if !room_filter.contains(&candidate.room_id) {
                continue;
            }
            verification.in_scope += 1;
            verification.rooms.insert(candidate.room_id.clone());
            // A missing or redacted cached event simply drops out of the page.
            let Some(resolved) = koushi_sdk::resolve_cached_message(
                session,
                &candidate.room_id,
                &candidate.event_id,
            )
            .await
            .map_err(|error| classify_matrix_search_error(&error))?
            else {
                continue;
            };
            verification.resolved += 1;

            // The index may answer with an edit event id; the resolved reader
            // reports the original identity plus current content. The content
            // policy is applied here: the index also gets events from sync, so
            // this is the only place an opted-out caption or filename can be
            // kept out of results.
            let Some((body, attachment_filename)) = visible_content(
                settings,
                resolved.body.as_deref(),
                resolved.attachment_filename.as_deref(),
            ) else {
                continue;
            };
            let body = search_preview_body(body, resolved.formatted_body.as_deref());
            let event = SearchableEvent {
                room_id: candidate.room_id.clone(),
                event_id: resolved.event_id.clone(),
                sender: resolved.sender.clone(),
                timestamp_ms: resolved.timestamp_ms.unwrap_or(0),
                body: body.map(SensitiveString::new),
                attachment_filename: attachment_filename.map(SensitiveString::new),
                attachment: None,
            };
            let resolved_candidate = SearchCandidate {
                room_id: candidate.room_id.clone(),
                event_id: resolved.event_id,
                score_millis: 0,
            };
            if let Some(result) = verify_search_candidate(
                &resolved_candidate,
                &event,
                query,
                resolved.formatted_body.as_deref(),
            ) {
                // An edit event id and its root can both come back from the
                // index. Deduplicate by the resolved identity before the result
                // counts toward the quota, so a duplicate cannot consume a slot
                // that a distinct message needs.
                if !seen_identities.insert((
                    candidate.room_id.clone(),
                    resolved_candidate.event_id.clone(),
                )) {
                    continue;
                }
                verification.verified += 1;
                verification.results.push(VerifiedCandidate {
                    index_key: IndexOrderKey {
                        timestamp_millis: candidate.timestamp_millis,
                        event_id: candidate.event_id,
                    },
                    result,
                });
            }
        }
    }

    Ok(verification)
}

fn verify_search_candidate(
    candidate: &SearchCandidate,
    event: &SearchableEvent,
    query: &str,
    formatted_body: Option<&str>,
) -> Option<koushi_state::SearchResult> {
    let mut result = koushi_search::verify_candidate(candidate, event, query)?;
    if result.match_field == koushi_state::SearchMatchField::MessageBody {
        result.snippet_formulas =
            crate::timeline::preview_formulas(&result.snippet, formatted_body);
    }
    Some(result)
}

fn search_preview_body(body: Option<String>, formatted_body: Option<&str>) -> Option<String> {
    body.map(|body| crate::timeline::spoiler_masked_preview(&body, formatted_body).unwrap_or(body))
}

/// Whether a settings change alters what the verifier may match.
///
/// A crawler speed change is not a content-policy change and must not invalidate
/// an in-flight query.
fn content_policy_changed(previous: &SearchCrawlerSettings, next: &SearchCrawlerSettings) -> bool {
    previous.include_media_captions != next.include_media_captions
        || previous.include_filenames != next.include_filenames
}

/// Content settings that expose nothing until the account's own arrive.
///
/// Media captions and filenames are opt-in content for search; before the first
/// `RoomsAvailable` notification carries the account's settings, a query must
/// miss them rather than reveal them.
fn restricted_crawler_settings() -> SearchCrawlerSettings {
    SearchCrawlerSettings {
        include_media_captions: false,
        include_filenames: false,
        ..SearchCrawlerSettings::default()
    }
}

/// Project a cache-resolved message onto the content the search policy allows.
///
/// `attachment_filename.is_some()` marks a media message: the SDK resolver fills
/// it for image/video/audio/file and never for text-like messages
/// (`resolved_text` in the fork's `search_index`). This mirrors the crawler's
/// own projection (`search_crawler_project_message_content`) so a query can
/// never match text the account opted out of indexing. Returns `None` when the
/// policy leaves nothing to match.
fn visible_content(
    settings: &SearchCrawlerSettings,
    body: Option<&str>,
    attachment_filename: Option<&str>,
) -> Option<(Option<String>, Option<String>)> {
    let Some(filename) = attachment_filename else {
        // A text-like message keeps its body; the policy governs media only.
        return body.map(|body| (Some(body.to_owned()), None));
    };
    let caption = settings
        .include_media_captions
        .then(|| body.map(str::to_owned))
        .flatten();
    let filename = settings.include_filenames.then(|| filename.to_owned());
    (caption.is_some() || filename.is_some()).then_some((caption, filename))
}

fn classify_matrix_search_error(error: &koushi_sdk::MatrixSearchError) -> SearchFailureKind {
    match error {
        koushi_sdk::MatrixSearchError::IndexUnavailable => SearchFailureKind::IndexUnavailable,
        koushi_sdk::MatrixSearchError::Query => SearchFailureKind::Query,
        // Only index writes are refused by the indexing policy, never a query.
        koushi_sdk::MatrixSearchError::Internal
        | koushi_sdk::MatrixSearchError::IndexingDisabled => SearchFailureKind::Internal,
    }
}

// ---------------------------------------------------------------------------
// Unit tests (network-free)
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests;
