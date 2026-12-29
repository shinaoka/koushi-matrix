use super::history_batching::{count_search_hits, setup_persisted_room};
use super::*;
use koushi_diagnostics::{
    HistoryCounterLedger, HistoryMetric, HistoryOrigin, history_metric_value,
};
use std::collections::{BTreeSet, VecDeque};
use std::path::Path;

fn metric(origin: HistoryOrigin, metric: HistoryMetric) -> u64 {
    history_metric_value(origin, metric)
}

fn print_history_origin_summary(label: &str) {
    let records = koushi_diagnostics::snapshot()
        .records
        .into_iter()
        .filter(|record| record.event.source == "core.history_origin")
        .collect::<Vec<_>>();
    for record in records {
        println!(
            "HISTORY2724 {label} {}",
            koushi_diagnostics::format_event(&record.event)
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn persisted_page_diagnostics_and_origin_metrics_are_attributed() {
    let room_id = room_id!("!history-page-metrics:example.invalid");
    let (_server, _client, session, _index_dir, _sdk_dir, _cache_dir) =
        setup_persisted_room(room_id, 200, "metricword").await;

    let before_rows = metric(HistoryOrigin::Crawler, HistoryMetric::SqliteRows);
    let page = koushi_sdk::persisted_room_event_page(
        &session,
        room_id.as_str(),
        None,
        100,
        HistoryOrigin::Crawler,
    )
    .await
    .expect("persisted page");
    assert!(!page.events.is_empty());
    assert_eq!(page.diagnostics.events, page.events.len() as u64);
    assert_eq!(
        page.diagnostics.decoded_bodies,
        page.events.len() as u64,
        "decoded body rows should match the returned events"
    );
    assert!(page.diagnostics.sqlite_bytes > 0);
    assert!(page.diagnostics.decoded_bytes > 0);
    assert!(page.diagnostics.statement_work >= 1);
    assert!(page.diagnostics.elapsed_micros > 0);
    assert!(
        metric(HistoryOrigin::Crawler, HistoryMetric::SqliteRows)
            >= before_rows + page.diagnostics.events
    );
    assert!(
        metric(HistoryOrigin::Crawler, HistoryMetric::DecodedBodies)
            >= page.diagnostics.decoded_bodies
    );
    assert!(
        metric(HistoryOrigin::Crawler, HistoryMetric::StatementWork)
            >= page.diagnostics.statement_work
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn crawler_counts_repeated_cursor_reads_and_writer_commits() {
    let room_id = room_id!("!history-cursor-repeat:example.invalid");
    let (_server, _client, session, _index_dir, _sdk_dir, _cache_dir) =
        setup_persisted_room(room_id, 600, "repeatword").await;

    let mut checkpoint = HistoryCrawlCheckpoint::new(
        room_id.to_string(),
        SearchCrawlerSettings::default(),
        1,
        true,
    );
    checkpoint.commit_limits.max_events = 100;
    let attempts_before = metric(HistoryOrigin::Crawler, HistoryMetric::CrawlerAttempts);
    let commits_before = metric(HistoryOrigin::Crawler, HistoryMetric::CrawlerCommits);
    let writer_commits_before = metric(HistoryOrigin::Crawler, HistoryMetric::WriterCommitBatches);

    let HistoryCrawlPageResult::Success {
        checkpoint: next,
        completed,
        ..
    } = run_history_crawl_page(
        session.clone(),
        AccountWorkScheduler::default(),
        checkpoint.clone(),
    )
    .await
    else {
        panic!("first persisted page should succeed");
    };
    assert!(!completed, "a 100-event commit cap leaves older pages");
    assert!(next.persisted_cursor.is_some());

    let cursor = next.persisted_cursor.expect("older cursor");

    // Repeat detection is deterministic against a local ring and ledger, so
    // concurrent crawler tests cannot race the exact counts.
    let mut recent = VecDeque::new();
    let ledger = HistoryCounterLedger::new();
    let repeated = || {
        ledger.value(
            HistoryOrigin::Crawler,
            HistoryMetric::CrawlerRepeatedCursorReads,
        )
    };
    let repeat_room = "!history-repeat-unit:example.invalid";
    note_crawler_cursor_read_in_for_test(
        &mut recent,
        &ledger,
        repeat_room,
        Some(cursor),
        Some("$first:example.invalid"),
    );
    assert_eq!(repeated(), 0);
    note_crawler_cursor_read_in_for_test(
        &mut recent,
        &ledger,
        repeat_room,
        Some(cursor),
        Some("$first:example.invalid"),
    );
    assert_eq!(repeated(), 1);
    // Same chunk cursor with a different anchor is a different logical read.
    note_crawler_cursor_read_in_for_test(
        &mut recent,
        &ledger,
        repeat_room,
        Some(cursor),
        Some("$second:example.invalid"),
    );
    assert_eq!(repeated(), 1);
    // Repeated initial (no cursor) reads are repeated reads too.
    let none_room = "!history-none-repeat-unit:example.invalid";
    note_crawler_cursor_read_in_for_test(&mut recent, &ledger, none_room, None, None);
    note_crawler_cursor_read_in_for_test(&mut recent, &ledger, none_room, None, None);
    assert_eq!(repeated(), 2);

    assert!(metric(HistoryOrigin::Crawler, HistoryMetric::CrawlerAttempts) > attempts_before);
    assert!(metric(HistoryOrigin::Crawler, HistoryMetric::CrawlerCommits) > commits_before);
    assert!(
        metric(HistoryOrigin::Crawler, HistoryMetric::WriterCommitBatches) > writer_commits_before
    );
    assert!(metric(HistoryOrigin::Crawler, HistoryMetric::WriterCommitEvents) > 0);
    assert!(metric(HistoryOrigin::Crawler, HistoryMetric::WriterCommitBytes) > 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn late_decryption_reread_attributes_shared_work_to_late_decryption() {
    let room_id = room_id!("!history-late-decryption-origin:example.invalid");
    let (_server, _client, session, _index_dir, _sdk_dir, _cache_dir) =
        setup_persisted_room(room_id, 200, "lategword").await;

    let mut checkpoint = HistoryCrawlCheckpoint::new(
        room_id.to_string(),
        SearchCrawlerSettings::default(),
        1,
        true,
    );
    checkpoint.read_origin = HistoryOrigin::LateDecryption;
    checkpoint.commit_limits.max_events = 100;
    let rows_before = metric(HistoryOrigin::LateDecryption, HistoryMetric::SqliteRows);
    let decoded_before = metric(HistoryOrigin::LateDecryption, HistoryMetric::DecodedBodies);
    let commits_before = metric(
        HistoryOrigin::LateDecryption,
        HistoryMetric::WriterCommitBatches,
    );

    let HistoryCrawlPageResult::Success { .. } =
        run_history_crawl_page(session.clone(), AccountWorkScheduler::default(), checkpoint).await
    else {
        panic!("late-decryption reread page should succeed");
    };

    assert!(
        metric(HistoryOrigin::LateDecryption, HistoryMetric::SqliteRows) > rows_before,
        "late-decryption page reads must be attributed to LateDecryption"
    );
    assert!(metric(HistoryOrigin::LateDecryption, HistoryMetric::DecodedBodies) > decoded_before);
    assert!(
        metric(
            HistoryOrigin::LateDecryption,
            HistoryMetric::WriterCommitBatches
        ) > commits_before
    );
}

fn segment_term_files(index_dir: &Path, room_id: &matrix_sdk::ruma::RoomId) -> BTreeSet<String> {
    std::fs::read_dir(index_dir.join(room_id.as_str()))
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            let path = entry.ok()?.path();
            (path.extension().and_then(|ext| ext.to_str()) == Some("term")).then(|| {
                path.file_stem()
                    .and_then(|stem| stem.to_str())
                    .unwrap_or_default()
                    .to_owned()
            })
        })
        .collect()
}

/// #2724 part 4: a repeated crawl of unchanged history performs no index
/// commit and no merge rewrite (work counts, not timing).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn repeated_unchanged_crawl_commits_and_merges_nothing() {
    let room_id = room_id!("!history-unchanged-replay:example.invalid");
    let (server, client, _keyless_session, index_dir, _sdk_dir, _cache_dir) =
        setup_persisted_room(room_id, 400, "unchangedword").await;
    let session = Arc::new(
        MatrixClientSession::from_client_for_testing(
            client.clone(),
            SessionInfo {
                homeserver: server.server().uri(),
                user_id: client.user_id().unwrap().to_string(),
                device_id: client.device_id().unwrap().to_string(),
                authentication_method: SessionAuthenticationMethod::Unknown,
            },
        )
        .with_search_index_store_for_testing(
            index_dir.path(),
            koushi_sdk::MatrixSearchIndexKey::new("synthetic-batch-key"),
        ),
    );

    async fn crawl_to_completion(
        session: &Arc<MatrixClientSession>,
        room_id: &matrix_sdk::ruma::RoomId,
    ) {
        let mut checkpoint = HistoryCrawlCheckpoint::new(
            room_id.to_string(),
            SearchCrawlerSettings::default(),
            1,
            true,
        );
        for _ in 0..20 {
            let HistoryCrawlPageResult::Success {
                checkpoint: next,
                completed,
                ..
            } = run_history_crawl_page(
                session.clone(),
                AccountWorkScheduler::default(),
                checkpoint,
            )
            .await
            else {
                panic!("persisted crawl should succeed");
            };
            checkpoint = next;
            if completed {
                return;
            }
        }
        panic!("persisted crawl did not finish");
    }

    crawl_to_completion(&session, room_id).await;
    let writes_after_first = session
        .search_membership_diagnostics()
        .effective_writes_total;
    assert!(writes_after_first > 0, "first crawl should commit once");
    let record_path = index_dir.path().join(room_id.as_str()).join("meta.json");
    let record_after_first = std::fs::read(&record_path).unwrap();
    let segments_after_first = segment_term_files(index_dir.path(), room_id);
    assert_eq!(segments_after_first.len(), 1);

    let search_before_replay = client.search_index().diagnostics().await;
    let reads_before_replay = koushi_sdk::persisted_event_read_diagnostics(&session)
        .await
        .expect("persisted read diagnostics");
    let membership_before_replay = session.search_membership_diagnostics();

    crawl_to_completion(&session, room_id).await;

    let search_after_replay = client.search_index().diagnostics().await;
    assert_eq!(
        search_after_replay.opened_files_total, search_before_replay.opened_files_total,
        "a replay must not open index component files (no reader or merge writer)"
    );
    assert_eq!(
        search_after_replay.decrypted_bytes_total, search_before_replay.decrypted_bytes_total,
        "a replay must not decrypt index component files (no reader or merge writer)"
    );
    let membership_after_replay = session.search_membership_diagnostics();
    assert_eq!(
        membership_after_replay.effective_writes_total, writes_after_first,
        "a replay of unchanged history must not commit"
    );
    assert_eq!(
        membership_after_replay.effective_writes_total,
        membership_before_replay.effective_writes_total
    );
    assert!(
        membership_after_replay.fast_hits_total > membership_before_replay.fast_hits_total,
        "the replay must resolve its batches through the membership fast path"
    );
    assert_eq!(
        membership_after_replay.fallback_lookups_total,
        membership_before_replay.fallback_lookups_total
    );
    let reads_after_replay = koushi_sdk::persisted_event_read_diagnostics(&session)
        .await
        .expect("persisted read diagnostics");
    let body_rows_replayed = reads_after_replay
        .body_rows_decoded
        .saturating_sub(reads_before_replay.body_rows_decoded);
    assert!(
        body_rows_replayed > 0 && body_rows_replayed <= 400 * 8,
        "replay body decodes must stay bounded by the history read: {body_rows_replayed}"
    );
    let chunk_body_opens_replayed = reads_after_replay
        .chunk_body_opens
        .saturating_sub(reads_before_replay.chunk_body_opens);
    assert!(
        chunk_body_opens_replayed > 0 && chunk_body_opens_replayed <= 400 * 8,
        "replay event-cache body lookups must stay bounded by the history read: {chunk_body_opens_replayed}"
    );
    assert_eq!(
        std::fs::read(&record_path).unwrap(),
        record_after_first,
        "a replay of unchanged history must not rewrite the commit record"
    );
    assert_eq!(
        segment_term_files(index_dir.path(), room_id),
        segments_after_first,
        "a replay of unchanged history must not merge or rewrite segments"
    );

    // The per-call acknowledgement reports no effective commit.
    let page = koushi_sdk::persisted_room_event_page(
        &session,
        room_id.as_str(),
        None,
        100,
        HistoryOrigin::Crawler,
    )
    .await
    .expect("persisted page");
    assert!(!page.events.is_empty());
    assert_eq!(
        koushi_sdk::index_room_events_now_for_origin_committed(
            &session,
            room_id.as_str(),
            page.events,
            HistoryOrigin::Crawler,
        )
        .await,
        Ok(false)
    );

    assert!(
        !count_search_hits(&session, room_id, "token00000")
            .await
            .is_empty()
    );
    assert!(
        !count_search_hits(&session, room_id, "token00398")
            .await
            .is_empty()
    );
}

/// #2724 part 4: replaying a held root must still resolve an unindexed
/// separate edit cached after it, instead of treating the root as an unchanged
/// plain message and leaving the stale pre-edit text searchable.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn replay_of_held_root_picks_up_an_unindexed_cached_edit() {
    use matrix_sdk::deserialized_responses::TimelineEvent;
    use matrix_sdk::ruma::events::room::message::RoomMessageEventContentWithoutRelation;

    let room_id = room_id!("!history-held-root-edit:example.invalid");
    let (_server, client, session, _index_dir, _sdk_dir, _cache_dir) =
        setup_persisted_room(room_id, 20, "staleeditword").await;

    let mut checkpoint = HistoryCrawlCheckpoint::new(
        room_id.to_string(),
        SearchCrawlerSettings::default(),
        1,
        true,
    );
    loop {
        let HistoryCrawlPageResult::Success {
            checkpoint: next,
            completed,
            ..
        } = run_history_crawl_page(session.clone(), AccountWorkScheduler::default(), checkpoint)
            .await
        else {
            panic!("persisted crawl should succeed");
        };
        checkpoint = next;
        if completed {
            break;
        }
    }
    assert!(
        !count_search_hits(&session, room_id, "staleeditword token00000")
            .await
            .is_empty()
    );

    let root_id = event_id!("$hist00000:example.invalid");
    let (room_cache, _handles) = client.event_cache().unwrap().room(room_id).await.unwrap();
    let root = room_cache
        .find_event(root_id)
        .await
        .unwrap()
        .expect("root is cached");
    let factory = EventFactory::new()
        .room(room_id)
        .sender(user_id!("@writer:example.invalid"));
    let edit = TimelineEvent::from_plaintext(
        factory
            .text_msg("* freshseparateword")
            .server_ts(10_000_000_u64)
            .edit(
                root_id,
                RoomMessageEventContentWithoutRelation::text_plain("freshseparateword"),
            )
            .event_id(event_id!("$late-edit:example.invalid"))
            .into_raw_sync(),
    );
    // Save the separate edit into the event cache store without going through
    // the live indexer, as when live indexing lagged or dropped the batch.
    {
        let store = client.event_cache_store().lock().await.unwrap();
        store
            .as_clean()
            .unwrap()
            .save_event(room_id, edit)
            .await
            .unwrap();
    }

    assert_eq!(
        koushi_sdk::index_room_events_now_for_origin_committed(
            &session,
            room_id.as_str(),
            vec![root],
            HistoryOrigin::Crawler,
        )
        .await,
        Ok(true),
        "replaying the held root must resolve its newer cached edit and commit it"
    );
    assert!(
        !count_search_hits(&session, room_id, "freshseparateword")
            .await
            .is_empty()
    );
    let stale_hits = count_search_hits(&session, room_id, "staleeditword").await;
    assert!(
        !stale_hits.iter().any(|id| id.as_str() == root_id.as_str()),
        "the stale pre-edit root document must not stay searchable: {stale_hits:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stable_cursor_validation_does_not_walk_newer_history() {
    use koushi_sdk::{MatrixPersistedEventPageOutcome, persisted_room_event_page_validated};

    let room_id = room_id!("!bounded-cursor:example.invalid");
    for size in [200, 600, 1800] {
        let (_server, _client, session, _index_dir, _sdk_dir, _cache_dir) =
            setup_persisted_room(room_id, size, "bounded cursor").await;
        let head = koushi_sdk::persisted_room_event_page(
            &session,
            room_id.as_str(),
            None,
            size,
            HistoryOrigin::Crawler,
        )
        .await
        .unwrap();
        let tail = head.events.first().unwrap().event_id().unwrap();
        let anchor_index = head.events.len() - 65;
        let anchor = head.events[anchor_index].event_id().unwrap();
        let cursor = head.event_cursors[anchor_index];
        let MatrixPersistedEventPageOutcome::Page(page) = persisted_room_event_page_validated(
            &session,
            room_id.as_str(),
            Some((cursor, anchor.as_str())),
            Some(tail.as_str()),
            1,
            HistoryOrigin::Crawler,
        )
        .await
        .unwrap() else {
            panic!("stable cursor must remain valid");
        };
        assert!(!page.events.is_empty());
        assert_eq!(page.diagnostics.metadata_rows, 0, "history size {size}");
        assert!(page.diagnostics.chain_hops <= 2, "history size {size}");
        assert!(
            page.diagnostics.decoded_bodies <= 128,
            "history size {size}"
        );
    }
}

/// Reproducible synthetic history-origin fixture for #2724 part 1 before numbers.
///
/// Run explicitly with `--ignored --nocapture --test-threads=1`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "explicit #2724 synthetic history-origin counter fixture"]
async fn synthetic_history_origin_counter_fixture() {
    const EVENTS: usize = 600;
    let room_id = room_id!("!history-counter-fixture:example.invalid");
    let (_server, _client, session, index_dir, _sdk_dir, _cache_dir) =
        setup_persisted_room(room_id, EVENTS, "fixtureword").await;

    // Reset after fixture setup so the printed numbers cover only the measured
    // crawl workload.
    koushi_diagnostics::reset_history_metrics();
    let mut checkpoint = HistoryCrawlCheckpoint::new(
        room_id.to_string(),
        SearchCrawlerSettings::default(),
        1,
        true,
    );
    let mut turns = 0usize;
    loop {
        turns += 1;
        assert!(turns <= 20, "fixture crawl did not finish");
        let HistoryCrawlPageResult::Success {
            checkpoint: next,
            completed,
            ..
        } = run_history_crawl_page(session.clone(), AccountWorkScheduler::default(), checkpoint)
            .await
        else {
            panic!("fixture crawl page should succeed");
        };
        checkpoint = next;
        if completed {
            break;
        }
    }
    println!(
        "HISTORY2724 crawl events={EVENTS} turns={turns} index_dir_bytes={}",
        directory_bytes(index_dir.path())
    );
    print_history_origin_summary("crawl");

    // A synthetic visible-timeline hydration and backward scroll over the same
    // persisted room, measured separately.
    koushi_diagnostics::reset_history_metrics();
    let subscription = koushi_sdk::subscribe_room_timeline(&session, room_id.as_str())
        .await
        .expect("timeline subscription");
    let initial = subscription.initial_items().len();
    let handle = subscription.pagination_handle();
    handle
        .paginate_backwards(100)
        .await
        .expect("scroll pagination should succeed");
    assert!(
        metric(HistoryOrigin::Pagination, HistoryMetric::SqliteRows) > 0,
        "scroll should read persisted history"
    );
    println!("HISTORY2724 scroll initial_items={initial}");
    print_history_origin_summary("scroll");
    koushi_diagnostics::reset_history_metrics();
}

/// Longer synthetic history crawl (#2724 part 4): default commit limits over
/// 9,000 events, enough commits to cross the SDK's eight-segment auto-merge
/// threshold before the explicit completion merge.
///
/// Run explicitly with `--ignored --nocapture --test-threads=1`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "explicit #2724 longer synthetic history crawl fixture"]
async fn synthetic_history_origin_long_crawl_fixture() {
    use matrix_sdk::deserialized_responses::TimelineEvent;
    use matrix_sdk::linked_chunk::{ChunkIdentifier, LinkedChunkId, Position, Update};
    use matrix_sdk::ruma::{events::AnySyncTimelineEvent, serde::Raw};

    const EVENTS: usize = 9_000;
    let room_id = room_id!("!history-counter-long:example.invalid");
    let index_dir = tempfile::tempdir().unwrap();
    let sdk_dir = tempfile::tempdir().unwrap();
    let cache_dir = tempfile::tempdir().unwrap();
    let server = MatrixMockServer::new().await;
    let store = matrix_sdk::search_index::SearchIndexStoreKind::encrypted_directory_ngram(
        index_dir.path().to_owned(),
        "synthetic-long-key".into(),
        2,
        4,
    )
    .unwrap();
    let client = server
        .client_builder()
        .on_builder(|builder| {
            builder
                .sqlite_store_with_cache_path(
                    sdk_dir.path(),
                    cache_dir.path(),
                    Some("synthetic-sdk-key"),
                )
                .search_index_store(store)
        })
        .build()
        .await;
    server
        .mock_sync()
        .ok_and_run(&client, |builder| {
            builder.add_joined_room(JoinedRoomBuilder::new(room_id));
        })
        .await;
    {
        let cache_store = client.event_cache_store().lock().await.unwrap();
        let guard = cache_store.as_clean().unwrap();
        guard
            .handle_linked_chunk_updates(LinkedChunkId::Room(room_id), vec![Update::Clear])
            .await
            .unwrap();
        let mut prev_chunk: Option<ChunkIdentifier> = None;
        let mut chunk_seq = 0u64;
        let mut idx = 0usize;
        while idx < EVENTS {
            let end = (idx + 100).min(EVENTS);
            let mut items = Vec::with_capacity(end - idx);
            for n in idx..end {
                let event_id = format!("$long{n:05}:example.invalid");
                let raw: Raw<AnySyncTimelineEvent> = serde_json::from_value(serde_json::json!({
                    "type": "m.room.message",
                    "event_id": event_id,
                    "sender": "@writer:example.invalid",
                    "origin_server_ts": (n + 1) as u64 * 1000,
                    "content": {
                        "msgtype": "m.text",
                        "body": format!("longfixtureword token{n:05}")
                    }
                }))
                .unwrap();
                items.push(TimelineEvent::from_plaintext(raw));
            }
            let chunk_id = ChunkIdentifier::new(chunk_seq);
            guard
                .handle_linked_chunk_updates(
                    LinkedChunkId::Room(room_id),
                    vec![
                        Update::NewItemsChunk {
                            previous: prev_chunk,
                            new: chunk_id,
                            next: None,
                        },
                        Update::PushItems {
                            at: Position::new(chunk_id, 0),
                            items,
                        },
                    ],
                )
                .await
                .unwrap();
            prev_chunk = Some(chunk_id);
            chunk_seq += 1;
            idx = end;
        }
    }
    let session = indexed_session_for(&client, &server, index_dir.path());

    let run_crawl = |label: &'static str| {
        let session = session.clone();
        let index_dir = &index_dir;
        async move {
            koushi_diagnostics::reset_history_metrics();
            let wall_started = std::time::Instant::now();
            let cpu_started = koushi_diagnostics::process_cpu_nanos();
            let mut checkpoint = HistoryCrawlCheckpoint::new(
                room_id.to_string(),
                SearchCrawlerSettings::default(),
                1,
                true,
            );
            let mut turns = 0usize;
            let mut max_segments = 0usize;
            loop {
                turns += 1;
                assert!(turns <= 40, "long fixture crawl did not finish");
                let HistoryCrawlPageResult::Success {
                    checkpoint: next,
                    completed,
                    ..
                } = run_history_crawl_page(
                    session.clone(),
                    AccountWorkScheduler::default(),
                    checkpoint,
                )
                .await
                else {
                    panic!("long fixture crawl page should succeed");
                };
                let segments = std::fs::read_dir(index_dir.path().join(room_id.as_str()))
                    .into_iter()
                    .flatten()
                    .filter_map(Result::ok)
                    .filter(|entry| {
                        entry.path().extension().and_then(|ext| ext.to_str()) == Some("term")
                    })
                    .count();
                max_segments = max_segments.max(segments);
                checkpoint = next;
                if completed {
                    break;
                }
            }
            let segments = std::fs::read_dir(index_dir.path().join(room_id.as_str()))
                .into_iter()
                .flatten()
                .filter_map(Result::ok)
                .filter(|entry| {
                    entry.path().extension().and_then(|ext| ext.to_str()) == Some("term")
                })
                .count();
            println!(
                "HISTORY2724 {label} events={EVENTS} turns={turns} max_segments={max_segments} final_segments={segments} wall_ms={} cpu_ms={} index_dir_bytes={}",
                wall_started.elapsed().as_millis(),
                koushi_diagnostics::process_cpu_nanos().saturating_sub(cpu_started) / 1_000_000,
                directory_bytes(index_dir.path())
            );
            print_history_origin_summary(label);
        }
    };
    run_crawl("long-first").await;
    run_crawl("long-repeat").await;
    koushi_diagnostics::reset_history_metrics();
}

fn directory_bytes(path: &std::path::Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(path) else {
        return 0;
    };
    entries
        .filter_map(Result::ok)
        .map(|entry| {
            let Ok(meta) = entry.metadata() else {
                return 0;
            };
            if meta.is_dir() {
                directory_bytes(&entry.path())
            } else {
                meta.len()
            }
        })
        .sum()
}

/// A retry at an unchanged gap must not read the older SQLite bodies just
/// to discard them. Exercise both top-of-room and validated anchor reads.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn crawler_stops_decoding_at_the_first_persisted_gap() {
    use koushi_sdk::{MatrixPersistedEventPageOutcome, persisted_room_event_page_validated};

    for older in [100, 1_000] {
        let room_id = room_id!("!gap-budget:example.invalid");
        let (server, client, session, _index, _sdk, _cache) =
            setup_persisted_room(room_id, older, "older").await;
        let f = EventFactory::new()
            .room(room_id)
            .sender(user_id!("@writer:example.invalid"));
        let anchor = event_id!("$after-gap:example.invalid");
        server
            .mock_sync()
            .ok_and_run(&client, |builder| {
                builder.add_joined_room(
                    JoinedRoomBuilder::new(room_id)
                        .set_timeline_limited()
                        .set_timeline_prev_batch("unresolved-gap")
                        .add_timeline_event(f.text_msg("aftergap").event_id(anchor)),
                );
            })
            .await;

        // A general walk must still see the older data. This also proves
        // that the fixture actually has a gap with bodies behind it.
        let full = koushi_sdk::persisted_room_event_page(
            &session,
            room_id.as_str(),
            None,
            older + 2,
            HistoryOrigin::Crawler,
        )
        .await
        .unwrap();
        assert_eq!(full.gap_at, Some(1));
        assert!(full.gap_position.is_some());
        assert_eq!(full.events.len(), older + 1);
        assert!(full.diagnostics.sqlite_bytes > 0);

        let read = |cursor| {
            persisted_room_event_page_validated(
                &session,
                room_id.as_str(),
                cursor,
                None,
                older + 2,
                HistoryOrigin::Crawler,
            )
        };
        let MatrixPersistedEventPageOutcome::Page(first) = read(None).await.unwrap() else {
            panic!("expected the contiguous prefix");
        };
        let cursor = first.event_cursors[0];
        for _ in 0..2 {
            let MatrixPersistedEventPageOutcome::Page(retry) =
                read(Some((cursor, anchor.as_str()))).await.unwrap()
            else {
                panic!("the committed anchor must remain valid");
            };
            assert_eq!(retry.gap_at, Some(0));
            assert!(retry.gap_position == full.gap_position);
            assert_eq!(retry.diagnostics.decoded_bodies, 0);
            assert_eq!(retry.diagnostics.sqlite_bytes, 0);
            assert!(retry.events.is_empty() && retry.event_cursors.is_empty());
        }
        assert_eq!(first.events.len(), 1);
        assert_eq!(first.events[0].event_id(), Some(anchor));
        assert_eq!(first.event_cursors.len(), 1);
        assert_eq!(first.gap_at, Some(1));
        assert!(first.gap_position == full.gap_position);
        assert_eq!(first.diagnostics.decoded_bodies, 1);
    }
}
