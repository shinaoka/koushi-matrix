//! The diagnostics report a person attaches to a bug report.
//!
//! Private data stays out by construction: records hold fixed tokens, counts
//! and ordinals only, and the state summary prints variant names and counts,
//! never a value that came from a homeserver.

use koushi_diagnostics::{
    DiagnosticEvent, DiagnosticField, DiagnosticLevel, DiagnosticSnapshot, format_event,
};
use koushi_state::{AppState, SearchCrawlerRoomState, ThreadPaneState, ThreadsListState};

use crate::{SlidingSyncDiagnosticsSnapshot, account_runtime_manager::AccountRuntimeManager};

/// Counts of what the search index and the event cache hold per account tab.
pub fn record_search_retention_summaries(
    rows: &[(usize, Option<crate::search::AccountRetentionDiagnostics>)],
) {
    koushi_diagnostics::record(
        DiagnosticEvent::new(DiagnosticLevel::Info, "core.search_retention", "summary")
            .field(DiagnosticField::count("account_total", rows.len() as u64))
            .field(DiagnosticField::count(
                "account_available",
                rows.iter()
                    .filter(|(_, diagnostics)| diagnostics.is_some())
                    .count() as u64,
            )),
    );
    for (account_index, diagnostics) in rows {
        let Some(diagnostics) = diagnostics else {
            continue;
        };
        // Export-time sample; the record timestamp is the recording time, which
        // can lag an early account's sample behind later timeout-bound waits.
        koushi_diagnostics::record(
            DiagnosticEvent::new(DiagnosticLevel::Info, "core.search_retention", "summary")
                .field(DiagnosticField::count(
                    "account_index",
                    *account_index as u64,
                ))
                .field(DiagnosticField::token("status", "available"))
                .field(DiagnosticField::token(
                    "search_scope",
                    "decrypted_index_allocations",
                ))
                .field(DiagnosticField::count(
                    "search_rooms_total",
                    diagnostics.search.rooms_total,
                ))
                .field(DiagnosticField::count(
                    "search_opened_files_total",
                    diagnostics.search.opened_files_total,
                ))
                .field(DiagnosticField::count(
                    "search_decrypted_bytes_total",
                    diagnostics.search.decrypted_bytes_total,
                ))
                .field(DiagnosticField::count(
                    "search_live_decrypted_len_bytes",
                    diagnostics.search.live_decrypted_len_bytes,
                ))
                .field(DiagnosticField::count(
                    "search_live_decrypted_capacity_bytes",
                    diagnostics.search.live_decrypted_capacity_bytes,
                ))
                .field(DiagnosticField::token(
                    "event_cache_scope",
                    "room_timeline_linked_chunk_only",
                ))
                .field(DiagnosticField::count(
                    "event_cache_rooms",
                    diagnostics.event_cache.rooms,
                ))
                .field(DiagnosticField::count(
                    "event_cache_chunks",
                    diagnostics.event_cache.chunks,
                ))
                .field(DiagnosticField::count(
                    "event_cache_gap_chunks",
                    diagnostics.event_cache.gap_chunks,
                ))
                .field(DiagnosticField::count(
                    "event_cache_events",
                    diagnostics.event_cache.events,
                ))
                .field(DiagnosticField::count(
                    "event_cache_zero_subscriber_rooms",
                    diagnostics.event_cache.zero_subscriber_rooms,
                ))
                .field(DiagnosticField::count(
                    "event_cache_zero_subscriber_rooms_with_events",
                    diagnostics.event_cache.zero_subscriber_rooms_with_events,
                ))
                .field(DiagnosticField::count(
                    "event_cache_unloaded_rooms",
                    diagnostics.event_cache.unloaded_rooms,
                ))
                .field(DiagnosticField::count(
                    "event_cache_retained_rooms",
                    diagnostics.event_cache.retained_rooms,
                ))
                .field(DiagnosticField::count(
                    "event_cache_unretained_rooms_with_events",
                    diagnostics.event_cache.unretained_rooms_with_events,
                ))
                .field(DiagnosticField::count(
                    "event_cache_unretained_idle_rooms_with_events",
                    diagnostics.event_cache.unretained_idle_rooms_with_events,
                ))
                .field(DiagnosticField::count(
                    "event_cache_unretained_events",
                    diagnostics.event_cache.unretained_events,
                ))
                .field(DiagnosticField::count(
                    "event_cache_history_unloads",
                    diagnostics.event_cache.history_unloads,
                ))
                .field(DiagnosticField::count(
                    "event_cache_history_rehydrations",
                    diagnostics.event_cache.history_rehydrations,
                ))
                .field(DiagnosticField::count(
                    "event_cache_chunk_body_opens",
                    diagnostics.event_cache.chunk_body_opens,
                ))
                .field(DiagnosticField::count(
                    "event_cache_bounded_chunk_body_opens",
                    diagnostics.event_cache.bounded_chunk_body_opens,
                ))
                .field(DiagnosticField::count(
                    "event_cache_body_rows_decoded",
                    diagnostics.event_cache.body_rows_decoded,
                ))
                .field(DiagnosticField::count(
                    "event_cache_bounded_body_rows_decoded",
                    diagnostics.event_cache.bounded_body_rows_decoded,
                ))
                .field(DiagnosticField::count(
                    "event_cache_body_bytes_decoded",
                    diagnostics.event_cache.body_bytes_decoded,
                ))
                .field(DiagnosticField::count(
                    "event_cache_body_read_cpu_nanos",
                    diagnostics.event_cache.body_read_cpu_nanos,
                ))
                .field(DiagnosticField::count(
                    "search_indexing_excluded_rooms",
                    diagnostics.indexing_policy.excluded_rooms,
                ))
                .field(DiagnosticField::count(
                    "search_indexing_rejected_crawl_pages",
                    diagnostics.indexing_policy.rejected_crawl_pages,
                ))
                .field(DiagnosticField::count(
                    "search_indexing_skipped_live_batches",
                    diagnostics.indexing_policy.skipped_live_batches,
                ))
                .field(DiagnosticField::count(
                    "search_indexing_skipped_live_events",
                    diagnostics.indexing_policy.skipped_live_events,
                )),
        );
        record_history_activity(*account_index, &diagnostics.history);
    }
}

/// Rooms reported per account, so one export cannot flood the record ring.
const HISTORY_ROOM_ROWS_MAX: usize = 24;
/// Threads reported per account, over all its rooms.
const RECEIPT_THREAD_ROWS_MAX: usize = 24;

/// #2900: what the search catch-up and the visible timelines did to each room's
/// history since the account started. Rooms the catch-up had to retry most come
/// first; what is left out is counted.
fn record_history_activity(
    account_index: usize,
    history: &crate::search::HistoryActivityDiagnostics,
) {
    let count = DiagnosticField::count;
    let mut rooms = history.rooms.iter().collect::<Vec<_>>();
    rooms.sort_by_key(|room| {
        let crawler = room.crawler.unwrap_or_default();
        std::cmp::Reverse((
            crawler.retries().map(|(_, turns)| turns).sum::<u64>(),
            crawler.turns,
            room.thread_receipts.gaps_created,
            room.room.attempts + room.threads.attempts,
            room.thread_receipts.updates,
            room.room_alias,
        ))
    });
    koushi_diagnostics::record(
        DiagnosticEvent::new(DiagnosticLevel::Info, "core.history_catch_up", "summary")
            .field(count("account_index", account_index as u64))
            .field(count("rooms_total", rooms.len() as u64))
            .field(count(
                "rooms_reported",
                rooms.len().min(HISTORY_ROOM_ROWS_MAX) as u64,
            ))
            .field(count("rooms_dropped", history.dropped_rooms))
            .field(count(
                "receipt_threads_total",
                history.receipt_threads.len() as u64,
            ))
            .field(count(
                "receipt_threads_reported",
                history.receipt_threads.len().min(RECEIPT_THREAD_ROWS_MAX) as u64,
            )),
    );
    let row = |room: &crate::search::RoomHistoryDiagnostics, scope| {
        DiagnosticEvent::new(DiagnosticLevel::Info, "core.history_catch_up", "room")
            .field(count("account_index", account_index as u64))
            .field(DiagnosticField::ordinal_alias(
                "room_alias",
                "room",
                room.room_alias,
            ))
            .field(DiagnosticField::token("scope", scope))
    };
    for room in rooms.into_iter().take(HISTORY_ROOM_ROWS_MAX) {
        if let Some(crawler) = &room.crawler {
            let mut event = row(room, "search_crawler")
                .field(DiagnosticField::token("gap_state", crawler.gap.token()))
                .field(DiagnosticField::token("coverage", crawler.coverage.token()))
                .field(DiagnosticField::token(
                    "last_retry_reason",
                    crawler.last_retry.map_or("none", |reason| reason.token()),
                ))
                .field(count("turns", crawler.turns))
                .field(count("local_turns", crawler.local_turns))
                .field(count("local_pages", crawler.local_pages))
                .field(count("local_chunks", crawler.local_chunks))
                .field(count("local_events", crawler.local_events))
                .field(count("local_repeated_reads", crawler.local_repeated_reads))
                .field(count("local_cursor_moves", crawler.local_cursor_moves))
                .field(count(
                    "local_undecryptable_events",
                    crawler.undecryptable_events,
                ))
                .field(count("indexed_items", crawler.indexed_items))
                .field(count("adjacent_gaps", crawler.adjacent_gaps))
                .field(count("interrupted_requests", crawler.interrupted_requests));
            for (reason, turns) in crawler.retries() {
                event = event.field(count(reason.count_key(), turns));
            }
            koushi_diagnostics::record(pagination_fields(event, &crawler.server));
        }
        if room.room != Default::default() || room.sync_gaps > 0 {
            let event = row(room, "room_timeline")
                .field(count("sync_gaps", room.sync_gaps))
                .field(count(
                    "sync_gaps_without_events",
                    room.sync_gaps_without_events,
                ))
                .field(count("sync_adjacent_gaps", room.sync_adjacent_gaps))
                .field(count("adjacent_gaps", room.room.adjacent_gaps));
            koushi_diagnostics::record(pagination_fields(event, &room.room));
        }
        if room.threads != Default::default() || room.thread_receipts != Default::default() {
            let event = receipt_only_fields(row(room, "thread_timeline"), &room.thread_receipts)
                .field(count(
                    "receipt_only_updates_without_row",
                    room.receipt_updates_without_row,
                ));
            koushi_diagnostics::record(pagination_fields(event, &room.threads));
        }
    }
    let mut threads = history.receipt_threads.iter().collect::<Vec<_>>();
    threads.sort_by_key(|thread| {
        let counts = thread.counts;
        (
            std::cmp::Reverse((counts.gaps_created, counts.updates)),
            thread.room_alias,
            thread.thread,
        )
    });
    for thread in threads.into_iter().take(RECEIPT_THREAD_ROWS_MAX) {
        let event = DiagnosticEvent::new(
            DiagnosticLevel::Info,
            "core.history_catch_up",
            "thread_receipts",
        )
        .field(count("account_index", account_index as u64))
        .field(DiagnosticField::ordinal_alias(
            "room_alias",
            "room",
            thread.room_alias,
        ))
        .field(DiagnosticField::ordinal_alias(
            "thread_alias",
            "thread",
            thread.thread,
        ));
        koushi_diagnostics::record(receipt_only_fields(event, &thread.counts));
    }
}

/// Syncs that selected a thread for an own receipt only, while the room's
/// timeline had a token: how many, how many only refreshed the receipts, and
/// how many stored a gap in the thread.
fn receipt_only_fields(
    event: DiagnosticEvent,
    counts: &matrix_sdk::event_cache::ReceiptOnlyThreadCounts,
) -> DiagnosticEvent {
    event
        .field(DiagnosticField::count(
            "receipt_only_updates",
            counts.updates,
        ))
        .field(DiagnosticField::count(
            "receipt_only_refreshed",
            counts.refreshed,
        ))
        .field(DiagnosticField::count(
            "receipt_only_gaps_created",
            counts.gaps_created,
        ))
}

/// The counts every scope has. A request is one sent to the server; the chunks
/// are those read from the store into memory. `gap_unknown` counts answers whose
/// effect on a gap cannot be told.
fn pagination_fields(
    event: DiagnosticEvent,
    counts: &matrix_sdk::event_cache::HistoryPaginationCounts,
) -> DiagnosticEvent {
    let count = DiagnosticField::count;
    event
        .field(count("paginations", counts.attempts))
        .field(count("loaded_chunks", counts.stored_chunks))
        .field(count("loaded_events", counts.stored_events))
        .field(count("repeated_walks", counts.repeated_walks))
        .field(count("server_requests", counts.server_requests))
        .field(count("server_failures", counts.server_failures))
        .field(count("server_events", counts.server_events))
        .field(count("duplicate_events", counts.duplicate_events))
        .field(count("new_events", counts.new_events))
        .field(count("undecryptable_events", counts.undecryptable_events))
        .field(count("server_token_moved", counts.token_moved))
        .field(count("server_token_unmoved", counts.token_unmoved))
        .field(count("server_token_ended", counts.token_ended))
        .field(count("gap_unchanged", counts.gap_unchanged))
        .field(count("gap_advanced", counts.gap_advanced))
        .field(count("gap_closed", counts.gap_closed))
        .field(count("gap_invalidated", counts.gap_invalidated))
        .field(count("gap_unknown", counts.gap_unknown))
}

/// #1394: export the resident timeline set of every live account tab. Counts
/// only; the same per-account rows as the search-retention sample, so the
/// resident Room/actor set can be read from one export instead of inferred
/// from allocator samples.
pub fn record_timeline_residency_summaries(
    rows: &[(usize, Option<crate::timeline::TimelineResidencyDiagnostics>)],
) {
    koushi_diagnostics::record(
        DiagnosticEvent::new(DiagnosticLevel::Info, "core.timeline_residency", "summary")
            .field(DiagnosticField::count("account_total", rows.len() as u64))
            .field(DiagnosticField::count(
                "account_available",
                rows.iter()
                    .filter(|(_, diagnostics)| diagnostics.is_some())
                    .count() as u64,
            )),
    );
    for (account_index, diagnostics) in rows {
        let Some(diagnostics) = diagnostics else {
            continue;
        };
        koushi_diagnostics::record(
            DiagnosticEvent::new(DiagnosticLevel::Info, "core.timeline_residency", "summary")
                .field(DiagnosticField::count(
                    "account_index",
                    *account_index as u64,
                ))
                .field(DiagnosticField::token("status", "available"))
                .field(DiagnosticField::count(
                    "session_resident_rooms",
                    diagnostics.session_resident_rooms,
                ))
                .field(DiagnosticField::count(
                    "actual_room_subscriptions",
                    diagnostics.actual_room_subscriptions,
                ))
                .field(DiagnosticField::count(
                    "resident_actors",
                    diagnostics.resident_actors,
                ))
                .field(DiagnosticField::count(
                    "resident_room_actors",
                    diagnostics.resident_room_actors,
                ))
                .field(DiagnosticField::count(
                    "resident_thread_actors",
                    diagnostics.resident_thread_actors,
                ))
                .field(DiagnosticField::count(
                    "resident_focused_actors",
                    diagnostics.resident_focused_actors,
                ))
                .field(DiagnosticField::count(
                    "resident_event_items",
                    diagnostics.resident_event_items,
                ))
                .field(DiagnosticField::count(
                    "deepest_actor_event_items",
                    diagnostics.deepest_actor_event_items,
                ))
                .field(DiagnosticField::count(
                    "resident_item_struct_bytes",
                    diagnostics.resident_item_struct_bytes,
                ))
                .field(DiagnosticField::count(
                    "resident_item_text_bytes",
                    diagnostics.resident_item_text_bytes,
                )),
        );
        record_room_payloads(*account_index, &diagnostics.room_payloads);
    }
}

/// Rooms reported per account, so one export cannot flood the record ring.
const ROOM_PAYLOAD_ROWS_MAX: usize = 8;

/// #2701: what the deepest resident rooms hold in each payload layer. A room is
/// named by its rank in this one sample only; ranks do not match between
/// samples. A layer that could not be read is left out, not reported as zero.
fn record_room_payloads(account_index: usize, rooms: &[crate::timeline::RoomPayloadDiagnostics]) {
    let mut rooms = rooms.iter().collect::<Vec<_>>();
    rooms.sort_by_key(|room| {
        std::cmp::Reverse(
            room.cached_chunks
                .map_or(0, |cached| cached.payload.events)
                .max(room.sdk_timeline.map_or(0, |timeline| timeline.events))
                .max(room.core_projection.events),
        )
    });
    for (rank, room) in rooms.iter().take(ROOM_PAYLOAD_ROWS_MAX).enumerate() {
        let count = DiagnosticField::count;
        let mut event =
            DiagnosticEvent::new(DiagnosticLevel::Info, "core.timeline_payload", "room")
                .field(count("account_index", account_index as u64))
                .field(count("depth_rank", rank as u64))
                .field(count("rooms_total", rooms.len() as u64));
        if let Some(cached) = room.cached_chunks {
            event = event
                .field(count("cached_chunks", cached.chunks))
                .field(count("cached_events", cached.payload.events))
                .field(count("cached_json_bytes", cached.payload.json_bytes));
        }
        if let Some(timeline) = room.sdk_timeline {
            event = event
                .field(count("sdk_timeline_events", timeline.events))
                .field(count("sdk_timeline_json_bytes", timeline.json_bytes));
        }
        koushi_diagnostics::record(
            event
                .field(count("core_events", room.core_projection.events))
                .field(count(
                    "core_struct_bytes",
                    room.core_projection.struct_bytes,
                ))
                .field(count("core_text_bytes", room.core_projection.text_bytes)),
        );
    }
}

/// How full the event buses are, and how far behind a cached reader is.
pub fn record_event_queue_summaries(
    queues: &[(usize, crate::runtime::EventQueueDiagnostics)],
    receivers: &[(usize, Option<crate::runtime::EventReceiverDiagnostics>)],
) {
    for (account_index, queue) in queues {
        let mut event = DiagnosticEvent::new(DiagnosticLevel::Info, "core.event_queue", "summary")
            .field(DiagnosticField::count(
                "account_index",
                *account_index as u64,
            ))
            .field(DiagnosticField::token(
                "sample_scope",
                "non_atomic_observation",
            ))
            .field(DiagnosticField::count(
                "capacity_events",
                queue.capacity_events as u64,
            ))
            .field(DiagnosticField::count(
                "retained_events",
                queue.retained_events as u64,
            ))
            .field(DiagnosticField::count(
                "receiver_count",
                queue.receiver_count as u64,
            ))
            .field(DiagnosticField::count(
                "inline_slot_bytes_lower_bound",
                queue.inline_slot_bytes_lower_bound,
            ))
            .field(DiagnosticField::token(
                "slot_scope",
                "inline_event_values_excludes_nested_heap_and_slot_overhead",
            ))
            .field(DiagnosticField::token("payload_heap_bytes", "unavailable"));
        let receiver = receivers
            .iter()
            .find(|(index, _)| index == account_index)
            .and_then(|(_, sample)| *sample);
        if let Some(receiver) = receiver {
            let distance = receiver.unread_position_distance_events;
            event = event
                .field(DiagnosticField::token(
                    "cached_command_receiver_status",
                    if receiver.subscribed {
                        "available"
                    } else {
                        "not_subscribed"
                    },
                ))
                .field(DiagnosticField::count(
                    "cached_command_unread_position_distance_events",
                    distance as u64,
                ))
                .field(DiagnosticField::count(
                    "cached_command_pending_events",
                    distance.min(queue.capacity_events) as u64,
                ))
                .field(DiagnosticField::count(
                    "cached_command_overwritten_positions",
                    distance.saturating_sub(queue.capacity_events) as u64,
                ));
        } else {
            event = event.field(DiagnosticField::token(
                "cached_command_receiver_status",
                "not_cached_or_busy",
            ));
        }
        koushi_diagnostics::record(event);
    }
}

/// Adds a summary after the bounded ring was read, so that a full ring cannot
/// have dropped it.
pub fn append_export_summary_event(
    snapshot: &mut koushi_diagnostics::DiagnosticSnapshot,
    event: koushi_diagnostics::DiagnosticEvent,
) {
    let timestamp_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis().min(u128::from(u64::MAX)) as u64)
        .unwrap_or(0);
    snapshot.records.push(koushi_diagnostics::DiagnosticRecord {
        timestamp_ms,
        event,
    });
}

/// Samples every account of the process into the record ring, then reads it.
/// `extra` are summaries of the client itself.
pub async fn collect(
    manager: &AccountRuntimeManager,
    extra: Vec<DiagnosticEvent>,
) -> (DiagnosticSnapshot, SlidingSyncDiagnosticsSnapshot) {
    for (index, (_, connection)) in manager.tab_connections_without_events().iter().enumerate() {
        connection.record_own_avatar_diagnostics(index as u64);
    }
    record_event_queue_summaries(&manager.event_queue_diagnostics(), &[]);
    record_search_retention_summaries(&manager.search_retention_diagnostics().await);
    record_timeline_residency_summaries(&manager.timeline_residency_diagnostics().await);
    crate::renderable_thumbnail::record_renderable_thumbnail_summary(
        crate::renderable_thumbnail::renderable_thumbnail_cache_stats(),
    );
    crate::media_preparation::record_media_preparation_summary(
        manager.media_preparation().stats().await,
    );
    crate::session_check_diagnostics::record_session_check_summary();
    let mut snapshot = koushi_diagnostics::snapshot();
    for event in extra {
        append_export_summary_event(&mut snapshot, event);
    }
    (snapshot, manager.sliding_sync_diagnostics())
}

/// Report names of the sync facts, beside the names they serialize under.
const SYNC_FACTS: &[(&str, &str)] = &[
    ("sliding_sync.discovery_state", "discoveryState"),
    ("sliding_sync.advertised", "advertised"),
    ("sliding_sync.discovery_source", "discoverySource"),
    ("sliding_sync.last_probe_age_bucket", "lastProbeAgeBucket"),
    ("sliding_sync.last_http_status_class", "lastHttpStatusClass"),
    ("sliding_sync.request_schema", "requestSchema"),
    ("sync.engine", "engine"),
    ("sync.sdk_sliding_sync_version", "sdkSlidingSyncVersion"),
    ("sync.room_list_share_pos", "roomListSharePos"),
    ("sync.encryption_share_pos", "encryptionSharePos"),
    (
        "sync.encryption_connection_profile",
        "encryptionConnectionProfile",
    ),
    (
        "sync.encryption_extension_profile",
        "encryptionExtensionProfile",
    ),
    (
        "sync.provisional_encryption_started",
        "provisionalEncryptionStarted",
    ),
    (
        "sync.provisional_first_response_seen",
        "provisionalFirstResponseSeen",
    ),
    (
        "sync.provisional_stopped_before_first_response",
        "provisionalStoppedBeforeFirstResponse",
    ),
    (
        "sync.provisional_to_normal_handoff_bucket",
        "provisionalToNormalHandoffBucket",
    ),
    ("sync.lifecycle", "lifecycle"),
    ("sync.connectivity_proven", "connectivityProven"),
    ("sync.server_reachable", "serverReachable"),
    ("sync.committed_generation", "committedGeneration"),
    ("sync.last_success_age_bucket", "lastSuccessAgeBucket"),
    ("sync.consecutive_failure_count", "consecutiveFailureCount"),
    ("sync.last_failure_origin", "lastFailureOrigin"),
    ("sync.last_failure_kind", "lastFailureKind"),
    ("sync.last_failure_stage", "lastFailureStage"),
    ("sync.last_failure_variant", "lastFailureVariant"),
    ("sync.last_http_error_source", "lastHttpErrorSource"),
    ("sync.last_http_status", "lastHttpStatus"),
    ("sync.last_matrix_error_kind", "lastMatrixErrorKind"),
    ("sync.last_failure_retryability", "lastFailureRetryability"),
    ("sync.room_list_task_running", "roomListTaskRunning"),
    ("sync.encryption_task_running", "encryptionTaskRunning"),
    ("sync.pos_present", "posPresent"),
    ("direct_classification.source", "directAccountDataSource"),
    (
        "direct_classification.mapped_room_count",
        "directMappedRoomCount",
    ),
    ("direct_classification.target_count", "directTargetCount"),
    (
        "direct_classification.projected_dm_count",
        "projectedDmCount",
    ),
    ("direct_classification.explicit_dm_count", "explicitDmCount"),
    ("direct_classification.fallback_dm_count", "fallbackDmCount"),
    ("direct_classification.non_dm_count", "directNonDmCount"),
    (
        "direct_classification.invalid_entry_count",
        "directInvalidEntryCount",
    ),
    (
        "direct_classification.event_wake_count",
        "directEventWakeCount",
    ),
    (
        "direct_classification.event_applied_count",
        "directEventAppliedCount",
    ),
    (
        "direct_classification.event_stream_running",
        "directEventStreamRunning",
    ),
];

/// The report as text, with the line names the shipped client's report uses.
/// `client` names the client and its version.
pub fn report_text(
    client: &str,
    generated_at_ms: u64,
    state: &AppState,
    snapshot: &DiagnosticSnapshot,
    sync: &SlidingSyncDiagnosticsSnapshot,
) -> String {
    let mut lines = vec![
        "Koushi diagnostics".to_owned(),
        format!("Koushi version: {client}"),
        format!("Generated at: {}", iso_utc(generated_at_ms)),
    ];
    lines.extend(state_lines(state));
    lines.push("Sliding Sync:".to_owned());
    let facts = serde_json::to_value(sync).unwrap_or_default();
    lines.extend(SYNC_FACTS.iter().map(|(name, key)| match &facts[*key] {
        serde_json::Value::String(token) => format!("{name}={token}"),
        value => format!("{name}={value}"),
    }));
    lines.push(format!(
        "Navigation ledger: {}",
        serde_json::to_string(&snapshot.navigation).unwrap_or_default()
    ));
    lines.push(format!(
        "Diagnostic records dropped: {}",
        snapshot.dropped_records
    ));
    lines.push("Diagnostic log:".to_owned());
    let mut records: Vec<_> = snapshot.records.iter().collect();
    records.sort_by_key(|record| record.timestamp_ms);
    lines.extend(records.into_iter().map(|record| {
        format!(
            "[{}] {} {}",
            iso_utc(record.timestamp_ms),
            record.event.source,
            format_event(&record.event)
        )
    }));
    lines.join("\n")
}

fn state_lines(state: &AppState) -> Vec<String> {
    let mut crawler = [0u64; 7];
    let [
        running,
        queued,
        waiting,
        completed,
        failed,
        processed,
        indexed,
    ] = &mut crawler;
    for room in state.search_crawler.rooms.values() {
        match room {
            SearchCrawlerRoomState::Idle => {}
            SearchCrawlerRoomState::Queued => *queued += 1,
            SearchCrawlerRoomState::Running {
                processed: seen,
                indexed: kept,
            } => {
                *running += 1;
                *processed += seen;
                *indexed += kept;
            }
            SearchCrawlerRoomState::WaitingForLiveSearch { processed: seen } => {
                *waiting += 1;
                *processed += seen;
            }
            SearchCrawlerRoomState::Completed { indexed: kept } => {
                *completed += 1;
                *indexed += kept;
            }
            SearchCrawlerRoomState::Failed { .. } => *failed += 1,
        }
    }
    let [
        running,
        queued,
        waiting,
        completed,
        failed,
        processed,
        indexed,
    ] = crawler;
    let thread = match &state.thread {
        ThreadPaneState::Closed => "closed".to_owned(),
        ThreadPaneState::Opening { .. } => "opening".to_owned(),
        ThreadPaneState::Open { is_subscribed, .. } => format!("open subscribed={is_subscribed}"),
        ThreadPaneState::Failed { failure_kind, .. } => {
            format!("failed kind={}", variant(failure_kind))
        }
    };
    let threads = match &state.threads_list {
        ThreadsListState::Closed => "closed".to_owned(),
        ThreadsListState::Loading { .. } => "loading".to_owned(),
        ThreadsListState::Open {
            items,
            is_paginating,
            end_reached,
            ..
        } => format!(
            "open items={} paginating={is_paginating} end={end_reached}",
            items.len()
        ),
        ThreadsListState::Failed { .. } => "failed".to_owned(),
    };
    let own = state.profile.own.avatar.as_ref();
    vec![
        format!("Session: {}", variant(&state.session)),
        format!("Sync: {}", variant(&state.sync)),
        format!(
            "Own avatar: avatar_present={} thumbnail={}",
            own.is_some(),
            own.map_or("absent".to_owned(), |avatar| variant(&avatar.thumbnail))
        ),
        format!("Rooms: {}", state.rooms.len()),
        format!("Spaces: {}", state.spaces.len()),
        format!(
            "Room classification: domain_dms={}",
            state.rooms.iter().filter(|room| room.is_dm).count()
        ),
        format!(
            "Active room selected: {}",
            state.navigation.active_room_id.is_some()
        ),
        format!("Timeline room open: {}", state.timeline.room_id.is_some()),
        format!("Timeline subscribed: {}", state.timeline.is_subscribed),
        format!(
            "Search crawler running={running} queued={queued} waiting={waiting}: processed={processed} indexed={indexed}"
        ),
        format!("Search crawler completed={completed} failed={failed}"),
        format!("Thread panel: {thread}"),
        format!("Threads list: {threads}"),
        format!("Errors: {}", state.errors.len()),
        // Error codes are fixed tokens; the messages beside them are not.
        format!(
            "Latest error code: {}",
            state
                .errors
                .last()
                .map_or("none", |error| error.code.as_str())
        ),
    ]
}

/// The name of an enum variant without its fields.
fn variant(value: &impl std::fmt::Debug) -> String {
    let text = format!("{value:?}");
    let name = text
        .split(|c: char| !c.is_ascii_alphanumeric())
        .next()
        .unwrap_or_default();
    let mut chars = name.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_ascii_lowercase().to_string() + chars.as_str()
    })
}

/// `2026-01-31T12:00:00.000Z`.
fn iso_utc(ms: u64) -> String {
    let (days, rest) = (ms / 86_400_000, ms % 86_400_000);
    // Days to a civil date, counting years from 1 March.
    let z = days + 719_468;
    let (era, doe) = (z / 146_097, z % 146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + u64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:03}Z",
        rest / 3_600_000,
        rest / 60_000 % 60,
        rest / 1_000 % 60,
        rest % 1_000
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_are_written_in_utc() {
        assert_eq!(iso_utc(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(iso_utc(951_782_400_000), "2000-02-29T00:00:00.000Z");
        assert_eq!(iso_utc(1_735_689_599_999), "2024-12-31T23:59:59.999Z");
    }

    #[test]
    fn every_sync_fact_is_present() {
        let facts = serde_json::to_value(SlidingSyncDiagnosticsSnapshot::default()).unwrap();
        for (name, key) in SYNC_FACTS {
            assert!(!facts[*key].is_null(), "{name} reads a missing {key}");
        }
    }

    #[test]
    fn room_payload_rows_start_with_the_deepest_room_and_leave_out_unread_layers() {
        use crate::timeline::{
            CachedChunksPayload, CoreProjectionPayload, EventPayload, RoomPayloadDiagnostics,
        };
        let _diagnostic_lock = koushi_diagnostics::test_support::lock();
        let core_only = |events| RoomPayloadDiagnostics {
            core_projection: CoreProjectionPayload {
                events,
                struct_bytes: 20,
                text_bytes: 30,
            },
            ..Default::default()
        };
        let mut rooms = vec![core_only(1); ROOM_PAYLOAD_ROWS_MAX];
        rooms.push(RoomPayloadDiagnostics {
            cached_chunks: Some(CachedChunksPayload {
                chunks: 2,
                payload: EventPayload {
                    events: 256,
                    json_bytes: 9_000,
                },
            }),
            sdk_timeline: Some(EventPayload {
                events: 200,
                json_bytes: 8_000,
            }),
            ..core_only(200)
        });
        // An index no other test uses picks this test's rows out of the ring.
        record_room_payloads(2_701, &rooms);
        let rows = koushi_diagnostics::snapshot()
            .records
            .iter()
            .filter(|record| record.event.source == "core.timeline_payload")
            .map(|record| format_event(&record.event))
            .filter(|row| row.contains("account_index=2701 "))
            .collect::<Vec<_>>();
        assert_eq!(rows.len(), ROOM_PAYLOAD_ROWS_MAX);
        assert_eq!(
            rows[0],
            "stage=room account_index=2701 depth_rank=0 rooms_total=9 cached_chunks=2 \
             cached_events=256 cached_json_bytes=9000 sdk_timeline_events=200 \
             sdk_timeline_json_bytes=8000 core_events=200 core_struct_bytes=20 core_text_bytes=30"
        );
        assert_eq!(
            rows[1],
            "stage=room account_index=2701 depth_rank=1 rooms_total=9 core_events=1 \
             core_struct_bytes=20 core_text_bytes=30"
        );
    }

    #[test]
    fn the_report_names_states_and_never_what_is_in_them() {
        let _diagnostic_lock = koushi_diagnostics::test_support::lock();
        let secret = "private.example.invalid";
        let state = AppState {
            session: koushi_state::SessionState::Authenticating {
                homeserver: secret.to_owned(),
                attempt_id: koushi_state::LoginAttemptId::new(1, 1),
            },
            sync: koushi_state::SyncState::Failed {
                reason: secret.to_owned(),
            },
            errors: vec![koushi_state::AppError {
                code: "sync_failed".to_owned(),
                message: secret.to_owned(),
                recoverable: true,
                reason: None,
            }],
            ..Default::default()
        };
        let mut snapshot = koushi_diagnostics::snapshot();
        append_export_summary_event(
            &mut snapshot,
            DiagnosticEvent::new(DiagnosticLevel::Info, "test.source", "summary")
                .field(DiagnosticField::count("things", 3)),
        );
        let text = report_text("0.0.0 test", 0, &state, &snapshot, &Default::default());
        assert!(!text.contains(secret));
        for line in [
            "Session: authenticating",
            "Sync: failed",
            "Latest error code: sync_failed",
            "test.source stage=summary things=3",
        ] {
            assert!(text.contains(line), "{line} is missing");
        }
    }
}
