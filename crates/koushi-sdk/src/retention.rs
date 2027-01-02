//! Content-free, on-demand retention diagnostics for the #1344 memory audit.
//!
//! Reads the SDK's owner-side counters (`SearchIndex::diagnostics`, the event
//! cache's in-memory memory snapshot, and the event cache store's aggregate
//! persisted body-read counters under the store lock) at the moment they are
//! requested. Observation only: nothing here evicts, reloads, shrinks, or
//! bounds anything.

use crate::MatrixClientSession;

/// Snapshot of one client's search index retention state.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct MatrixSearchIndexDiagnostics {
    /// Joined rooms with a `RoomIndex`.
    pub rooms_total: u64,
    /// Lifetime `open_read`/`atomic_read` round trips since the index opened.
    pub opened_files_total: u64,
    /// Lifetime decrypted plaintext bytes read.
    pub decrypted_bytes_total: u64,
    /// Decrypted plaintext bytes currently referenced by readers.
    pub live_decrypted_len_bytes: u64,
    /// Allocation capacity currently referenced by readers.
    pub live_decrypted_capacity_bytes: u64,
}

/// Snapshot of the event cache's resident room-timeline linked chunks.
///
/// Scope is room-timeline linked chunks only: thread, pinned-events and
/// event-focused caches are separate owners and are not counted. Event counts
/// are resident item lengths, not deduplicated event counts.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct MatrixEventCacheDiagnostics {
    /// Rooms with a resident room-timeline linked chunk.
    pub rooms: u64,
    /// Resident chunk nodes across those rooms.
    pub chunks: u64,
    /// Resident gap chunks.
    pub gap_chunks: u64,
    /// Resident events across those rooms' items chunks.
    pub events: u64,
    /// Rooms with a resident linked chunk and zero active subscribers.
    pub zero_subscriber_rooms: u64,
    /// Of those, rooms that also hold resident events.
    pub zero_subscriber_rooms_with_events: u64,
    /// #2614: rooms whose resident history is an empty unloaded sentinel (counted in `rooms`, never in `events`).
    pub unloaded_rooms: u64,
    /// #2614: rooms the app-wide room-history budget retains.
    pub retained_rooms: u64,
    /// #2614: rooms not retained by the budget that still hold resident events.
    pub unretained_rooms_with_events: u64,
    /// #2614: of those, rooms with no subscriber (payload that should have been unloaded once work settled).
    pub unretained_idle_rooms_with_events: u64,
    /// #2614: resident events held by rooms not retained by the budget.
    pub unretained_events: u64,
    /// #2614: rooms whose resident history a background network crawl pins
    /// (excluded from the unretained counts while pinned).
    pub pinned_rooms: u64,
    /// #2614: resident events held by pinned rooms.
    pub pinned_events: u64,
    /// #2614: lifetime count of history unloads.
    pub history_unloads: u64,
    /// #2614: lifetime count of rehydrations from the store after an unload.
    pub history_rehydrations: u64,
    /// Persisted event-chunk body opens (full or bounded).
    pub chunk_body_opens: u64,
    /// Persisted event-chunk body opens bounded to positions older than an anchor.
    pub bounded_chunk_body_opens: u64,
    /// Persisted event bodies decoded.
    pub body_rows_decoded: u64,
    /// Persisted event bodies decoded by bounded opens.
    pub bounded_body_rows_decoded: u64,
    /// Encoded event-body bytes read from storage before decoding.
    pub body_bytes_decoded: u64,
    /// CPU nanoseconds spent in persisted body reads (Linux worker threads).
    pub body_read_cpu_nanos: u64,
}

/// Aggregate counters for the local search-indexing policy (#2780).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct MatrixSearchIndexingPolicyDiagnostics {
    pub excluded_rooms: u64,
    pub rejected_crawl_pages: u64,
    pub skipped_live_batches: u64,
    pub skipped_live_events: u64,
}

/// Combined retention snapshot for one client.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct MatrixRetentionDiagnostics {
    pub search: MatrixSearchIndexDiagnostics,
    pub event_cache: MatrixEventCacheDiagnostics,
    pub search_indexing: MatrixSearchIndexingPolicyDiagnostics,
}

/// What paginations did to the history of each room since the client started
/// (#2900). Reads memory only, and names rooms: map them before reporting.
pub fn room_history_activity(
    session: &MatrixClientSession,
) -> matrix_sdk::event_cache::HistoryActivity {
    session
        .client()
        .event_cache()
        .map(|event_cache| event_cache.history_activity())
        .unwrap_or_default()
}

/// Sample the client's retention counters now.
///
/// Requires the cache availability check performed during session admission.
/// The SDK reads are in-memory counters and snapshots; an account without a
/// search session reports zero search counters rather than an error.
pub async fn retention_diagnostics(session: &MatrixClientSession) -> MatrixRetentionDiagnostics {
    let search = session.client().search_index().diagnostics().await;
    let event_cache = session
        .client()
        .event_cache()
        .expect("Koushi clients enable the event cache")
        .memory_diagnostics()
        .await;
    let indexing = session.search_indexing_policy_diagnostics();
    let persisted_reads = crate::persisted_event_read_diagnostics(session)
        .await
        .unwrap_or_default();
    MatrixRetentionDiagnostics {
        search_indexing: indexing,
        search: MatrixSearchIndexDiagnostics {
            rooms_total: search.rooms_total,
            opened_files_total: search.opened_files_total,
            decrypted_bytes_total: search.decrypted_bytes_total,
            live_decrypted_len_bytes: search.live_decrypted_len_bytes,
            live_decrypted_capacity_bytes: search.live_decrypted_capacity_bytes,
        },
        event_cache: MatrixEventCacheDiagnostics {
            rooms: event_cache.rooms,
            chunks: event_cache.chunks,
            gap_chunks: event_cache.gap_chunks,
            events: event_cache.events,
            zero_subscriber_rooms: event_cache.zero_subscriber_rooms,
            zero_subscriber_rooms_with_events: event_cache.zero_subscriber_rooms_with_events,
            unloaded_rooms: event_cache.unloaded_rooms,
            retained_rooms: event_cache.retained_rooms,
            unretained_rooms_with_events: event_cache.unretained_rooms_with_events,
            unretained_idle_rooms_with_events: event_cache.unretained_idle_rooms_with_events,
            unretained_events: event_cache.unretained_events,
            pinned_rooms: event_cache.pinned_rooms,
            pinned_events: event_cache.pinned_events,
            history_unloads: event_cache.history_unloads,
            history_rehydrations: event_cache.history_rehydrations,
            chunk_body_opens: persisted_reads.chunk_body_opens,
            bounded_chunk_body_opens: persisted_reads.bounded_chunk_body_opens,
            body_rows_decoded: persisted_reads.body_rows_decoded,
            bounded_body_rows_decoded: persisted_reads.bounded_body_rows_decoded,
            body_bytes_decoded: persisted_reads.body_bytes_decoded,
            body_read_cpu_nanos: persisted_reads.body_read_cpu_nanos,
        },
    }
}
