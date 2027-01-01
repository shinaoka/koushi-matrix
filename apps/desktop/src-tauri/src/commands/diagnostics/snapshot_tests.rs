use super::*;
#[test]
fn diagnostic_snapshot_maps_structured_snapshot_to_camel_case_frontend_contract() {
    let snapshot = koushi_diagnostics::DiagnosticSnapshot {
        navigation: Default::default(),
        records: vec![koushi_diagnostics::DiagnosticRecord {
            timestamp_ms: 42,
            event: koushi_diagnostics::DiagnosticEvent::new(
                koushi_diagnostics::DiagnosticLevel::Debug,
                "desktop.timeline",
                "submit",
            )
            .field(koushi_diagnostics::DiagnosticField::token(
                "operation",
                "send_reaction",
            )),
        }],
        dropped_records: 7,
    };
    let json = serde_json::to_value(map_snapshot(
        snapshot,
        koushi_core::SlidingSyncDiagnosticsSnapshot::default(),
    ))
    .unwrap();
    assert_eq!(
        json,
        serde_json::json!({
            "entries": [{
                "timestampMs": 42,
                "source": "desktop.timeline",
                "message": "stage=submit operation=send_reaction"
            }],
            "droppedEntries": 7,
            "navigation": {"records": [], "evicted_records": 0, "reset_count": 0},
            "slidingSync": {
                "discoveryState": "not_started",
                "advertised": false,
                "discoverySource": "unknown",
                "lastProbeAgeBucket": "never",
                "lastHttpStatusClass": "unknown",
                "requestSchema": "element_x_all_rooms",
                "engine": "SyncService",
                "sdkSlidingSyncVersion": "unknown",
                "roomListSharePos": true,
                "encryptionSharePos": false,
                "encryptionConnectionProfile": "sdk_default_encryption",
                "encryptionExtensionProfile": "e2ee_to_device",
                "provisionalEncryptionStarted": false,
                "provisionalFirstResponseSeen": false,
                "provisionalStoppedBeforeFirstResponse": false,
                "provisionalToNormalHandoffBucket": "never",
                "lifecycle": "stopped",
                "connectivityProven": false,
                "serverReachable": false,
                "committedGeneration": 0,
                "lastSuccessAgeBucket": "never",
                "consecutiveFailureCount": 0,
                "lastFailureOrigin": "none",
                "lastFailureKind": "none",
                "lastFailureStage": "none",
                "lastFailureVariant": "none",
                "lastHttpErrorSource": "none",
                "lastHttpStatus": "none",
                "lastMatrixErrorKind": "none",
                "lastFailureRetryability": "none",
                "roomListTaskRunning": false,
                "encryptionTaskRunning": false,
                "posPresent": false,
                "directAccountDataSource": "unavailable",
                "directMappedRoomCount": 0,
                "directTargetCount": 0,
                "projectedDmCount": 0,
                "explicitDmCount": 0,
                "fallbackDmCount": 0,
                "directNonDmCount": 0,
                "directInvalidEntryCount": 0,
                "directEventWakeCount": 0,
                "directEventAppliedCount": 0,
                "directEventStreamRunning": false
            }
        })
    );
}
#[test]
fn diagnostic_snapshot_serialization_excludes_synthetic_private_values() {
    let snapshot = koushi_diagnostics::DiagnosticSnapshot {
        navigation: Default::default(),
        records: vec![koushi_diagnostics::DiagnosticRecord {
            timestamp_ms: 42,
            event: koushi_diagnostics::DiagnosticEvent::new(
                koushi_diagnostics::DiagnosticLevel::Debug,
                "desktop.search",
                "submit",
            )
            .field(koushi_diagnostics::DiagnosticField::count(
                "query_bytes",
                23,
            ))
            .field(koushi_diagnostics::DiagnosticField::count(
                "query_chars",
                17,
            )),
        }],
        dropped_records: 0,
    };
    let serialized = serde_json::to_string(&map_snapshot(
        snapshot,
        koushi_core::SlidingSyncDiagnosticsSnapshot::default(),
    ))
    .unwrap();
    for forbidden in [
        "!room:synthetic.invalid",
        "@user:synthetic.invalid",
        "$event:synthetic.invalid",
        "/Users/alice/private",
        "secret message",
        "synthetic search query",
    ] {
        assert!(
            !serialized.contains(forbidden),
            "serialized diagnostics leaked {forbidden}"
        );
    }
    assert!(serialized.contains("query_bytes"));
    assert!(serialized.contains("query_chars"));
}
fn memory_audit_fixture() -> crate::process_memory::MemoryAuditSample {
    crate::process_memory::MemoryAuditSample {
        uptime_ms: Some(9_000),
        native_sample_duration_us: 12,
        native: crate::process_memory::NativeProcessMemory {
            source: "proc_self_status",
            status: "available",
            resident_bytes: Some(4096),
            ..crate::process_memory::NativeProcessMemory::unavailable()
        },
        allocator: crate::process_memory::AllocatorMemory::unavailable(),
    }
}

#[test]
fn diagnostic_snapshot_exports_current_media_memory_summaries() {
    let _guard = koushi_diagnostics::test_support::lock();
    let exported = snapshot_with_media_memory_summaries(
        koushi_core::renderable_thumbnail::RenderableThumbnailCacheStats {
            entry_count: 3,
            retained_bytes: 300,
            avatar_entry_count: 2,
            avatar_retained_bytes: 200,
            link_preview_entry_count: 1,
            link_preview_retained_bytes: 100,
            lease_charged_bytes: 120,
            high_water_entry_count: 5,
            high_water_bytes: 500,
            eviction_count: 2,
            clear_count: 1,
            retirement_count: 1,
            retired_bytes: 64,
            oversize_rejection_count: 4,
        },
        koushi_core::media_preparation::MediaPreparationStats {
            source_count: 2,
            source_bytes: 200,
            variant_count: 3,
            source_backed_variant_count: 2,
            variant_bytes: 80,
            selected_count: 2,
            high_water_source_count: 4,
            high_water_source_bytes: 400,
            high_water_variant_count: 6,
            high_water_variant_bytes: 160,
        },
        &memory_audit_fixture(),
        &[],
        &[],
        koushi_core::SlidingSyncDiagnosticsSnapshot::default(),
    );
    let thumbnail = exported
        .entries
        .iter()
        .rev()
        .find(|entry| entry.source == "core.renderable_thumbnail")
        .expect("renderable-thumbnail summary must be exported");
    assert!(thumbnail.message.contains("stage=summary"));
    assert!(thumbnail.message.contains("entry_count=3"));
    assert!(thumbnail.message.contains("max_entry_count=256"));
    assert!(thumbnail.message.contains("max_avatar_bytes=8388608"));
    assert!(thumbnail.message.contains("avatar_entry_count=2"));
    assert!(thumbnail.message.contains("avatar_retained_bytes=200"));
    assert!(thumbnail.message.contains("link_preview_entry_count=1"));
    assert!(
        thumbnail
            .message
            .contains("link_preview_retained_bytes=100")
    );
    assert!(thumbnail.message.contains("lease_charged_bytes=120"));
    assert!(thumbnail.message.contains("max_lease_bytes=100663296"));
    assert!(thumbnail.message.contains("cache_scope=named_caches_only"));
    let media = exported
        .entries
        .iter()
        .rev()
        .find(|entry| entry.source == "core.media_preparation")
        .expect("media-preparation summary must be exported");
    assert!(media.message.contains("stage=summary"));
    assert!(media.message.contains("source_backed_variant_count=2"));
    assert!(media.message.contains("cache_scope=named_caches_only"));
    let details = koushi_diagnostics::test_support::detail_snapshot();
    let summaries = ["core.renderable_thumbnail", "core.media_preparation"].map(|source| {
        details
            .records
            .iter()
            .rev()
            .find(|record| record.event.source == source && record.event.stage == "summary")
            .expect("media summary diagnostic must be present")
    });
    for record in summaries {
        assert!(record.event.fields.iter().all(|field| matches!(
            field.value,
            koushi_diagnostics::DiagnosticValue::Count(_)
                | koushi_diagnostics::DiagnosticValue::Token(_)
        )));
    }
    let serialized = serde_json::to_string(&exported).unwrap();
    for forbidden in [
        "!room:synthetic.invalid",
        "@user:synthetic.invalid",
        "$event:synthetic.invalid",
        "/Users/alice/private",
        "secret message",
    ] {
        assert!(!serialized.contains(forbidden));
    }
}

#[test]
fn diagnostic_snapshot_exports_the_process_memory_audit() {
    let _guard = koushi_diagnostics::test_support::lock();
    let exported = snapshot_with_media_memory_summaries(
        koushi_core::renderable_thumbnail::RenderableThumbnailCacheStats::default(),
        koushi_core::media_preparation::MediaPreparationStats::default(),
        &memory_audit_fixture(),
        &[],
        &[],
        koushi_core::SlidingSyncDiagnosticsSnapshot::default(),
    );
    let audit = exported
        .entries
        .iter()
        .rev()
        .find(|entry| entry.source == "desktop.process_memory")
        .expect("process memory audit must be exported");
    assert!(audit.message.contains("stage=audit"));
    assert!(audit.message.contains("memory_audit_schema=1"));
    assert!(audit.message.contains("resident_bytes=4096"));
    assert!(audit.message.contains("renderer_gpu_footprint=unavailable"));
    assert!(
        audit
            .message
            .contains("native_memory_scope=desktop_process_only")
    );
    assert!(audit.message.contains("allocator_in_use_bytes=unavailable"));
    let record = koushi_diagnostics::test_support::detail_snapshot()
        .records
        .into_iter()
        .rev()
        .find(|record| record.event.source == "desktop.process_memory")
        .expect("process memory audit must be in the detail ring");
    assert!(record.event.fields.iter().all(|field| matches!(
        field.value,
        koushi_diagnostics::DiagnosticValue::Count(_)
            | koushi_diagnostics::DiagnosticValue::Token(_)
    )));
}

#[test]
fn diagnostic_snapshot_exports_the_search_retention_summary() {
    let _guard = koushi_diagnostics::test_support::lock();
    let fixture = koushi_core::search::AccountRetentionDiagnostics {
        search: koushi_core::search::SearchRetentionCounters {
            rooms_total: 3,
            opened_files_total: 41,
            decrypted_bytes_total: 65_536,
            live_decrypted_len_bytes: 8_192,
            live_decrypted_capacity_bytes: 16_384,
        },
        event_cache: koushi_core::search::EventCacheRetentionCounters {
            rooms: 4,
            chunks: 5,
            gap_chunks: 1,
            events: 120,
            zero_subscriber_rooms: 3,
            zero_subscriber_rooms_with_events: 2,
            ..Default::default()
        },
        indexing_policy: koushi_core::search::SearchIndexingPolicyCounters {
            excluded_rooms: 2,
            rejected_crawl_pages: 1,
            skipped_live_batches: 3,
            skipped_live_events: 7,
        },
        history: Default::default(),
    };
    let rows: &[(
        usize,
        Option<koushi_core::search::AccountRetentionDiagnostics>,
    )] = &[(0, Some(fixture)), (1, None)];
    let exported = snapshot_with_media_memory_summaries(
        koushi_core::renderable_thumbnail::RenderableThumbnailCacheStats::default(),
        koushi_core::media_preparation::MediaPreparationStats::default(),
        &memory_audit_fixture(),
        rows,
        &[],
        koushi_core::SlidingSyncDiagnosticsSnapshot::default(),
    );
    let aggregates = exported
        .entries
        .iter()
        .filter(|entry| entry.source == "core.search_retention")
        .map(|entry| entry.message.as_str())
        .collect::<Vec<_>>();
    assert!(
        aggregates.contains(&"stage=summary account_total=2 account_available=1"),
        "aggregate record missing: {aggregates:?}"
    );
    let account_row = exported
        .entries
        .iter()
        // The diagnostics ring is process-global and other tests record
        // `account_index=0` rows concurrently, so match this fixture's row.
        .find(|entry| {
            entry.source == "core.search_retention"
                && entry.message.contains("account_index=0")
                && entry.message.contains("search_rooms_total=3")
        })
        .expect("account retention row must be exported");
    assert!(account_row.message.contains("search_rooms_total=3"));
    assert!(
        account_row
            .message
            .contains("search_live_decrypted_len_bytes=8192")
    );
    assert!(account_row.message.contains("event_cache_events=120"));
    assert!(
        account_row
            .message
            .contains("event_cache_scope=room_timeline_linked_chunk_only")
    );
    assert!(
        account_row
            .message
            .contains("search_scope=decrypted_index_allocations")
    );
    assert!(
        account_row
            .message
            .contains("search_indexing_excluded_rooms=2")
    );
    assert!(
        account_row
            .message
            .contains("search_indexing_rejected_crawl_pages=1")
    );
    assert!(
        account_row
            .message
            .contains("search_indexing_skipped_live_batches=3")
    );
    assert!(
        account_row
            .message
            .contains("search_indexing_skipped_live_events=7")
    );
    let serialized = serde_json::to_string(&exported).unwrap();
    for forbidden in [
        "!room:synthetic.invalid",
        "@user:synthetic.invalid",
        "$event:synthetic.invalid",
        "/Users/alice/private",
        "secret message",
    ] {
        assert!(!serialized.contains(forbidden));
    }
}

#[test]
fn diagnostic_snapshot_exports_the_timeline_residency_summary() {
    let _guard = koushi_diagnostics::test_support::lock();
    let fixture = koushi_core::timeline::TimelineResidencyDiagnostics {
        session_resident_rooms: 152,
        actual_room_subscriptions: 152,
        resident_actors: 152,
        resident_room_actors: 150,
        resident_thread_actors: 1,
        resident_focused_actors: 1,
        resident_event_items: 19_200,
        deepest_actor_event_items: 512,
        resident_item_struct_bytes: 4_608_000,
        resident_item_text_bytes: 9_600_000,
        room_payloads: vec![koushi_core::timeline::RoomPayloadDiagnostics {
            cached_chunks: Some(koushi_core::timeline::CachedChunksPayload {
                chunks: 4,
                payload: koushi_core::timeline::EventPayload {
                    events: 512,
                    json_bytes: 256_000,
                },
            }),
            sdk_timeline: None,
            core_projection: koushi_core::timeline::CoreProjectionPayload {
                events: 500,
                struct_bytes: 880_000,
                text_bytes: 30_000,
            },
        }],
    };
    let rows: &[(
        usize,
        Option<koushi_core::timeline::TimelineResidencyDiagnostics>,
    )] = &[(0, Some(fixture)), (1, None)];
    let exported = snapshot_with_media_memory_summaries(
        koushi_core::renderable_thumbnail::RenderableThumbnailCacheStats::default(),
        koushi_core::media_preparation::MediaPreparationStats::default(),
        &memory_audit_fixture(),
        &[],
        rows,
        koushi_core::SlidingSyncDiagnosticsSnapshot::default(),
    );
    let aggregates = exported
        .entries
        .iter()
        .filter(|entry| entry.source == "core.timeline_residency")
        .map(|entry| entry.message.as_str())
        .collect::<Vec<_>>();
    assert!(
        aggregates.contains(&"stage=summary account_total=2 account_available=1"),
        "aggregate record missing: {aggregates:?}"
    );
    let account_row = exported
        .entries
        .iter()
        .find(|entry| entry.message.contains("session_resident_rooms=152"))
        .expect("resident timeline row must be exported");
    assert!(account_row.message.contains("account_index=0"));
    assert!(
        account_row
            .message
            .contains("actual_room_subscriptions=152")
    );
    assert!(account_row.message.contains("resident_actors=152"));
    assert!(account_row.message.contains("resident_room_actors=150"));
    assert!(account_row.message.contains("resident_thread_actors=1"));
    assert!(account_row.message.contains("resident_focused_actors=1"));
    assert!(account_row.message.contains("resident_event_items=19200"));
    assert!(
        account_row
            .message
            .contains("deepest_actor_event_items=512")
    );
    assert!(
        account_row
            .message
            .contains("resident_item_struct_bytes=4608000")
    );
    assert!(
        account_row
            .message
            .contains("resident_item_text_bytes=9600000")
    );
    let payload_rows = exported
        .entries
        .iter()
        .filter(|entry| entry.source == "core.timeline_payload")
        .map(|entry| entry.message.as_str())
        .collect::<Vec<_>>();
    assert_eq!(
        payload_rows,
        [
            "stage=room account_index=0 depth_rank=0 rooms_total=1 cached_chunks=4 \
             cached_events=512 cached_json_bytes=256000 core_events=500 \
             core_struct_bytes=880000 core_text_bytes=30000"
        ],
        "a layer that could not be read is left out"
    );
    let serialized = serde_json::to_string(&exported).unwrap();
    for forbidden in [
        "!room:synthetic.invalid",
        "@user:synthetic.invalid",
        "$event:synthetic.invalid",
        "/Users/alice/private",
        "secret message",
    ] {
        assert!(!serialized.contains(forbidden));
    }
}

#[test]
fn diagnostic_snapshot_distinguishes_retained_events_from_overwritten_reader_positions() {
    let _guard = koushi_diagnostics::test_support::lock();
    record_event_queue_summaries(
        &[
            (
                0,
                koushi_core::runtime::EventQueueDiagnostics {
                    capacity_events: 8,
                    retained_events: 8,
                    receiver_count: 2,
                    inline_slot_bytes_lower_bound: 2048,
                },
            ),
            (
                1,
                koushi_core::runtime::EventQueueDiagnostics {
                    capacity_events: 8,
                    retained_events: 0,
                    receiver_count: 0,
                    inline_slot_bytes_lower_bound: 2048,
                },
            ),
            (
                2,
                koushi_core::runtime::EventQueueDiagnostics {
                    capacity_events: 8,
                    retained_events: 0,
                    receiver_count: 0,
                    inline_slot_bytes_lower_bound: 2048,
                },
            ),
        ],
        &[
            (
                0,
                Some(koushi_core::runtime::EventReceiverDiagnostics {
                    subscribed: true,
                    unread_position_distance_events: 23,
                }),
            ),
            (1, None),
            (
                2,
                Some(koushi_core::runtime::EventReceiverDiagnostics {
                    subscribed: false,
                    unread_position_distance_events: 0,
                }),
            ),
        ],
    );
    let exported = snapshot_with_media_memory_summaries(
        koushi_core::renderable_thumbnail::RenderableThumbnailCacheStats::default(),
        koushi_core::media_preparation::MediaPreparationStats::default(),
        &memory_audit_fixture(),
        &[],
        &[],
        koushi_core::SlidingSyncDiagnosticsSnapshot::default(),
    );
    let rows = exported
        .entries
        .iter()
        .filter(|row| row.source == "core.event_queue")
        .collect::<Vec<_>>();
    let measured = rows
        .iter()
        .find(|row| row.message.contains("account_index=0"))
        .unwrap();
    for field in [
        "retained_events=8",
        "receiver_count=2",
        "cached_command_pending_events=8",
        "cached_command_overwritten_positions=15",
        "payload_heap_bytes=unavailable",
    ] {
        assert!(measured.message.contains(field));
    }
    let missing = rows
        .iter()
        .find(|row| row.message.contains("account_index=1"))
        .unwrap();
    assert!(
        missing
            .message
            .contains("cached_command_receiver_status=not_cached_or_busy")
    );
    assert!(!missing.message.contains("cached_command_pending_events=0"));
    let unsubscribed = rows
        .iter()
        .find(|row| row.message.contains("account_index=2"))
        .unwrap();
    assert!(
        unsubscribed
            .message
            .contains("cached_command_receiver_status=not_subscribed")
    );
    assert!(
        unsubscribed
            .message
            .contains("cached_command_pending_events=0")
    );
}

#[cfg(target_os = "macos")]
#[test]
fn diagnostic_snapshot_exports_webkit_memory_cache_summary_outside_ring_eviction() {
    use crate::webkit_memory_cache::{
        CLEAR_INTERVAL, ClearMemorySnapshot, ClearOutcome, METRIC_PHYS_FOOTPRINT,
        MemoryClearComparison, NATIVE_PROCESS_SCOPE, ScopedMemoryReading, UNITS_BYTES,
        WEBKIT_PROCESS_SCOPE, WebKitMemoryCacheTracker, summary_diagnostic_event,
    };

    let _guard = koushi_diagnostics::test_support::lock();
    let tracker = WebKitMemoryCacheTracker::new(CLEAR_INTERVAL);
    tracker.record_run(
        ClearOutcome::Completed,
        1_700_000_900_000,
        MemoryClearComparison::from_samples(
            ClearMemorySnapshot {
                native_app_process: ScopedMemoryReading::available(
                    NATIVE_PROCESS_SCOPE,
                    "proc_pid_rusage",
                    METRIC_PHYS_FOOTPRINT,
                    UNITS_BYTES,
                    250_000,
                ),
                webkit_webcontent_gpu: ScopedMemoryReading::unavailable(WEBKIT_PROCESS_SCOPE),
            },
            ClearMemorySnapshot {
                native_app_process: ScopedMemoryReading::available(
                    NATIVE_PROCESS_SCOPE,
                    "proc_pid_rusage",
                    METRIC_PHYS_FOOTPRINT,
                    UNITS_BYTES,
                    210_000,
                ),
                webkit_webcontent_gpu: ScopedMemoryReading::unavailable(WEBKIT_PROCESS_SCOPE),
            },
        ),
    );
    tracker.record_run(
        ClearOutcome::WebviewUnavailable,
        1_700_001_800_000,
        MemoryClearComparison::from_samples(
            ClearMemorySnapshot {
                native_app_process: ScopedMemoryReading::available(
                    NATIVE_PROCESS_SCOPE,
                    "proc_pid_rusage",
                    METRIC_PHYS_FOOTPRINT,
                    UNITS_BYTES,
                    210_000,
                ),
                webkit_webcontent_gpu: ScopedMemoryReading::unavailable(WEBKIT_PROCESS_SCOPE),
            },
            ClearMemorySnapshot {
                native_app_process: ScopedMemoryReading::available(
                    NATIVE_PROCESS_SCOPE,
                    "proc_pid_rusage",
                    METRIC_PHYS_FOOTPRINT,
                    UNITS_BYTES,
                    260_000,
                ),
                webkit_webcontent_gpu: ScopedMemoryReading::unavailable(WEBKIT_PROCESS_SCOPE),
            },
        ),
    );

    // 1. Export via `snapshot_with_media_memory_summaries_and_extra`.
    let exported = snapshot_with_media_memory_summaries_and_extra(
        koushi_core::renderable_thumbnail::RenderableThumbnailCacheStats::default(),
        koushi_core::media_preparation::MediaPreparationStats::default(),
        &memory_audit_fixture(),
        &[],
        &[],
        koushi_core::SlidingSyncDiagnosticsSnapshot::default(),
        Some(summary_diagnostic_event(&tracker.snapshot())),
    );
    let summary = exported
        .entries
        .iter()
        .rev()
        .find(|entry| entry.source == "desktop.webkit_memory_cache")
        .expect("WebKit memory cache summary must be exported");
    for expected in [
        "stage=summary",
        "counting_period=since_app_launch",
        "interval_secs=900",
        "attempts=2",
        "successes=1",
        "failures=1",
        "last_outcome=webview_unavailable",
        "last_completed_at_ms=1700001800000",
        "sample_timing=before_clear_and_after_completion_callback",
        "delta_definition=observed_before_minus_after_not_exact_cache_bytes",
        "native_process_scope=native_app_process_only",
        "native_metric=phys_footprint",
        "native_units=bytes",
        "native_before_bytes=210000",
        "native_after_bytes=260000",
        "native_observed_memory_released_bytes=-50000",
        "webkit_process_scope=webkit_webcontent_gpu_processes",
        "webkit_before_bytes=unavailable",
        "webkit_after_bytes=unavailable",
        "webkit_observed_memory_released_bytes=unavailable",
    ] {
        assert!(
            summary.message.contains(expected),
            "missing `{expected}` in `{}`",
            summary.message
        );
    }

    // 2. Verify eviction independence on a 1-slot buffer whose ring dropped earlier events.
    let small_buffer = koushi_diagnostics::DiagnosticBuffer::new(1);
    small_buffer.record_at(
        1,
        koushi_diagnostics::DiagnosticEvent::new(
            koushi_diagnostics::DiagnosticLevel::Info,
            "test.noise",
            "evicted",
        ),
    );
    small_buffer.record_at(
        2,
        koushi_diagnostics::DiagnosticEvent::new(
            koushi_diagnostics::DiagnosticLevel::Info,
            "test.noise",
            "retained",
        ),
    );
    let mut ring_snapshot = small_buffer.snapshot();
    assert_eq!(ring_snapshot.dropped_records, 1);
    append_export_summary_event(
        &mut ring_snapshot,
        summary_diagnostic_event(&tracker.snapshot()),
    );
    let frontend = map_snapshot(
        ring_snapshot,
        koushi_core::SlidingSyncDiagnosticsSnapshot::default(),
    );
    assert_eq!(frontend.dropped_entries, 1);
    assert!(frontend.entries.iter().any(|entry| {
        entry.source == "desktop.webkit_memory_cache"
            && entry.message.contains("attempts=2")
            && entry.message.contains("successes=1")
            && entry.message.contains("failures=1")
    }));

    let serialized = serde_json::to_string(&exported).unwrap();
    for forbidden in [
        "!room:synthetic.invalid",
        "@user:synthetic.invalid",
        "$event:synthetic.invalid",
        "/Users/alice/private",
        "secret message",
    ] {
        assert!(!serialized.contains(forbidden));
    }
}
