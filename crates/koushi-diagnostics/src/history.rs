//! Bounded per-origin history/sync instrumentation (#2724).
//!
//! Every source names one closed [`HistoryOrigin`] and adds only fixed
//! [`HistoryMetric`] counters. The ledger is a fixed matrix: no room/event
//! identifiers, paths, queries, fingerprints or message content can enter it,
//! and aggregation cannot grow with history size or session traffic.
//!
//! The export appends one summary record per non-empty origin through the
//! existing diagnostic snapshot. It never records one event per read or item.

use std::sync::{Mutex, OnceLock};

use crate::{
    DiagnosticEvent, DiagnosticField, DiagnosticLevel, DiagnosticRecord, lock_best_effort,
};

/// Closed source classification for shared history and indexing work.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum HistoryOrigin {
    Pagination,
    GapRepair,
    Hydration,
    Sync,
    Crawler,
    LiveIndexing,
    Maintenance,
    Receipts,
    LateDecryption,
}

impl HistoryOrigin {
    pub const ALL: [Self; 9] = [
        Self::Pagination,
        Self::GapRepair,
        Self::Hydration,
        Self::Sync,
        Self::Crawler,
        Self::LiveIndexing,
        Self::Maintenance,
        Self::Receipts,
        Self::LateDecryption,
    ];

    pub const fn index(self) -> usize {
        match self {
            Self::Pagination => 0,
            Self::GapRepair => 1,
            Self::Hydration => 2,
            Self::Sync => 3,
            Self::Crawler => 4,
            Self::LiveIndexing => 5,
            Self::Maintenance => 6,
            Self::Receipts => 7,
            Self::LateDecryption => 8,
        }
    }

    pub const fn token(self) -> &'static str {
        match self {
            Self::Pagination => "pagination",
            Self::GapRepair => "gap_repair",
            Self::Hydration => "hydration",
            Self::Sync => "sync",
            Self::Crawler => "crawler",
            Self::LiveIndexing => "live_indexing",
            Self::Maintenance => "maintenance",
            Self::Receipts => "receipts",
            Self::LateDecryption => "late_decryption",
        }
    }
}

/// Closed aggregate metric names. Values are counts, bytes or microseconds.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum HistoryMetric {
    SqliteRows,
    SqliteBytes,
    DecodedBodies,
    DecodedBytes,
    StatementWork,
    MetadataRows,
    ChainHops,
    LockWaitMicros,
    ElapsedMicros,
    CrawlerAttempts,
    CrawlerCommits,
    CrawlerRetries,
    CrawlerCursorInvalidations,
    CrawlerTailAdvanced,
    CrawlerResumeUnvalidatedResets,
    CrawlerEmptyPageFailures,
    CrawlerRepeatedCursorReads,
    LateDecryptionSdkIndexEvents,
    LateDecryptionCrawlerReopens,
    LateDecryptionTimelineReplacements,
    LateDecryptionRetryRequests,
    WriterCommitBatches,
    WriterCommitEvents,
    WriterCommitBytes,
    WriterCommitElapsedMicros,
    WriterCommitCpuMicros,
    WriterCommitWaitMicros,
    WriterMergeCalls,
    WriterMergeBytes,
    WriterMergeElapsedMicros,
    WriterMergeCpuMicros,
    WriterMergeWaitMicros,
    EventCacheRows,
    EventCacheBytes,
    ReceiptSnapshots,
    ReceiptResidentVisits,
    CrawlerFailureSdk,
    CrawlerFailureIndexUnavailable,
    CrawlerFailureLookupRoomCacheStore,
    CrawlerFailureLookupMembershipHeld,
    CrawlerFailureUnindexedRefresh,
    CrawlerFailureCommitIoOpenDir,
    CrawlerFailureCommitTantivyWriteSchema,
    CrawlerFailureCommitQueryEmpty,
    CrawlerFailureCommitUnsupportedRedactedPrep,
    CrawlerRetriesSuppressed,
}

impl HistoryMetric {
    pub const ALL: [Self; 46] = [
        Self::SqliteRows,
        Self::SqliteBytes,
        Self::DecodedBodies,
        Self::DecodedBytes,
        Self::StatementWork,
        Self::MetadataRows,
        Self::ChainHops,
        Self::LockWaitMicros,
        Self::ElapsedMicros,
        Self::CrawlerAttempts,
        Self::CrawlerCommits,
        Self::CrawlerRetries,
        Self::CrawlerCursorInvalidations,
        Self::CrawlerTailAdvanced,
        Self::CrawlerResumeUnvalidatedResets,
        Self::CrawlerEmptyPageFailures,
        Self::CrawlerRepeatedCursorReads,
        Self::LateDecryptionSdkIndexEvents,
        Self::LateDecryptionCrawlerReopens,
        Self::LateDecryptionTimelineReplacements,
        Self::LateDecryptionRetryRequests,
        Self::WriterCommitBatches,
        Self::WriterCommitEvents,
        Self::WriterCommitBytes,
        Self::WriterCommitElapsedMicros,
        Self::WriterCommitCpuMicros,
        Self::WriterCommitWaitMicros,
        Self::WriterMergeCalls,
        Self::WriterMergeBytes,
        Self::WriterMergeElapsedMicros,
        Self::WriterMergeCpuMicros,
        Self::WriterMergeWaitMicros,
        Self::EventCacheRows,
        Self::EventCacheBytes,
        Self::ReceiptSnapshots,
        Self::ReceiptResidentVisits,
        Self::CrawlerFailureSdk,
        Self::CrawlerFailureIndexUnavailable,
        Self::CrawlerFailureLookupRoomCacheStore,
        Self::CrawlerFailureLookupMembershipHeld,
        Self::CrawlerFailureUnindexedRefresh,
        Self::CrawlerFailureCommitIoOpenDir,
        Self::CrawlerFailureCommitTantivyWriteSchema,
        Self::CrawlerFailureCommitQueryEmpty,
        Self::CrawlerFailureCommitUnsupportedRedactedPrep,
        Self::CrawlerRetriesSuppressed,
    ];

    pub const COUNT: usize = Self::ALL.len();

    pub const fn index(self) -> usize {
        match self {
            Self::SqliteRows => 0,
            Self::SqliteBytes => 1,
            Self::DecodedBodies => 2,
            Self::DecodedBytes => 3,
            Self::StatementWork => 4,
            Self::MetadataRows => 5,
            Self::ChainHops => 6,
            Self::LockWaitMicros => 7,
            Self::ElapsedMicros => 8,
            Self::CrawlerAttempts => 9,
            Self::CrawlerCommits => 10,
            Self::CrawlerRetries => 11,
            Self::CrawlerCursorInvalidations => 12,
            Self::CrawlerTailAdvanced => 13,
            Self::CrawlerResumeUnvalidatedResets => 14,
            Self::CrawlerEmptyPageFailures => 15,
            Self::CrawlerRepeatedCursorReads => 16,
            Self::LateDecryptionSdkIndexEvents => 17,
            Self::LateDecryptionCrawlerReopens => 18,
            Self::LateDecryptionTimelineReplacements => 19,
            Self::LateDecryptionRetryRequests => 20,
            Self::WriterCommitBatches => 21,
            Self::WriterCommitEvents => 22,
            Self::WriterCommitBytes => 23,
            Self::WriterCommitElapsedMicros => 24,
            Self::WriterCommitCpuMicros => 25,
            Self::WriterCommitWaitMicros => 26,
            Self::WriterMergeCalls => 27,
            Self::WriterMergeBytes => 28,
            Self::WriterMergeElapsedMicros => 29,
            Self::WriterMergeCpuMicros => 30,
            Self::WriterMergeWaitMicros => 31,
            Self::EventCacheRows => 32,
            Self::EventCacheBytes => 33,
            Self::ReceiptSnapshots => 34,
            Self::ReceiptResidentVisits => 35,
            Self::CrawlerFailureSdk => 36,
            Self::CrawlerFailureIndexUnavailable => 37,
            Self::CrawlerFailureLookupRoomCacheStore => 38,
            Self::CrawlerFailureLookupMembershipHeld => 39,
            Self::CrawlerFailureUnindexedRefresh => 40,
            Self::CrawlerFailureCommitIoOpenDir => 41,
            Self::CrawlerFailureCommitTantivyWriteSchema => 42,
            Self::CrawlerFailureCommitQueryEmpty => 43,
            Self::CrawlerFailureCommitUnsupportedRedactedPrep => 44,
            Self::CrawlerRetriesSuppressed => 45,
        }
    }

    pub const fn token(self) -> &'static str {
        match self {
            Self::SqliteRows => "sqlite_rows",
            Self::SqliteBytes => "sqlite_bytes",
            Self::DecodedBodies => "decoded_bodies",
            Self::DecodedBytes => "decoded_bytes",
            Self::StatementWork => "statement_work",
            Self::MetadataRows => "metadata_rows",
            Self::ChainHops => "chain_hops",
            Self::LockWaitMicros => "lock_wait_us",
            Self::ElapsedMicros => "elapsed_us",
            Self::CrawlerAttempts => "crawler_attempts",
            Self::CrawlerCommits => "crawler_commits",
            Self::CrawlerRetries => "crawler_retries",
            Self::CrawlerCursorInvalidations => "crawler_cursor_invalidations",
            Self::CrawlerTailAdvanced => "crawler_tail_advanced",
            Self::CrawlerResumeUnvalidatedResets => "crawler_resume_unvalidated_resets",
            Self::CrawlerEmptyPageFailures => "crawler_empty_page_failures",
            Self::CrawlerRepeatedCursorReads => "crawler_repeated_cursor_reads",
            Self::LateDecryptionSdkIndexEvents => "late_decryption_sdk_index_events",
            Self::LateDecryptionCrawlerReopens => "late_decryption_crawler_reopens",
            Self::LateDecryptionTimelineReplacements => "late_decryption_timeline_replacements",
            Self::LateDecryptionRetryRequests => "late_decryption_retry_requests",
            Self::WriterCommitBatches => "writer_commit_batches",
            Self::WriterCommitEvents => "writer_commit_events",
            Self::WriterCommitBytes => "writer_commit_bytes",
            Self::WriterCommitElapsedMicros => "writer_commit_elapsed_us",
            Self::WriterCommitCpuMicros => "writer_commit_cpu_us",
            Self::WriterCommitWaitMicros => "writer_commit_wait_us",
            Self::WriterMergeCalls => "writer_merge_calls",
            Self::WriterMergeBytes => "writer_merge_bytes",
            Self::WriterMergeElapsedMicros => "writer_merge_elapsed_us",
            Self::WriterMergeCpuMicros => "writer_merge_cpu_us",
            Self::WriterMergeWaitMicros => "writer_merge_wait_us",
            Self::EventCacheRows => "event_cache_rows",
            Self::EventCacheBytes => "event_cache_bytes",
            Self::ReceiptSnapshots => "receipt_snapshots",
            Self::ReceiptResidentVisits => "receipt_resident_visits",
            Self::CrawlerFailureSdk => "crawler_failure_sdk",
            Self::CrawlerFailureIndexUnavailable => "crawler_failure_index_unavailable",
            Self::CrawlerFailureLookupRoomCacheStore => "crawler_failure_lookup_room_cache_store",
            Self::CrawlerFailureLookupMembershipHeld => "crawler_failure_lookup_membership_held",
            Self::CrawlerFailureUnindexedRefresh => "crawler_failure_unindexed_refresh",
            Self::CrawlerFailureCommitIoOpenDir => "crawler_failure_commit_io_open_dir",
            Self::CrawlerFailureCommitTantivyWriteSchema => {
                "crawler_failure_commit_tantivy_write_schema"
            }
            Self::CrawlerFailureCommitQueryEmpty => "crawler_failure_commit_query_empty",
            Self::CrawlerFailureCommitUnsupportedRedactedPrep => {
                "crawler_failure_commit_unsupported_redacted_prep"
            }
            Self::CrawlerRetriesSuppressed => "crawler_retries_suppressed",
        }
    }
}

/// One persisted/decoded read sample attributed to an origin.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct HistoryWorkSample {
    pub sqlite_rows: u64,
    pub sqlite_bytes: u64,
    pub decoded_bodies: u64,
    pub decoded_bytes: u64,
    pub statement_work: u64,
    pub metadata_rows: u64,
    pub chain_hops: u64,
    pub lock_wait_micros: u64,
    pub elapsed_micros: u64,
}

/// Fixed-size aggregate ledger: one cell per (origin, metric).
pub struct HistoryCounterLedger {
    values: Mutex<[[u64; HistoryMetric::COUNT]; HistoryOrigin::ALL.len()]>,
}

impl Default for HistoryCounterLedger {
    fn default() -> Self {
        Self {
            values: Mutex::new([[0; HistoryMetric::COUNT]; HistoryOrigin::ALL.len()]),
        }
    }
}

impl HistoryCounterLedger {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add(&self, origin: HistoryOrigin, metric: HistoryMetric, value: u64) {
        if value == 0 {
            return;
        }
        let mut values = lock_best_effort(&self.values);
        let cell = &mut values[origin.index()][metric.index()];
        *cell = cell.saturating_add(value);
    }

    pub fn increment(&self, origin: HistoryOrigin, metric: HistoryMetric) {
        self.add(origin, metric, 1);
    }

    pub fn record_work(&self, origin: HistoryOrigin, sample: HistoryWorkSample) {
        let mut values = lock_best_effort(&self.values);
        let row = &mut values[origin.index()];
        let mut add = |metric: HistoryMetric, value: u64| {
            if value == 0 {
                return;
            }
            let cell = &mut row[metric.index()];
            *cell = cell.saturating_add(value);
        };
        add(HistoryMetric::SqliteRows, sample.sqlite_rows);
        add(HistoryMetric::SqliteBytes, sample.sqlite_bytes);
        add(HistoryMetric::DecodedBodies, sample.decoded_bodies);
        add(HistoryMetric::DecodedBytes, sample.decoded_bytes);
        add(HistoryMetric::StatementWork, sample.statement_work);
        add(HistoryMetric::MetadataRows, sample.metadata_rows);
        add(HistoryMetric::ChainHops, sample.chain_hops);
        add(HistoryMetric::LockWaitMicros, sample.lock_wait_micros);
        add(HistoryMetric::ElapsedMicros, sample.elapsed_micros);
    }

    pub fn value(&self, origin: HistoryOrigin, metric: HistoryMetric) -> u64 {
        lock_best_effort(&self.values)[origin.index()][metric.index()]
    }

    pub fn snapshot(&self) -> Vec<(HistoryOrigin, Vec<(HistoryMetric, u64)>)> {
        let values = lock_best_effort(&self.values);
        HistoryOrigin::ALL
            .into_iter()
            .filter_map(|origin| {
                let metrics = HistoryMetric::ALL
                    .into_iter()
                    .filter_map(|metric| {
                        let value = values[origin.index()][metric.index()];
                        (value > 0).then_some((metric, value))
                    })
                    .collect::<Vec<_>>();
                (!metrics.is_empty()).then_some((origin, metrics))
            })
            .collect()
    }

    pub fn reset(&self) {
        *lock_best_effort(&self.values) = [[0; HistoryMetric::COUNT]; HistoryOrigin::ALL.len()];
    }
}

/// Process CPU time in nanoseconds on Linux, zero where unavailable.
///
/// Used only to separate writer commit/merge CPU from wall time in aggregate
/// diagnostics; no process or file identifier is retained or exported.
pub fn process_cpu_nanos() -> u64 {
    #[cfg(target_os = "linux")]
    {
        let Ok(stat) = std::fs::read_to_string("/proc/self/stat") else {
            return 0;
        };
        let Some((_, rest)) = stat.rsplit_once(')') else {
            return 0;
        };
        let fields = rest.split_whitespace().collect::<Vec<_>>();
        let utime = fields
            .get(11)
            .and_then(|value| value.parse::<u64>().ok())
            .unwrap_or(0);
        let stime = fields
            .get(12)
            .and_then(|value| value.parse::<u64>().ok())
            .unwrap_or(0);
        utime.saturating_add(stime).saturating_mul(10_000_000)
    }
    #[cfg(not(target_os = "linux"))]
    {
        0
    }
}

static GLOBAL_HISTORY_LEDGER: OnceLock<HistoryCounterLedger> = OnceLock::new();

fn global_history_ledger() -> &'static HistoryCounterLedger {
    GLOBAL_HISTORY_LEDGER.get_or_init(HistoryCounterLedger::new)
}

pub fn record_history_metric(origin: HistoryOrigin, metric: HistoryMetric, value: u64) {
    global_history_ledger().add(origin, metric, value);
}

pub fn increment_history_metric(origin: HistoryOrigin, metric: HistoryMetric) {
    global_history_ledger().increment(origin, metric);
}

pub fn record_history_work(origin: HistoryOrigin, sample: HistoryWorkSample) {
    global_history_ledger().record_work(origin, sample);
}

pub fn history_metric_value(origin: HistoryOrigin, metric: HistoryMetric) -> u64 {
    global_history_ledger().value(origin, metric)
}

pub fn reset_history_metrics() {
    global_history_ledger().reset();
}

pub(crate) fn history_counter_records(timestamp_ms: u64) -> Vec<DiagnosticRecord> {
    global_history_ledger()
        .snapshot()
        .into_iter()
        .map(|(origin, metrics)| {
            let mut event =
                DiagnosticEvent::new(DiagnosticLevel::Info, "core.history_origin", "summary")
                    .field(DiagnosticField::token("origin", origin.token()));
            for (metric, value) in metrics {
                event = event.field(DiagnosticField::count(metric.token(), value));
            }
            DiagnosticRecord {
                timestamp_ms,
                event,
            }
        })
        .collect()
}
