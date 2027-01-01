use std::collections::BTreeSet;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use super::*;

fn segment_ids_on_disk(index_dir: &Path, room_id: &matrix_sdk::ruma::RoomId) -> BTreeSet<String> {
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

fn dir_size_bytes(path: &Path) -> u64 {
    std::fs::read_dir(path)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .map(|entry| {
            let entry_path = entry.path();
            if entry_path.is_dir() {
                dir_size_bytes(&entry_path)
            } else {
                entry.metadata().map_or(0, |meta| meta.len())
            }
        })
        .sum()
}

/// The index's commit record. Every Tantivy commit, an empty one included,
/// rewrites it (under a fresh nonce), so an unchanged record means no commit.
fn commit_record(index_dir: &Path, room_id: &matrix_sdk::ruma::RoomId) -> Vec<u8> {
    std::fs::read(index_dir.join(room_id.as_str()).join("meta.json")).unwrap()
}

/// Run one room's history crawl to completion, returning its commit count.
async fn crawl_counting_commits(
    session: &Arc<MatrixClientSession>,
    index_dir: &Path,
    room_id: &matrix_sdk::ruma::RoomId,
) -> usize {
    let mut checkpoint = HistoryCrawlCheckpoint::new(
        room_id.to_string(),
        SearchCrawlerSettings::default(),
        1,
        true,
    );
    checkpoint.commit_limits.max_events = 100;
    let record = || std::fs::read(index_dir.join(room_id.as_str()).join("meta.json")).ok();
    let mut commits = 0;
    for _ in 0..20 {
        let before = record();
        let result =
            run_history_crawl_page(session.clone(), AccountWorkScheduler::default(), checkpoint)
                .await;
        let HistoryCrawlPageResult::Success {
            checkpoint: next,
            completed,
            ..
        } = result
        else {
            panic!("the persisted walk should succeed");
        };
        commits += usize::from(record() != before);
        if completed {
            return commits;
        }
        checkpoint = next;
    }
    panic!("the crawl did not complete");
}

/// #2688: replaying a whole room (a cold replay from the newest event, with far
/// more roots than the SDK's 256 receipts) writes each document version once.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn replayed_history_after_receipt_eviction_commits_nothing() {
    let room_id = room_id!("!replay-commits:example.invalid");
    let (server, client, session, index_dir, _sdk_dir, _cache_dir) =
        setup_persisted_room(room_id, 600, "replayword").await;
    let f = EventFactory::new()
        .room(room_id)
        .sender(user_id!("@writer:example.invalid"));
    server
        .mock_sync()
        .ok_and_run(&client, |builder| {
            builder.add_joined_room(
                JoinedRoomBuilder::new(room_id)
                    .add_timeline_event(
                        f.text_msg("* editedreplayword")
                            .edit(
                                event_id!("$hist00010:example.invalid"),
                                matrix_sdk::ruma::events::room::message::RoomMessageEventContentWithoutRelation::text_plain("editedreplayword"),
                            )
                            .event_id(event_id!("$replay-edit:example.invalid")),
                    )
                    .add_timeline_event(
                        f.redaction(event_id!("$hist00020:example.invalid"))
                            .event_id(event_id!("$replay-redaction:example.invalid")),
                    ),
            );
        })
        .await;
    tokio::time::timeout(Duration::from_secs(20), async {
        while count_search_hits(&session, room_id, "editedreplayword")
            .await
            .is_empty()
        {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("SDK subscriber indexes the synced edit");

    assert!(crawl_counting_commits(&session, index_dir.path(), room_id).await > 0);
    assert_eq!(
        crawl_counting_commits(&session, index_dir.path(), room_id).await,
        0,
        "a replay of unchanged history must not commit"
    );
    assert_eq!(
        count_search_hits(&session, room_id, "editedreplayword")
            .await
            .len(),
        1
    );
    assert!(
        count_search_hits(&session, room_id, "token00020")
            .await
            .is_empty()
    );
}

/// #2688: a replacement known only through its root's bundle is written once,
/// and neither receipt eviction nor a restart writes it again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn replayed_bundled_replacement_commits_nothing_after_eviction_and_restart() {
    use matrix_sdk::ruma::events::room::message::RoomMessageEventContentWithoutRelation;

    let room_id = room_id!("!bundle-replay:example.invalid");
    // More roots than the SDK's 256 receipts.
    let (server, client, session, index_dir, sdk_dir, cache_dir) =
        setup_persisted_room(room_id, 600, "bundleword").await;
    let root = event_id!("$bundle-root:example.invalid");
    let edit = event_id!("$bundle-edit:example.invalid");
    let f = EventFactory::new()
        .room(room_id)
        .sender(user_id!("@writer:example.invalid"));
    server
        .mock_sync()
        .ok_and_run(&client, |builder| {
            builder.add_joined_room(
                JoinedRoomBuilder::new(room_id).add_timeline_event(
                    f.text_msg("originalneedle")
                        .server_ts(50_u64)
                        .event_id(root)
                        .with_bundled_edit(
                            f.text_msg("* currentneedle")
                                .server_ts(100_u64)
                                .event_id(edit)
                                .edit(
                                    root,
                                    RoomMessageEventContentWithoutRelation::text_plain(
                                        "currentneedle",
                                    ),
                                ),
                        ),
                ),
            );
        })
        .await;
    tokio::time::timeout(Duration::from_secs(20), async {
        while count_search_hits(&session, room_id, "currentneedle")
            .await
            .is_empty()
        {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("SDK subscriber indexes the bundled replacement");
    {
        let (cache, _handles) = client.event_cache().unwrap().room(room_id).await.unwrap();
        assert!(
            cache.find_event(edit).await.unwrap().is_none(),
            "the replacement must start out bundle-only"
        );
    }

    assert!(crawl_counting_commits(&session, index_dir.path(), room_id).await > 0);
    let committed = commit_record(index_dir.path(), room_id);
    assert_eq!(
        crawl_counting_commits(&session, index_dir.path(), room_id).await,
        0,
        "a replay after receipt eviction must not commit"
    );
    assert_eq!(commit_record(index_dir.path(), room_id), committed);

    drop(session);
    drop(client);
    let store = matrix_sdk::search_index::SearchIndexStoreKind::encrypted_directory_ngram(
        index_dir.path().to_owned(),
        "synthetic-batch-key".into(),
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
    let session = indexed_session_for(&client, &server, index_dir.path());

    assert_eq!(
        crawl_counting_commits(&session, index_dir.path(), room_id).await,
        0,
        "a cold replay must not commit"
    );
    assert_eq!(commit_record(index_dir.path(), room_id), committed);
    assert_eq!(
        count_search_hits(&session, room_id, "currentneedle")
            .await
            .len(),
        1
    );
    assert!(
        count_search_hits(&session, room_id, "originalneedle")
            .await
            .is_empty()
    );
    let resolved = client
        .get_room(room_id)
        .unwrap()
        .resolve_cached_message(root)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(resolved.current_event_id, edit);
}

/// Deterministic injectable clock that advances by `step_ms` on every `now()`
/// call after the initial timestamp.
struct SteppingFakeClock {
    current_ms: AtomicU64,
    step_ms: u64,
    calls: AtomicU64,
}

impl SteppingFakeClock {
    fn new(step_ms: u64) -> Self {
        Self {
            current_ms: AtomicU64::new(0),
            step_ms,
            calls: AtomicU64::new(0),
        }
    }
}

impl CrawlClock for SteppingFakeClock {
    fn now(&self) -> Duration {
        let call = self.calls.fetch_add(1, Ordering::Relaxed);
        if call == 0 {
            Duration::from_millis(self.current_ms.load(Ordering::Relaxed))
        } else {
            let next = self.current_ms.fetch_add(self.step_ms, Ordering::Relaxed) + self.step_ms;
            Duration::from_millis(next)
        }
    }
}

pub(crate) async fn setup_persisted_room(
    room_id: &matrix_sdk::ruma::RoomId,
    total_events: usize,
    payload_prefix: &str,
) -> (
    MatrixMockServer,
    matrix_sdk::Client,
    Arc<MatrixClientSession>,
    tempfile::TempDir,
    tempfile::TempDir,
    tempfile::TempDir,
) {
    let store = |directory: &Path| {
        matrix_sdk::search_index::SearchIndexStoreKind::encrypted_directory_ngram(
            directory.to_owned(),
            "synthetic-batch-key".into(),
            2,
            4,
        )
        .unwrap()
    };
    setup_persisted_room_in(room_id, total_events, payload_prefix, store).await
}

/// [`setup_persisted_room`] with the kind of index store chosen by the test.
async fn setup_persisted_room_in(
    room_id: &matrix_sdk::ruma::RoomId,
    total_events: usize,
    payload_prefix: &str,
    store: impl FnOnce(&Path) -> matrix_sdk::search_index::SearchIndexStoreKind,
) -> (
    MatrixMockServer,
    matrix_sdk::Client,
    Arc<MatrixClientSession>,
    tempfile::TempDir,
    tempfile::TempDir,
    tempfile::TempDir,
) {
    let server = MatrixMockServer::new().await;
    let index_dir = tempfile::tempdir().unwrap();
    let sdk_dir = tempfile::tempdir().unwrap();
    let cache_dir = tempfile::tempdir().unwrap();
    let store = store(index_dir.path());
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

    let f = EventFactory::new()
        .room(room_id)
        .sender(user_id!("@writer:example.invalid"));

    let fetched = (0..total_events.saturating_sub(1))
        .rev()
        .map(|n| {
            let id =
                matrix_sdk::ruma::OwnedEventId::try_from(format!("$hist{n:05}:example.invalid"))
                    .unwrap();
            f.text_msg(format!("{payload_prefix} token{n:05}"))
                .event_id(&id)
        })
        .collect::<Vec<_>>();
    server
        .mock_sync()
        .ok_and_run(&client, |builder| {
            builder.add_joined_room(
                JoinedRoomBuilder::new(room_id)
                    .set_timeline_limited()
                    .set_timeline_prev_batch("batch-prev")
                    .add_timeline_event(
                        f.text_msg(format!("{payload_prefix} newest"))
                            .event_id(event_id!("$hist-newest:example.invalid")),
                    ),
            );
        })
        .await;
    server
        .mock_room_messages()
        .match_from("batch-prev")
        .ok(RoomMessagesResponseTemplate::default().events(fetched))
        .mock_once()
        .mount()
        .await;

    let (room_cache, _drop_handles) = client.event_cache().unwrap().room(room_id).await.unwrap();
    let outcome = room_cache
        .pagination()
        .run_backwards_once(total_events as u16)
        .await
        .unwrap();
    assert!(outcome.reached_start);

    // Release the room's resident window so older chunks live in SQLite (not
    // hydrated in memory), matching a freshly restarted or inactive room.
    let (_events, subscriber) = room_cache.subscribe().await.unwrap();
    drop(subscriber);
    for _ in 0..100 {
        let diag = client.event_cache().unwrap().memory_diagnostics().await;
        if diag.events < total_events as u64 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    // Wait deterministically for the SDK background search task to finish
    // committing the paginated setup events before clearing the index, so it
    // cannot commit behind the crawler's back during the test.
    let session = indexed_session_for(&client, &server, index_dir.path());
    if total_events > 1 {
        tokio::time::timeout(Duration::from_secs(20), async {
            while count_search_hits(&session, room_id, "token00000")
                .await
                .is_empty()
            {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("SDK search_indexing_task should finish setup indexing before clear");
    }
    client.search_index().clear().await.unwrap();
    assert!(segment_ids_on_disk(index_dir.path(), room_id).is_empty());

    (server, client, session, index_dir, sdk_dir, cache_dir)
}

pub(super) async fn persisted_reads(
    session: &MatrixClientSession,
) -> koushi_sdk::MatrixPersistedEventReadDiagnostics {
    koushi_sdk::persisted_event_read_diagnostics(session)
        .await
        .unwrap()
}

pub(crate) async fn count_search_hits(
    session: &MatrixClientSession,
    room_id: &matrix_sdk::ruma::RoomId,
    query: &str,
) -> Vec<String> {
    let Some(room) = session.client().get_room(room_id) else {
        return Vec::new();
    };
    room.search_literal_page(query, 50, None)
        .await
        .unwrap()
        .into_iter()
        .map(|cursor| cursor.event_id.to_string())
        .collect()
}

/// #2688: crawling a multi-page room from persisted history must group bounded
/// fetch pages into fewer local index transactions instead of committing every
/// 100-event fetch page separately.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn persisted_history_crawl_batches_multiple_pages_into_one_commit() {
    const TOTAL_EVENTS: usize = 600;
    let room_id = room_id!("!batch-history:example.invalid");
    let (_server, _client, session, index_dir, _sdk_dir, _cache_dir) =
        setup_persisted_room(room_id, TOTAL_EVENTS, "history payload").await;

    let mut current = HistoryCrawlCheckpoint::new(
        room_id.to_string(),
        SearchCrawlerSettings::default(),
        1,
        true,
    );
    let mut commits_observed = 0usize;
    let mut crawl_turns = 0usize;
    let mut before_segments = segment_ids_on_disk(index_dir.path(), room_id);
    loop {
        crawl_turns += 1;
        assert!(crawl_turns <= 20, "crawl did not finish within 20 turns");
        let HistoryCrawlPageResult::Success {
            checkpoint,
            completed,
            ..
        } = run_history_crawl_page(session.clone(), AccountWorkScheduler::default(), current).await
        else {
            panic!("persisted history crawl should succeed");
        };
        let after_segments = segment_ids_on_disk(index_dir.path(), room_id);
        if after_segments != before_segments {
            commits_observed += 1;
            before_segments = after_segments;
        }
        current = checkpoint;
        if completed {
            break;
        }
    }

    assert_eq!(
        commits_observed, 1,
        "600 persisted events (5 chunks / 6 pages of 100) should batch into 1 index commit, observed {commits_observed} commits across {crawl_turns} turns"
    );
    assert_eq!(segment_ids_on_disk(index_dir.path(), room_id).len(), 1);

    for needle in ["token00000", "token00598", "newest"] {
        assert!(
            !count_search_hits(&session, room_id, needle)
                .await
                .is_empty(),
            "expected search hit for {needle} after batched history crawl"
        );
    }
}

/// #2688: each batch cap (event count, estimated bytes, and elapsed time via an
/// injectable clock) independently bounds a commit group while still fetching
/// bounded pages.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn history_batch_caps_by_event_count_estimated_bytes_and_injectable_clock() {
    const TOTAL_EVENTS: usize = 600;
    let room_id = room_id!("!batch-caps:example.invalid");
    let (_server, client, session, index_dir, _sdk_dir, _cache_dir) =
        setup_persisted_room(room_id, TOTAL_EVENTS, "capcheck payload").await;

    // 1. Event-count cap: 250 events per commit over 600 events -> 2-3 turns,
    // strictly more than 1 (proving the cap fires) and strictly fewer than 5
    // (proving multiple 100-event fetch pages were grouped per commit).
    let mut checkpoint = HistoryCrawlCheckpoint::new(
        room_id.to_string(),
        SearchCrawlerSettings::default(),
        1,
        true,
    );
    checkpoint.commit_limits = HistoryCommitLimits {
        max_events: 250,
        max_bytes: usize::MAX,
        max_elapsed: Duration::from_secs(3600),
        ..HistoryCommitLimits::default()
    };
    let mut turns = 0usize;
    let mut commits = 0usize;
    let mut before = segment_ids_on_disk(index_dir.path(), room_id);
    loop {
        turns += 1;
        let HistoryCrawlPageResult::Success {
            checkpoint: next,
            completed,
            ..
        } = run_history_crawl_page(session.clone(), AccountWorkScheduler::default(), checkpoint)
            .await
        else {
            panic!("event-count capped crawl should succeed");
        };
        let after = segment_ids_on_disk(index_dir.path(), room_id);
        if after != before {
            commits += 1;
            before = after;
        }
        checkpoint = next;
        if completed {
            break;
        }
    }
    assert!(
        (2..=3).contains(&turns),
        "250-event cap over 600 events should take 2-3 turns, got {turns}"
    );
    assert_eq!(commits, turns, "each non-empty turn should commit once");
    assert_eq!(
        segment_ids_on_disk(index_dir.path(), room_id).len(),
        1,
        "room completion still merges into 1 segment"
    );

    // 2. Estimated-bytes cap: small byte ceiling forces flush after ~1-2 pages
    // even when max_events and max_elapsed are huge.
    client.search_index().clear().await.unwrap();
    let mut checkpoint = HistoryCrawlCheckpoint::new(
        room_id.to_string(),
        SearchCrawlerSettings::default(),
        1,
        true,
    );
    checkpoint.commit_limits = HistoryCommitLimits {
        max_events: 100_000,
        max_bytes: 30_000,
        max_elapsed: Duration::from_secs(3600),
        ..HistoryCommitLimits::default()
    };
    let mut byte_turns = 0usize;
    loop {
        byte_turns += 1;
        let HistoryCrawlPageResult::Success {
            checkpoint: next,
            completed,
            ..
        } = run_history_crawl_page(session.clone(), AccountWorkScheduler::default(), checkpoint)
            .await
        else {
            panic!("byte-capped crawl should succeed");
        };
        checkpoint = next;
        if completed {
            break;
        }
    }
    assert!(
        byte_turns >= 2,
        "30 KB estimated-byte cap over 600 JSON events must split into >= 2 commits, got {byte_turns}"
    );
    assert_eq!(segment_ids_on_disk(index_dir.path(), room_id).len(), 1);

    // 3. Elapsed-time cap via deterministic injectable clock (zero real sleeps):
    // clock advances 1000ms per check; max_elapsed = 1500ms flushes every 2 pages.
    client.search_index().clear().await.unwrap();
    let mut checkpoint = HistoryCrawlCheckpoint::new(
        room_id.to_string(),
        SearchCrawlerSettings::default(),
        1,
        true,
    );
    checkpoint.commit_limits = HistoryCommitLimits {
        max_events: 100_000,
        max_bytes: usize::MAX,
        max_elapsed: Duration::from_millis(1_500),
        ..HistoryCommitLimits::default()
    };
    checkpoint.clock = Some(Arc::new(SteppingFakeClock::new(1_000)));
    let mut clock_turns = 0usize;
    loop {
        clock_turns += 1;
        let HistoryCrawlPageResult::Success {
            checkpoint: next,
            completed,
            ..
        } = run_history_crawl_page(session.clone(), AccountWorkScheduler::default(), checkpoint)
            .await
        else {
            panic!("clock-capped crawl should succeed");
        };
        checkpoint = next;
        if completed {
            break;
        }
    }
    assert!(
        (2..=4).contains(&clock_turns),
        "1500ms clock cap with 1000ms/page fake clock should take 2-4 turns over 5 chunks, got {clock_turns}"
    );
    assert_eq!(segment_ids_on_disk(index_dir.path(), room_id).len(), 1);
    assert!(
        !count_search_hits(&session, room_id, "token00000")
            .await
            .is_empty()
    );
}

/// #2688: count and 2 MiB byte caps must bound what is actually committed (the
/// first N entries of a page), NOT what was scanned. Excess entries carry over
/// to the next batch with no skips or duplicates, and non-indexable scanned
/// events must not trip the 2 MiB commit cap.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn commit_count_and_two_mib_byte_caps_bound_committed_entries_not_scanned() {
    use matrix_sdk::deserialized_responses::TimelineEvent;
    use matrix_sdk::linked_chunk::{ChunkIdentifier, LinkedChunkId, Position, Update};

    let server = MatrixMockServer::new().await;
    let index_dir = tempfile::tempdir().unwrap();
    let sdk_dir = tempfile::tempdir().unwrap();
    let cache_dir = tempfile::tempdir().unwrap();
    let store_kind = matrix_sdk::search_index::SearchIndexStoreKind::encrypted_directory_ngram(
        index_dir.path().to_owned(),
        "synthetic-cap-exact-key".into(),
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
                .search_index_store(store_kind)
        })
        .build()
        .await;

    // --- Part 1: Exact count cap inside ONE 100-event persisted chunk ---
    let count_room = room_id!("!cap-count-exact:example.invalid");
    server.sync_joined_room(&client, count_room).await;
    let f = EventFactory::new()
        .room(count_room)
        .sender(user_id!("@writer:example.invalid"));
    let count_items = (0..100)
        .map(|n| {
            let id =
                matrix_sdk::ruma::OwnedEventId::try_from(format!("$cnt{n:03}:example.invalid"))
                    .unwrap();
            TimelineEvent::from_plaintext(
                f.text_msg(format!("countcap item{n:03}"))
                    .event_id(&id)
                    .into_raw(),
            )
        })
        .collect::<Vec<_>>();
    {
        let cache_store = client.event_cache_store().lock().await.unwrap();
        let guard = cache_store.as_clean().unwrap();
        let chunk_id = ChunkIdentifier::new(0);
        guard
            .handle_linked_chunk_updates(
                LinkedChunkId::Room(count_room),
                vec![
                    Update::Clear,
                    Update::NewItemsChunk {
                        previous: None,
                        new: chunk_id,
                        next: None,
                    },
                    Update::PushItems {
                        at: Position::new(chunk_id, 0),
                        items: count_items,
                    },
                ],
            )
            .await
            .unwrap();
    }

    let session = indexed_session_for(&client, &server, index_dir.path());
    let mut cp = HistoryCrawlCheckpoint::new(
        count_room.to_string(),
        SearchCrawlerSettings::default(),
        1,
        true,
    );
    cp.commit_limits = HistoryCommitLimits {
        max_events: 30,
        max_bytes: usize::MAX,
        max_elapsed: Duration::from_secs(3600),
        ..HistoryCommitLimits::default()
    };

    let mut per_batch_counts = Vec::new();
    let mut all_upserted = Vec::new();
    let mut decoded_rows_per_batch = Vec::new();
    let mut bounded_opens_per_batch = Vec::new();
    let mut bounded_rows_per_batch = Vec::new();
    let mut reads = persisted_reads(&session).await;
    loop {
        let HistoryCrawlPageResult::Success {
            checkpoint: next,
            messages,
            completed,
            ..
        } = run_history_crawl_page(session.clone(), AccountWorkScheduler::default(), cp).await
        else {
            panic!("exact count-capped crawl should succeed");
        };
        let after_reads = persisted_reads(&session).await;
        decoded_rows_per_batch.push(after_reads.body_rows_decoded - reads.body_rows_decoded);
        bounded_opens_per_batch
            .push(after_reads.bounded_chunk_body_opens - reads.bounded_chunk_body_opens);
        bounded_rows_per_batch
            .push(after_reads.bounded_body_rows_decoded - reads.bounded_body_rows_decoded);
        reads = after_reads;
        per_batch_counts.push(messages.len());
        all_upserted.extend(upserted_ids(&messages).into_iter().map(str::to_owned));
        if per_batch_counts.len() == 1 {
            assert!(!completed);
            assert!(
                !count_search_hits(&session, count_room, "item099")
                    .await
                    .is_empty()
            );
            assert!(
                !count_search_hits(&session, count_room, "item070")
                    .await
                    .is_empty()
            );
            assert!(
                count_search_hits(&session, count_room, "item069")
                    .await
                    .is_empty(),
                "entries beyond the first 30 must wait for the next batch"
            );
        }
        cp = next;
        if completed {
            break;
        }
    }
    assert_eq!(
        per_batch_counts,
        vec![30, 30, 30, 10],
        "100-event chunk with max_events=30 must commit strictly 30, 30, 30, 10"
    );
    assert_eq!(
        decoded_rows_per_batch,
        vec![100, 70, 40, 10],
        "resuming inside a 100-event chunk must decode only positions older than the anchor"
    );
    assert_eq!(
        bounded_opens_per_batch,
        vec![0, 1, 1, 1],
        "each mid-chunk resume uses one position-bounded chunk open"
    );
    assert_eq!(
        bounded_rows_per_batch,
        vec![0, 70, 40, 10],
        "bounded opens decode exactly the older rows"
    );
    assert_eq!(cp.processed, 100);
    assert_eq!(cp.indexed, 100);
    let unique_upserted: BTreeSet<String> = all_upserted.iter().cloned().collect();
    assert_eq!(unique_upserted.len(), 100);
    assert!(
        !count_search_hits(&session, count_room, "item000")
            .await
            .is_empty()
    );

    // --- Part 2: Exact 2 MiB byte cap on committed entries, ignoring scanned
    //     non-indexable events (state events) ---
    let byte_room = room_id!("!cap-2mib-exact:example.invalid");
    server.sync_joined_room(&client, byte_room).await;
    let fb = EventFactory::new()
        .room(byte_room)
        .sender(user_id!("@writer:example.invalid"));
    let big_pad = "x".repeat(60_000);
    // Stored oldest-first inside one chunk:
    // - indices 0..60: 60 indexable messages (~60 KiB each => ~3.6 MiB total)
    // - indices 60..110: 50 non-indexable state events (~60 KiB each => ~3 MiB
    //   scanned FIRST when walking newest-first!)
    let mut byte_items = Vec::with_capacity(110);
    let mut single_msg_json_len = 0usize;
    for n in 0..60 {
        let id = matrix_sdk::ruma::OwnedEventId::try_from(format!("$bigmsg{n:03}:example.invalid"))
            .unwrap();
        let ev = TimelineEvent::from_plaintext(
            fb.text_msg(format!("twomib{n:03} {big_pad}"))
                .event_id(&id)
                .into_raw(),
        );
        single_msg_json_len = ev.kind.raw().json().get().len();
        byte_items.push(ev);
    }
    for n in 0..50 {
        let id =
            matrix_sdk::ruma::OwnedEventId::try_from(format!("$bigstate{n:03}:example.invalid"))
                .unwrap();
        byte_items.push(TimelineEvent::from_plaintext(
            fb.room_topic(format!("topic{n:03} {big_pad}"))
                .event_id(&id)
                .into_raw(),
        ));
    }
    let expected_first_batch_max = DEFAULT_HISTORY_COMMIT_MAX_BYTES / single_msg_json_len;
    assert!(
        expected_first_batch_max > 0 && expected_first_batch_max < 60,
        "fixture must span > 2 MiB across 60 messages (fit {expected_first_batch_max})"
    );
    {
        let cache_store = client.event_cache_store().lock().await.unwrap();
        let guard = cache_store.as_clean().unwrap();
        let chunk_id = ChunkIdentifier::new(0);
        guard
            .handle_linked_chunk_updates(
                LinkedChunkId::Room(byte_room),
                vec![
                    Update::Clear,
                    Update::NewItemsChunk {
                        previous: None,
                        new: chunk_id,
                        next: None,
                    },
                    Update::PushItems {
                        at: Position::new(chunk_id, 0),
                        items: byte_items,
                    },
                ],
            )
            .await
            .unwrap();
    }

    let mut cp = HistoryCrawlCheckpoint::new(
        byte_room.to_string(),
        SearchCrawlerSettings::default(),
        1,
        true,
    );
    cp.commit_limits = HistoryCommitLimits {
        max_events: DEFAULT_HISTORY_COMMIT_MAX_EVENTS,
        max_bytes: DEFAULT_HISTORY_COMMIT_MAX_BYTES,
        max_elapsed: Duration::from_secs(3600),
        ..HistoryCommitLimits::default()
    };

    let mut byte_batch_counts = Vec::new();
    let mut byte_upserted = Vec::new();
    loop {
        let HistoryCrawlPageResult::Success {
            checkpoint: next,
            messages,
            completed,
            ..
        } = run_history_crawl_page(session.clone(), AccountWorkScheduler::default(), cp).await
        else {
            panic!("2 MiB byte-capped crawl should succeed");
        };
        let committed_in_batch = messages.len();
        assert!(
            committed_in_batch * single_msg_json_len <= DEFAULT_HISTORY_COMMIT_MAX_BYTES,
            "committed bytes in batch ({}) must not exceed 2 MiB ({})",
            committed_in_batch * single_msg_json_len,
            DEFAULT_HISTORY_COMMIT_MAX_BYTES
        );
        byte_batch_counts.push(committed_in_batch);
        byte_upserted.extend(upserted_ids(&messages).into_iter().map(str::to_owned));
        cp = next;
        if completed {
            break;
        }
    }
    assert_eq!(
        byte_batch_counts,
        vec![expected_first_batch_max, 60 - expected_first_batch_max],
        "50 state events (~3 MiB scanned) must not trip the 2 MiB cap, and committed messages must split strictly at 2 MiB"
    );
    assert_eq!(cp.processed, 110);
    assert_eq!(cp.indexed, 60);
    assert_eq!(byte_upserted.len(), 60);
    for needle in ["twomib000", "twomib059"] {
        assert!(
            !count_search_hits(&session, byte_room, needle)
                .await
                .is_empty(),
            "message {needle} must be searchable after 2 MiB batched commits"
        );
    }
}

/// #2783: a sparse chunk keeps stored positions with holes; resuming inside it
/// must use the actual persisted position rather than a dense item count, and
/// an empty older range must continue to the previous chunk without repeating
/// newer events.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn resume_inside_sparse_chunk_reads_older_positions_and_handles_empty_range() {
    use matrix_sdk::deserialized_responses::TimelineEvent;
    use matrix_sdk::linked_chunk::{ChunkIdentifier, LinkedChunkId, Position, Update};

    let server = MatrixMockServer::new().await;
    let index_dir = tempfile::tempdir().unwrap();
    let sdk_dir = tempfile::tempdir().unwrap();
    let cache_dir = tempfile::tempdir().unwrap();
    let store_kind = matrix_sdk::search_index::SearchIndexStoreKind::encrypted_directory_ngram(
        index_dir.path().to_owned(),
        "synthetic-sparse-key".into(),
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
                .search_index_store(store_kind)
        })
        .build()
        .await;

    let sparse_room = room_id!("!sparse-resume:example.invalid");
    server.sync_joined_room(&client, sparse_room).await;
    let f = EventFactory::new()
        .room(sparse_room)
        .sender(user_id!("@writer:example.invalid"));
    let event = |id: String, body: String| {
        let id = matrix_sdk::ruma::OwnedEventId::try_from(id).unwrap();
        TimelineEvent::from_plaintext(f.text_msg(body).event_id(&id).into_raw())
    };
    let older = (0..3)
        .map(|n| {
            event(
                format!("$sparse-old{n:02}:example.invalid"),
                format!("sparseold{n:02}"),
            )
        })
        .collect::<Vec<_>>();
    // Stored positions 5..=14: five holes before the first row.
    let newer = (5..15)
        .map(|n| {
            event(
                format!("$sparse-pos{n:02}:example.invalid"),
                format!("sparsepos{n:02}"),
            )
        })
        .collect::<Vec<_>>();
    {
        let cache_store = client.event_cache_store().lock().await.unwrap();
        let guard = cache_store.as_clean().unwrap();
        let old_chunk = ChunkIdentifier::new(0);
        let new_chunk = ChunkIdentifier::new(1);
        guard
            .handle_linked_chunk_updates(
                LinkedChunkId::Room(sparse_room),
                vec![
                    Update::Clear,
                    Update::NewItemsChunk {
                        previous: None,
                        new: old_chunk,
                        next: None,
                    },
                    Update::PushItems {
                        at: Position::new(old_chunk, 0),
                        items: older,
                    },
                    Update::NewItemsChunk {
                        previous: Some(old_chunk),
                        new: new_chunk,
                        next: None,
                    },
                    Update::PushItems {
                        at: Position::new(new_chunk, 5),
                        items: newer,
                    },
                ],
            )
            .await
            .unwrap();
    }
    let session = indexed_session_for(&client, &server, index_dir.path());
    let mut cp = HistoryCrawlCheckpoint::new(
        sparse_room.to_string(),
        SearchCrawlerSettings::default(),
        1,
        true,
    );
    cp.commit_limits = HistoryCommitLimits {
        max_events: 7,
        max_bytes: usize::MAX,
        max_elapsed: Duration::from_secs(3600),
        ..HistoryCommitLimits::default()
    };
    let before = persisted_reads(&session).await;
    let HistoryCrawlPageResult::Success {
        checkpoint: cp1,
        messages: messages1,
        completed: completed1,
        ..
    } = run_history_crawl_page(session.clone(), AccountWorkScheduler::default(), cp).await
    else {
        panic!("first sparse-chunk page should succeed");
    };
    assert!(!completed1);
    let after1 = persisted_reads(&session).await;
    assert_eq!(
        after1.body_rows_decoded - before.body_rows_decoded,
        13,
        "the first page loads both full chunks newest-first"
    );
    assert_eq!(upserted_ids(&messages1).len(), 7);
    assert_eq!(
        cp1.persisted_cursor_anchor_event_id.as_deref(),
        Some("$sparse-pos08:example.invalid"),
        "the stop anchor is the event at stored position 8"
    );

    let HistoryCrawlPageResult::Success {
        checkpoint: cp2,
        messages: messages2,
        completed: completed2,
        ..
    } = run_history_crawl_page(session.clone(), AccountWorkScheduler::default(), cp1).await
    else {
        panic!("sparse-chunk resume should succeed");
    };
    assert!(completed2);
    let after2 = persisted_reads(&session).await;
    assert_eq!(
        after2.bounded_chunk_body_opens - after1.bounded_chunk_body_opens,
        1,
        "resume must use a bounded chunk open"
    );
    assert_eq!(
        after2.bounded_body_rows_decoded - after1.bounded_body_rows_decoded,
        3,
        "only stored positions 5, 6 and 7 are older than anchor position 8"
    );
    assert_eq!(
        after2.body_rows_decoded - after1.body_rows_decoded,
        6,
        "the three older sparse rows plus the older chunk"
    );
    assert_eq!(
        upserted_ids(&messages2),
        vec![
            "$sparse-pos07:example.invalid",
            "$sparse-pos06:example.invalid",
            "$sparse-pos05:example.invalid",
            "$sparse-old02:example.invalid",
            "$sparse-old01:example.invalid",
            "$sparse-old00:example.invalid",
        ],
        "resume must not repeat any event at or newer than the anchor"
    );
    assert_eq!(cp2.processed, 13);

    // Empty older range: stop after the oldest row of the sparse chunk (stored
    // position 5) so the next resume has no rows below position 5 in that chunk.
    let empty_room = room_id!("!empty-range-resume:example.invalid");
    server.sync_joined_room(&client, empty_room).await;
    let fe = EventFactory::new()
        .room(empty_room)
        .sender(user_id!("@writer:example.invalid"));
    let event_e = |id: String, body: String| {
        let id = matrix_sdk::ruma::OwnedEventId::try_from(id).unwrap();
        TimelineEvent::from_plaintext(fe.text_msg(body).event_id(&id).into_raw())
    };
    let empty_older = (0..3)
        .map(|n| {
            event_e(
                format!("$empty-old{n:02}:example.invalid"),
                format!("emptyold{n:02}"),
            )
        })
        .collect::<Vec<_>>();
    let empty_newer = (5..10)
        .map(|n| {
            event_e(
                format!("$empty-pos{n:02}:example.invalid"),
                format!("emptypos{n:02}"),
            )
        })
        .collect::<Vec<_>>();
    {
        let cache_store = client.event_cache_store().lock().await.unwrap();
        let guard = cache_store.as_clean().unwrap();
        let old_chunk = ChunkIdentifier::new(0);
        let new_chunk = ChunkIdentifier::new(1);
        guard
            .handle_linked_chunk_updates(
                LinkedChunkId::Room(empty_room),
                vec![
                    Update::Clear,
                    Update::NewItemsChunk {
                        previous: None,
                        new: old_chunk,
                        next: None,
                    },
                    Update::PushItems {
                        at: Position::new(old_chunk, 0),
                        items: empty_older,
                    },
                    Update::NewItemsChunk {
                        previous: Some(old_chunk),
                        new: new_chunk,
                        next: None,
                    },
                    Update::PushItems {
                        at: Position::new(new_chunk, 5),
                        items: empty_newer,
                    },
                ],
            )
            .await
            .unwrap();
    }
    let mut cp = HistoryCrawlCheckpoint::new(
        empty_room.to_string(),
        SearchCrawlerSettings::default(),
        1,
        true,
    );
    cp.commit_limits = HistoryCommitLimits {
        max_events: 5,
        max_bytes: usize::MAX,
        max_elapsed: Duration::from_secs(3600),
        ..HistoryCommitLimits::default()
    };
    let HistoryCrawlPageResult::Success {
        checkpoint: cp1,
        messages: messages1,
        completed: completed1,
        ..
    } = run_history_crawl_page(session.clone(), AccountWorkScheduler::default(), cp).await
    else {
        panic!("first empty-range page should succeed");
    };
    assert!(!completed1);
    assert_eq!(upserted_ids(&messages1).len(), 5);
    assert_eq!(
        cp1.persisted_cursor_anchor_event_id.as_deref(),
        Some("$empty-pos05:example.invalid")
    );
    let before_empty_resume = persisted_reads(&session).await;
    let HistoryCrawlPageResult::Success {
        checkpoint: cp2,
        messages: messages2,
        completed: completed2,
        ..
    } = run_history_crawl_page(session.clone(), AccountWorkScheduler::default(), cp1).await
    else {
        panic!("empty-range resume should succeed");
    };
    assert!(completed2);
    let after_empty_resume = persisted_reads(&session).await;
    assert_eq!(
        after_empty_resume.bounded_chunk_body_opens - before_empty_resume.bounded_chunk_body_opens,
        1,
        "an empty older range still performs one bounded open"
    );
    assert_eq!(
        after_empty_resume.bounded_body_rows_decoded
            - before_empty_resume.bounded_body_rows_decoded,
        0,
        "no row exists below the oldest sparse position"
    );
    assert_eq!(
        after_empty_resume.body_rows_decoded - before_empty_resume.body_rows_decoded,
        3,
        "only the older chunk's rows are decoded"
    );
    assert_eq!(
        upserted_ids(&messages2),
        vec![
            "$empty-old02:example.invalid",
            "$empty-old01:example.invalid",
            "$empty-old00:example.invalid",
        ]
    );
    assert_eq!(cp2.processed, 8);
}

/// #2783: a new event appended to a sparse tail chunk must still be detected
/// as tail advancement on resume, even though the chunk's item count is not
/// its maximum stored position.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sparse_chunk_tail_advancement_is_detected_on_resume() {
    use matrix_sdk::deserialized_responses::TimelineEvent;
    use matrix_sdk::linked_chunk::{ChunkIdentifier, LinkedChunkId, Position, Update};

    let server = MatrixMockServer::new().await;
    let index_dir = tempfile::tempdir().unwrap();
    let sdk_dir = tempfile::tempdir().unwrap();
    let cache_dir = tempfile::tempdir().unwrap();
    let store_kind = matrix_sdk::search_index::SearchIndexStoreKind::encrypted_directory_ngram(
        index_dir.path().to_owned(),
        "synthetic-sparse-tail-key".into(),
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
                .search_index_store(store_kind)
        })
        .build()
        .await;
    let room_id = room_id!("!sparse-tail-resume:example.invalid");
    server.sync_joined_room(&client, room_id).await;
    let f = EventFactory::new()
        .room(room_id)
        .sender(user_id!("@writer:example.invalid"));
    let event = |n: u64| {
        let id =
            matrix_sdk::ruma::OwnedEventId::try_from(format!("$sparse-tail{n:02}:example.invalid"))
                .unwrap();
        TimelineEvent::from_plaintext(
            f.text_msg(format!("sparse tail {n}"))
                .event_id(&id)
                .into_raw(),
        )
    };
    let initial = (5..10).map(event).collect::<Vec<_>>();
    {
        let cache_store = client.event_cache_store().lock().await.unwrap();
        let guard = cache_store.as_clean().unwrap();
        let chunk = ChunkIdentifier::new(0);
        guard
            .handle_linked_chunk_updates(
                LinkedChunkId::Room(room_id),
                vec![
                    Update::Clear,
                    Update::NewItemsChunk {
                        previous: None,
                        new: chunk,
                        next: None,
                    },
                    Update::PushItems {
                        at: Position::new(chunk, 5),
                        items: initial,
                    },
                ],
            )
            .await
            .unwrap();
    }
    let session = indexed_session_for(&client, &server, index_dir.path());
    let mut cp = HistoryCrawlCheckpoint::new(
        room_id.to_string(),
        SearchCrawlerSettings::default(),
        1,
        true,
    );
    cp.commit_limits = HistoryCommitLimits {
        max_events: 2,
        max_bytes: usize::MAX,
        max_elapsed: Duration::from_secs(3600),
        ..HistoryCommitLimits::default()
    };
    let HistoryCrawlPageResult::Success {
        checkpoint: cp1,
        messages: messages1,
        completed: completed1,
        ..
    } = run_history_crawl_page(session.clone(), AccountWorkScheduler::default(), cp).await
    else {
        panic!("first sparse-tail page should succeed");
    };
    assert!(!completed1);
    assert_eq!(
        upserted_ids(&messages1),
        vec![
            "$sparse-tail09:example.invalid",
            "$sparse-tail08:example.invalid"
        ]
    );
    assert_eq!(
        cp1.store_tail_event_id.as_deref(),
        Some("$sparse-tail09:example.invalid")
    );
    let mut seen = upserted_ids(&messages1)
        .into_iter()
        .map(str::to_owned)
        .collect::<BTreeSet<_>>();

    // Append a new event to the same sparse chunk at the next stored position.
    {
        let cache_store = client.event_cache_store().lock().await.unwrap();
        let guard = cache_store.as_clean().unwrap();
        let chunk = ChunkIdentifier::new(0);
        guard
            .handle_linked_chunk_updates(
                LinkedChunkId::Room(room_id),
                vec![Update::PushItems {
                    at: Position::new(chunk, 10),
                    items: vec![event(10)],
                }],
            )
            .await
            .unwrap();
    }

    let mut current = cp1;
    let mut completed = false;
    for _ in 0..10 {
        let HistoryCrawlPageResult::Success {
            checkpoint,
            messages,
            completed: done,
            ..
        } = run_history_crawl_page(session.clone(), AccountWorkScheduler::default(), current).await
        else {
            panic!("resumed sparse-tail crawl should succeed");
        };
        seen.extend(upserted_ids(&messages).into_iter().map(str::to_owned));
        current = checkpoint;
        if done {
            completed = true;
            break;
        }
    }
    assert!(completed, "resumed sparse-tail crawl should complete");
    assert_eq!(current.processed, 6);
    assert_eq!(
        seen,
        (5..=10)
            .map(|n| format!("$sparse-tail{n:02}:example.invalid"))
            .collect::<BTreeSet<_>>(),
        "the appended event and every older sparse row must be indexed once"
    );
    assert!(
        !count_search_hits(&session, room_id, "sparse tail 10")
            .await
            .is_empty(),
        "the appended event must be searchable after tail catch-up"
    );
}

/// #2688: pages holding only non-indexable events (such as state events) must
/// skip local index commits completely and not create an empty room index.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn non_indexable_history_pages_skip_index_commit() {
    let server = MatrixMockServer::new().await;
    let index_dir = tempfile::tempdir().unwrap();
    let store = matrix_sdk::search_index::SearchIndexStoreKind::encrypted_directory_ngram(
        index_dir.path().to_owned(),
        "synthetic-noop-key".into(),
        2,
        4,
    )
    .unwrap();
    let client = server
        .client_builder()
        .on_builder(|builder| builder.search_index_store(store))
        .build()
        .await;

    let room_id = room_id!("!noop-history:example.invalid");
    let f = EventFactory::new()
        .room(room_id)
        .sender(user_id!("@admin:example.invalid"));
    server
        .mock_sync()
        .ok_and_run(&client, |builder| {
            builder.add_joined_room(
                JoinedRoomBuilder::new(room_id)
                    .add_timeline_event(
                        f.room_topic("topic one")
                            .event_id(event_id!("$topic1:example.invalid")),
                    )
                    .add_timeline_event(
                        f.room_topic("topic two")
                            .event_id(event_id!("$topic2:example.invalid")),
                    ),
            );
        })
        .await;

    let session = indexed_session_for(&client, &server, index_dir.path());
    let checkpoint = HistoryCrawlCheckpoint::new(
        room_id.to_string(),
        SearchCrawlerSettings::default(),
        1,
        true,
    );
    let HistoryCrawlPageResult::Success { completed, .. } =
        run_history_crawl_page(session, AccountWorkScheduler::default(), checkpoint).await
    else {
        panic!("state-only crawl should succeed");
    };
    assert!(completed);
    assert!(
        segment_ids_on_disk(index_dir.path(), room_id).is_empty(),
        "state-only history must not create a Tantivy segment or commit"
    );
}

/// #2688: when the SDK's `search_indexing_task` already committed events from
/// sync or network back-pagination, the crawler's confirmation commit writes
/// nothing again (zero extra segments/commits) even across multiple pages.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn duplicate_delivery_between_sdk_and_history_crawler_writes_once() {
    crate::wiremock_test_support::with_mock_servers(
        check_duplicate_delivery_between_sdk_and_history_crawler(),
    )
    .await;
}

async fn check_duplicate_delivery_between_sdk_and_history_crawler() {
    let server = MatrixMockServer::new().await;
    let index_dir = tempfile::tempdir().unwrap();
    let store = matrix_sdk::search_index::SearchIndexStoreKind::encrypted_directory_ngram(
        index_dir.path().to_owned(),
        "synthetic-dedup-key".into(),
        2,
        4,
    )
    .unwrap();
    let client = server
        .client_builder()
        .on_builder(|builder| builder.search_index_store(store))
        .build()
        .await;

    let room_id = room_id!("!dedup-history:example.invalid");
    let f = EventFactory::new()
        .room(room_id)
        .sender(user_id!("@writer:example.invalid"));

    // Sync 150 events (<= MAX_RECENT_ROOTS = 256) so the SDK live indexer
    // commits them first.
    server
        .mock_sync()
        .ok_and_run(&client, |builder| {
            let mut joined = JoinedRoomBuilder::new(room_id);
            for n in 0..150 {
                let id = matrix_sdk::ruma::OwnedEventId::try_from(format!(
                    "$dedup{n:03}:example.invalid"
                ))
                .unwrap();
                joined = joined.add_timeline_event(
                    f.text_msg(format!("dedup body unique{n:03}")).event_id(&id),
                );
            }
            builder.add_joined_room(joined);
        })
        .await;

    let session = indexed_session_for(&client, &server, index_dir.path());
    tokio::time::timeout(Duration::from_secs(20), async {
        while count_search_hits(&session, room_id, "unique149")
            .await
            .is_empty()
        {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("SDK search_indexing_task should commit the synced events");

    let segments_before = segment_ids_on_disk(index_dir.path(), room_id);
    assert_eq!(segments_before.len(), 1);

    // Now run the history crawler over those exact same 150 events.
    let checkpoint = HistoryCrawlCheckpoint::new(
        room_id.to_string(),
        SearchCrawlerSettings::default(),
        1,
        true,
    );
    let HistoryCrawlPageResult::Success { completed, .. } =
        run_history_crawl_page(session.clone(), AccountWorkScheduler::default(), checkpoint).await
    else {
        panic!("dedup history crawl should succeed");
    };
    assert!(completed);

    let segments_after = segment_ids_on_disk(index_dir.path(), room_id);
    assert_eq!(
        segments_after, segments_before,
        "crawler replay of events already committed by SDK must not produce an extra Tantivy commit"
    );
    assert_eq!(
        count_search_hits(&session, room_id, "unique000").await,
        vec!["$dedup000:example.invalid"]
    );
}

/// #2688: ordered edits and redactions spanning multiple persisted pages inside
/// one batched commit must index only the latest surviving version and suppress
/// redacted content.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn batched_history_preserves_ordered_edits_and_redactions_across_pages() {
    let server = MatrixMockServer::new().await;
    let index_dir = tempfile::tempdir().unwrap();
    let sdk_dir = tempfile::tempdir().unwrap();
    let cache_dir = tempfile::tempdir().unwrap();
    let store = matrix_sdk::search_index::SearchIndexStoreKind::encrypted_directory_ngram(
        index_dir.path().to_owned(),
        "synthetic-edits-key".into(),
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

    let room_id = room_id!("!edits-batch:example.invalid");
    let f = EventFactory::new()
        .room(room_id)
        .sender(user_id!("@writer:example.invalid"));

    let edited_root = event_id!("$edit-root:example.invalid");
    let redacted_root = event_id!("$redact-root:example.invalid");
    let edit_v1 = event_id!("$edit-v1:example.invalid");
    let edit_v2 = event_id!("$edit-v2:example.invalid");

    // Build > 200 events (spanning > 2 pages of 100):
    // - Older page holds the original messages ($edit-root, $redact-root).
    // - Filler events separate them across chunk/page boundaries.
    // - Newer page holds $edit-v1, $edit-v2, and the redaction of $redact-root.
    // Note: `/messages` returns events newest-first.
    let mut fetched = Vec::new();
    fetched.push(
        f.redaction(redacted_root)
            .event_id(event_id!("$redact-ev:example.invalid"))
            .server_ts(5_000u64)
            .into_raw_timeline(),
    );
    fetched.push(
        f.text_msg("* finalversion")
            .edit(
                edited_root,
                matrix_sdk::ruma::events::room::message::RoomMessageEventContentWithoutRelation::text_plain(
                    "finalversion",
                ),
            )
            .event_id(edit_v2)
            .server_ts(4_000u64)
            .into_raw_timeline(),
    );
    fetched.push(
        f.text_msg("* middleversion")
            .edit(
                edited_root,
                matrix_sdk::ruma::events::room::message::RoomMessageEventContentWithoutRelation::text_plain(
                    "middleversion",
                ),
            )
            .event_id(edit_v1)
            .server_ts(3_000u64)
            .into_raw_timeline(),
    );
    for n in (0..220).rev() {
        let id = matrix_sdk::ruma::OwnedEventId::try_from(format!("$filler{n:03}:example.invalid"))
            .unwrap();
        fetched.push(
            f.text_msg(format!("filler message {n:03}"))
                .event_id(&id)
                .server_ts(1_000 + n as u64)
                .into_raw_timeline(),
        );
    }
    fetched.push(
        f.text_msg("secretdeletedbody")
            .event_id(redacted_root)
            .server_ts(500u64)
            .into_raw_timeline(),
    );
    fetched.push(
        f.text_msg("initialversion")
            .event_id(edited_root)
            .server_ts(400u64)
            .into_raw_timeline(),
    );

    server
        .mock_sync()
        .ok_and_run(&client, |builder| {
            builder.add_joined_room(
                JoinedRoomBuilder::new(room_id)
                    .set_timeline_limited()
                    .set_timeline_prev_batch("edits-prev")
                    .add_timeline_event(
                        f.text_msg("newesttail")
                            .event_id(event_id!("$edits-tail:example.invalid"))
                            .server_ts(6_000u64),
                    ),
            );
        })
        .await;
    server
        .mock_room_messages()
        .match_from("edits-prev")
        .ok(RoomMessagesResponseTemplate::default().events(fetched))
        .mock_once()
        .mount()
        .await;

    let (room_cache, _drop_handles) = client.event_cache().unwrap().room(room_id).await.unwrap();
    assert!(
        room_cache
            .pagination()
            .run_backwards_once(300)
            .await
            .unwrap()
            .reached_start
    );
    let session = indexed_session_for(&client, &server, index_dir.path());
    tokio::time::timeout(Duration::from_secs(20), async {
        while count_search_hits(&session, room_id, "finalversion")
            .await
            .is_empty()
        {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("SDK search_indexing_task should finish setup indexing before clear");
    client.search_index().clear().await.unwrap();
    let checkpoint = HistoryCrawlCheckpoint::new(
        room_id.to_string(),
        SearchCrawlerSettings::default(),
        1,
        true,
    );
    let HistoryCrawlPageResult::Success { completed, .. } =
        run_history_crawl_page(session.clone(), AccountWorkScheduler::default(), checkpoint).await
    else {
        panic!("edits/redactions batch crawl should succeed");
    };
    assert!(completed, "all 226 events fit in one batched commit");
    assert_eq!(segment_ids_on_disk(index_dir.path(), room_id).len(), 1);

    assert!(
        !count_search_hits(&session, room_id, "finalversion")
            .await
            .is_empty(),
        "latest edit text must be searchable"
    );
    assert!(
        count_search_hits(&session, room_id, "initialversion")
            .await
            .is_empty(),
        "superseded original text must not be searchable"
    );
    assert!(
        count_search_hits(&session, room_id, "middleversion")
            .await
            .is_empty(),
        "superseded intermediate edit text must not be searchable"
    );
    assert!(
        count_search_hits(&session, room_id, "secretdeletedbody")
            .await
            .is_empty(),
        "redacted message text must not be searchable"
    );
}

/// #2688: durable mid-crawl checkpoint advances only through committed batches,
/// resumes after interruption without re-writing committed pages, searches work
/// while interrupted, and catches up new events that arrived while closed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn interrupted_crawl_resumes_from_durable_checkpoint_and_catches_up_new_tail() {
    use crate::search::{CrawlerRoomsNotification, SearchActor};
    use crate::store::test_support::{file_store_actor, make_key_id};

    const TOTAL_EVENTS: usize = 600;
    let room_id = room_id!("!resume-durable:example.invalid");
    let (server, client, session, index_dir, _sdk_dir, _cache_dir) =
        setup_persisted_room(room_id, TOTAL_EVENTS, "resumable payload").await;

    let data_dir = tempfile::tempdir().unwrap();
    let cred_dir = tempfile::tempdir().unwrap();
    let key_id = make_key_id();
    let store = file_store_actor(&data_dir, &cred_dir);
    let instance = store.search_index_instance(&key_id).unwrap();
    let settings = SearchCrawlerSettings::default();

    // Session 1: run only the FIRST committed batch (capped at 250 events).
    let (action_tx, _action_rx) = tokio::sync::mpsc::channel(128);
    let (event_tx, _event_rx) = tokio::sync::broadcast::channel(32);
    let (_tx, msg_rx) = tokio::sync::mpsc::channel(32);
    let mut actor1 = SearchActor::new_for_crawl_test(
        session.clone(),
        action_tx,
        event_tx,
        msg_rx,
        AccountWorkScheduler::default(),
        (store.clone(), key_id.clone(), instance.clone()),
    );
    actor1
        .handle_rooms_available_for_test(CrawlerRoomsNotification {
            room_ids: vec![room_id.to_string()],
            latest_event_ids: [(
                room_id.to_string(),
                "$hist-newest:example.invalid".to_owned(),
            )]
            .into_iter()
            .collect(),
            disabled_room_ids: Default::default(),
            reopened_room_ids: Default::default(),
            indexing_held: false,
            settings: settings.clone(),
        })
        .await;

    let mut batch1_cp = actor1.pop_crawl_checkpoint_for_test().unwrap();
    batch1_cp.commit_limits = HistoryCommitLimits {
        max_events: 250,
        max_bytes: usize::MAX,
        max_elapsed: Duration::from_secs(3600),
        ..HistoryCommitLimits::default()
    };
    let batch1_result =
        run_history_crawl_page(session.clone(), AccountWorkScheduler::default(), batch1_cp).await;
    let HistoryCrawlPageResult::Success {
        checkpoint: after_batch1,
        completed: batch1_completed,
        messages: batch1_messages,
        work_permit: batch1_permit,
    } = batch1_result
    else {
        panic!("first batch should succeed");
    };
    assert!(
        !batch1_completed,
        "250-event cap should stop mid-room so we can simulate interruption"
    );
    let batch1_processed = after_batch1.processed;
    assert!(batch1_processed >= 250 && batch1_processed < TOTAL_EVENTS as u64);

    // Search MUST already return committed events while history is interrupted!
    assert!(
        !count_search_hits(&session, room_id, "newest")
            .await
            .is_empty(),
        "events from committed batch 1 must be searchable during interrupted history"
    );
    assert!(
        count_search_hits(&session, room_id, "token00000")
            .await
            .is_empty(),
        "older uncommitted events are not indexed yet"
    );

    // Record Batch 1's committed progress durably.
    actor1
        .handle_crawl_result_for_test(HistoryCrawlPageResult::Success {
            checkpoint: after_batch1.clone(),
            messages: batch1_messages,
            completed: false,
            work_permit: batch1_permit,
        })
        .await;

    let saved = store
        .load_search_progress(&key_id)
        .unwrap()
        .expect("durable progress saved after batch 1 commit");
    let saved_room = saved.room(room_id.as_str()).expect("room entry saved");
    assert!(!saved_room.backfill_complete);
    assert!(
        saved_room.resume_checkpoint.is_some(),
        "committed mid-crawl cursor must be persisted"
    );
    let segments_after_batch1 = segment_ids_on_disk(index_dir.path(), room_id);
    assert_eq!(segments_after_batch1.len(), 1);

    // Simulate a failed next batch: durable record must NOT advance.
    actor1
        .handle_crawl_result_for_test(HistoryCrawlPageResult::Failed {
            checkpoint: after_batch1.clone(),
            kind: SearchCrawlerFailureKind::IndexUnavailable,
        })
        .await;
    assert_eq!(
        store.load_search_progress(&key_id).unwrap().as_ref(),
        Some(&saved),
        "failed batch must not advance durable progress"
    );

    // The crash window: the next batch's index commit is acknowledged, but the
    // app dies before its checkpoint is saved.
    let mut batch2_cp = after_batch1;
    batch2_cp.commit_limits.max_events = 100;
    let HistoryCrawlPageResult::Success {
        completed: batch2_completed,
        ..
    } = run_history_crawl_page(session.clone(), AccountWorkScheduler::default(), batch2_cp).await
    else {
        panic!("second batch should commit");
    };
    assert!(!batch2_completed);
    assert_eq!(
        store.load_search_progress(&key_id).unwrap().as_ref(),
        Some(&saved),
        "an unhandled batch leaves the durable checkpoint behind the index"
    );
    drop(actor1);

    // While closed, more events arrive than one sync carries: a limited sync
    // leaves a gap that only back-pagination can fill.
    let f = EventFactory::new()
        .room(room_id)
        .sender(user_id!("@writer:example.invalid"));
    server
        .mock_room_messages()
        .match_from("closed-prev")
        .ok(RoomMessagesResponseTemplate::default().events(vec![
            f.text_msg("hiddeningap")
                .event_id(event_id!("$in-gap:example.invalid")),
            f.text_msg("resumable payload newest")
                .event_id(event_id!("$hist-newest:example.invalid")),
        ]))
        .mount()
        .await;
    server
        .mock_sync()
        .ok_and_run(&client, |builder| {
            builder.add_joined_room(
                JoinedRoomBuilder::new(room_id)
                    .set_timeline_limited()
                    .set_timeline_prev_batch("closed-prev")
                    .add_timeline_event(
                        f.text_msg("arrivedwhileclosed")
                            .event_id(event_id!("$while-closed:example.invalid")),
                    ),
            );
        })
        .await;
    assert!(
        count_search_hits(&session, room_id, "hiddeningap")
            .await
            .is_empty(),
        "the gap is not local until the catch-up fetches it"
    );

    // Session 2: reload durable progress and resume.
    let loaded = store.load_search_progress(&key_id).unwrap().unwrap();
    let (action_tx2, _action_rx2) = tokio::sync::mpsc::channel(128);
    let (event_tx2, _event_rx2) = tokio::sync::broadcast::channel(32);
    let (_tx2, msg_rx2) = tokio::sync::mpsc::channel(32);
    let mut actor2 = SearchActor::new_for_crawl_test(
        session.clone(),
        action_tx2,
        event_tx2,
        msg_rx2,
        AccountWorkScheduler::default(),
        (store.clone(), key_id.clone(), instance.clone()),
    );
    actor2.adopt_loaded_progress(loaded, store.search_index_instance(&key_id).unwrap());
    actor2
        .handle_rooms_available_for_test(CrawlerRoomsNotification {
            room_ids: vec![room_id.to_string()],
            latest_event_ids: [(
                room_id.to_string(),
                "$while-closed:example.invalid".to_owned(),
            )]
            .into_iter()
            .collect(),
            disabled_room_ids: Default::default(),
            reopened_room_ids: Default::default(),
            indexing_held: false,
            settings: settings.clone(),
        })
        .await;

    // Session 2: reload durable progress and resume. Because a limited sync
    // created a gap while stopped, the resumed crawl first repairs and catches
    // up that new tail/gap, then finishes the remaining older chunks without
    // replaying committed batch 1.
    let mut current_cp = actor2.pop_crawl_checkpoint_for_test().unwrap();
    assert!(
        current_cp.resumed_from_durable,
        "session 2 must resume from durable checkpoint"
    );
    assert!(current_cp.resume_cursor_needs_validation);
    assert_eq!(current_cp.processed, batch1_processed);

    let mut resume_turns = 0usize;
    let finished_cp = loop {
        resume_turns += 1;
        assert!(resume_turns <= 10, "resumed crawl did not finish");
        let result =
            run_history_crawl_page(session.clone(), AccountWorkScheduler::default(), current_cp)
                .await;
        let HistoryCrawlPageResult::Success {
            checkpoint,
            messages,
            completed,
            work_permit,
        } = result
        else {
            panic!("resumed batch should succeed");
        };
        if completed {
            actor2
                .handle_crawl_result_for_test(HistoryCrawlPageResult::Success {
                    checkpoint: checkpoint.clone(),
                    messages,
                    completed: true,
                    work_permit,
                })
                .await;
            break checkpoint;
        }
        actor2
            .handle_crawl_result_for_test(HistoryCrawlPageResult::Success {
                checkpoint,
                messages,
                completed: false,
                work_permit,
            })
            .await;
        current_cp = actor2.pop_crawl_checkpoint_for_test().unwrap();
    };
    // Crucial check: processed count equals TOTAL_EVENTS + 2 (`$while-closed`
    // and `$in-gap`) — did NOT re-process batch 1's already-committed events!
    assert_eq!(
        finished_cp.processed,
        (TOTAL_EVENTS + 2) as u64,
        "resumed crawl must catch up the closed gap and finish uncommitted pages without replaying committed batch 1"
    );
    assert_eq!(
        segment_ids_on_disk(index_dir.path(), room_id).len(),
        1,
        "completed resumed crawl still merges into 1 segment"
    );

    let final_saved = store.load_search_progress(&key_id).unwrap().unwrap();
    let final_room = final_saved.room(room_id.as_str()).unwrap();
    assert!(final_room.backfill_complete);
    assert!(final_room.resume_checkpoint.is_none());
    assert_eq!(
        final_room.latest_event_id.as_deref(),
        Some("$while-closed:example.invalid"),
        "resumed completion certifies up to the caught-up tail boundary"
    );
    assert!(final_room.catch_up_required);
    drop(actor2);

    // Another limited sync arrives after completion and before a restart. Live
    // indexing already holds the newest event, which must not hide the gap
    // beneath it because `catch_up_required` survived the restart.
    server
        .mock_room_messages()
        .match_from("post-complete-prev")
        .ok(RoomMessagesResponseTemplate::default().events(vec![
            f.text_msg("hiddeninpostgap")
                .event_id(event_id!("$in-post-gap:example.invalid")),
            f.text_msg("arrivedwhileclosed")
                .event_id(event_id!("$while-closed:example.invalid")),
        ]))
        .mount()
        .await;
    server
        .mock_sync()
        .ok_and_run(&client, |builder| {
            builder.add_joined_room(
                JoinedRoomBuilder::new(room_id)
                    .set_timeline_limited()
                    .set_timeline_prev_batch("post-complete-prev")
                    .add_timeline_event(
                        f.text_msg("arrivedaftercomplete")
                            .event_id(event_id!("$after-complete:example.invalid")),
                    ),
            );
        })
        .await;

    let (action_tx3, _action_rx3) = tokio::sync::mpsc::channel(128);
    let (event_tx3, _event_rx3) = tokio::sync::broadcast::channel(32);
    let (_tx3, msg_rx3) = tokio::sync::mpsc::channel(32);
    let mut actor3 = SearchActor::new_for_crawl_test(
        session.clone(),
        action_tx3,
        event_tx3,
        msg_rx3,
        AccountWorkScheduler::default(),
        (store.clone(), key_id.clone(), instance.clone()),
    );
    actor3.adopt_loaded_progress(final_saved, instance);
    actor3.project_live_event_for_test(SearchIndexMessage::Upsert {
        room_id: room_id.to_string(),
        event_id: "$after-complete:example.invalid".to_owned(),
        sender: "@writer:example.invalid".to_owned(),
        timestamp_ms: 1,
        body: Some("arrivedaftercomplete".to_owned()),
        attachment_filename: None,
        attachment: None,
        canonical: true,
        edit: None,
    });
    actor3
        .handle_rooms_available_for_test(CrawlerRoomsNotification {
            room_ids: vec![room_id.to_string()],
            latest_event_ids: [(
                room_id.to_string(),
                "$after-complete:example.invalid".to_owned(),
            )]
            .into_iter()
            .collect(),
            disabled_room_ids: Default::default(),
            reopened_room_ids: Default::default(),
            indexing_held: false,
            settings,
        })
        .await;

    let mut catch_up = actor3
        .pop_crawl_checkpoint_for_test()
        .expect("the owed catch-up survives a restart");
    assert_eq!(
        catch_up.catch_up_after.as_deref(),
        Some("$while-closed:example.invalid")
    );
    let mut turns = 0;
    loop {
        turns += 1;
        assert!(turns <= 10, "catch-up did not finish");
        let result =
            run_history_crawl_page(session.clone(), AccountWorkScheduler::default(), catch_up)
                .await;
        let HistoryCrawlPageResult::Success { completed, .. } = &result else {
            panic!("catch-up batch should succeed");
        };
        let completed = *completed;
        actor3.handle_crawl_result_for_test(result).await;
        if completed {
            break;
        }
        catch_up = actor3.pop_crawl_checkpoint_for_test().unwrap();
    }
    let caught_up = store.load_search_progress(&key_id).unwrap().unwrap();
    let caught_up_room = caught_up.room(room_id.as_str()).unwrap();
    assert!(!caught_up_room.catch_up_required);
    assert_eq!(
        caught_up_room.latest_event_id.as_deref(),
        Some("$after-complete:example.invalid")
    );

    // All oldest, newest, gap and arrived-while-closed events are searchable.
    for needle in [
        "token00000",
        "newest",
        "hiddeningap",
        "arrivedwhileclosed",
        "hiddeninpostgap",
        "arrivedaftercomplete",
    ] {
        assert!(
            !count_search_hits(&session, room_id, needle)
                .await
                .is_empty(),
            "expected search hit for {needle} after durable resume + catch-up"
        );
    }
}

/// #2688: if a durable resume cursor names a chunk that no longer exists (e.g.
/// after a timeline reset), validation detects it and restarts from the newest
/// event instead of falsely claiming completion and dropping older history.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stale_durable_resume_cursor_restarts_instead_of_dropping_history() {
    const TOTAL_EVENTS: usize = 300;
    let room_id = room_id!("!stale-resume:example.invalid");
    let (_server, _client, session, index_dir, _sdk_dir, _cache_dir) =
        setup_persisted_room(room_id, TOTAL_EVENTS, "stalecheck payload").await;

    let bogus_cursor = koushi_sdk::MatrixPersistedEventCursor::from_stable_id("999999").unwrap();
    let bogus_resume = crate::store::search_progress::RoomCrawlResumeCheckpoint {
        persisted_cursor: bogus_cursor.as_stable_id(),
        anchor_event_id: "$nonexistent-anchor:example.invalid".to_owned(),
        latest_event_id_at_start: "$hist-newest:example.invalid".to_owned(),
        store_tail_event_id: None,
        pending_redactions: Default::default(),
    };
    let cp = HistoryCrawlCheckpoint::resume(
        room_id.to_string(),
        SearchCrawlerSettings::default(),
        1,
        bogus_cursor,
        &bogus_resume,
        (100, 100),
    );
    let HistoryCrawlPageResult::Success {
        checkpoint: reset_cp,
        completed: invalidated_completed,
        ..
    } = run_history_crawl_page(session.clone(), AccountWorkScheduler::default(), cp).await
    else {
        panic!("stale cursor recovery should succeed");
    };
    assert!(
        !invalidated_completed,
        "an invalidated cursor must not report completion"
    );
    assert!(
        !reset_cp.resumed_from_durable,
        "stale cursor must fall back to a fresh crawl from the newest event"
    );
    assert!(reset_cp.first_page);
    assert!(reset_cp.persisted_cursor.is_none());

    let HistoryCrawlPageResult::Success {
        checkpoint,
        completed,
        ..
    } = run_history_crawl_page(session.clone(), AccountWorkScheduler::default(), reset_cp).await
    else {
        panic!("fresh re-scan after stale cursor should succeed");
    };
    assert!(completed);
    assert_eq!(checkpoint.processed, TOTAL_EVENTS as u64);
    assert_eq!(segment_ids_on_disk(index_dir.path(), room_id).len(), 1);
    assert!(
        !count_search_hits(&session, room_id, "token00000")
            .await
            .is_empty(),
        "oldest history must be indexed after stale-cursor fallback"
    );
}

/// #2688: when a timeline reset lands between cursor validation and the page
/// read, re-validating under the read lock must detect invalidation, refuse to
/// record `backfill_complete`, clear the stale cursor, and re-scan the reset
/// room history cleanly.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reset_between_cursor_validation_and_page_read_rescans_without_completing() {
    use crate::search::{CrawlerRoomsNotification, SearchActor};
    use crate::store::test_support::{file_store_actor, make_key_id};
    use matrix_sdk::deserialized_responses::TimelineEvent;
    use matrix_sdk::linked_chunk::{ChunkIdentifier, LinkedChunkId, Position, Update};

    const TOTAL_EVENTS: usize = 300;
    let room_id = room_id!("!reset-race:example.invalid");
    let (_server, client, session, index_dir, _sdk_dir, _cache_dir) =
        setup_persisted_room(room_id, TOTAL_EVENTS, "before-reset").await;

    let data_dir = tempfile::tempdir().unwrap();
    let cred_dir = tempfile::tempdir().unwrap();
    let key_id = make_key_id();
    let store = file_store_actor(&data_dir, &cred_dir);
    let instance = store.search_index_instance(&key_id).unwrap();
    let settings = SearchCrawlerSettings::default();

    let (action_tx, _action_rx) = tokio::sync::mpsc::channel(128);
    let (event_tx, _event_rx) = tokio::sync::broadcast::channel(32);
    let (_tx, msg_rx) = tokio::sync::mpsc::channel(32);
    let mut actor = SearchActor::new_for_crawl_test(
        session.clone(),
        action_tx,
        event_tx,
        msg_rx,
        AccountWorkScheduler::default(),
        (store.clone(), key_id.clone(), instance),
    );
    actor
        .handle_rooms_available_for_test(CrawlerRoomsNotification {
            room_ids: vec![room_id.to_string()],
            latest_event_ids: [(
                room_id.to_string(),
                "$hist-newest:example.invalid".to_owned(),
            )]
            .into_iter()
            .collect(),
            disabled_room_ids: Default::default(),
            reopened_room_ids: Default::default(),
            indexing_held: false,
            settings: settings.clone(),
        })
        .await;

    // Commit Batch 1 so a valid cursor + anchor are persisted.
    let mut batch1_cp = actor.pop_crawl_checkpoint_for_test().unwrap();
    batch1_cp.commit_limits.max_events = 100;
    let batch1_res =
        run_history_crawl_page(session.clone(), AccountWorkScheduler::default(), batch1_cp).await;
    assert!(matches!(
        batch1_res,
        HistoryCrawlPageResult::Success {
            completed: false,
            ..
        }
    ));
    actor.handle_crawl_result_for_test(batch1_res).await;

    let mut next_cp = actor.pop_crawl_checkpoint_for_test().unwrap();
    let cursor = next_cp.persisted_cursor.expect("batch 1 saved a cursor");
    let anchor = next_cp
        .persisted_cursor_anchor_event_id
        .clone()
        .expect("batch 1 saved an anchor");

    // Step 1: Separate validation succeeds right before the reset.
    assert!(
        koushi_sdk::validate_persisted_room_cursor(&session, room_id.as_str(), cursor, &anchor)
            .await
            .unwrap(),
        "cursor is valid before the reset"
    );

    // Step 2: A timeline reset lands AFTER validation and BEFORE the page read,
    // replacing the linked chunks with a fresh timeline (even reusing chunk 0).
    let f = EventFactory::new()
        .room(room_id)
        .sender(user_id!("@writer:example.invalid"));
    let reset_events = (0..40)
        .map(|n| {
            let id =
                matrix_sdk::ruma::OwnedEventId::try_from(format!("$reset{n:03}:example.invalid"))
                    .unwrap();
            TimelineEvent::from_plaintext(
                f.text_msg(format!("afterreset body{n:03}"))
                    .event_id(&id)
                    .into_raw(),
            )
        })
        .collect::<Vec<_>>();
    {
        let cache_store = client.event_cache_store().lock().await.unwrap();
        let guard = cache_store.as_clean().unwrap();
        let chunk_id = ChunkIdentifier::new(0);
        guard
            .handle_linked_chunk_updates(
                LinkedChunkId::Room(room_id),
                vec![
                    Update::Clear,
                    Update::NewItemsChunk {
                        previous: None,
                        new: chunk_id,
                        next: None,
                    },
                    Update::PushItems {
                        at: Position::new(chunk_id, 0),
                        items: reset_events,
                    },
                ],
            )
            .await
            .unwrap();
    }

    // Step 3: Even with `resume_cursor_needs_validation == false` (modeling the
    // exact window after validation already passed), the page read re-validates
    // under its store lock and must NOT treat the missing cursor as completion.
    next_cp.resume_cursor_needs_validation = false;
    let invalidated_res =
        run_history_crawl_page(session.clone(), AccountWorkScheduler::default(), next_cp).await;
    assert!(
        matches!(
            invalidated_res,
            HistoryCrawlPageResult::Success {
                completed: false,
                ..
            }
        ),
        "reset between validate and read must not report completion"
    );
    actor.handle_crawl_result_for_test(invalidated_res).await;

    let mid_saved = store.load_search_progress(&key_id).unwrap().unwrap();
    let mid_room = mid_saved.room(room_id.as_str()).unwrap();
    assert!(
        !mid_room.backfill_complete,
        "cursor invalidation must NOT record backfill_complete"
    );
    assert!(
        mid_room.resume_checkpoint.is_none(),
        "cursor invalidation must clear the stale resume checkpoint"
    );

    // Step 4: The re-queued fresh checkpoint re-scans the reset timeline and
    // indexes every new event.
    let rescan_cp = actor
        .pop_crawl_checkpoint_for_test()
        .expect("invalidation must re-queue a fresh re-scan");
    assert!(rescan_cp.first_page);
    assert!(rescan_cp.persisted_cursor.is_none());
    let rescan_res =
        run_history_crawl_page(session.clone(), AccountWorkScheduler::default(), rescan_cp).await;
    let HistoryCrawlPageResult::Success {
        checkpoint: done_cp,
        completed: done_completed,
        messages: done_messages,
        work_permit: done_permit,
    } = rescan_res
    else {
        panic!("fresh re-scan after reset should succeed");
    };
    assert!(done_completed);
    assert_eq!(done_cp.processed, 40);
    actor
        .handle_crawl_result_for_test(HistoryCrawlPageResult::Success {
            checkpoint: done_cp,
            messages: done_messages,
            completed: true,
            work_permit: done_permit,
        })
        .await;

    let final_saved = store.load_search_progress(&key_id).unwrap().unwrap();
    assert!(
        final_saved
            .room(room_id.as_str())
            .unwrap()
            .backfill_complete
    );
    assert_eq!(segment_ids_on_disk(index_dir.path(), room_id).len(), 1);
    for needle in ["body000", "body039"] {
        assert!(
            !count_search_hits(&session, room_id, needle)
                .await
                .is_empty(),
            "reset timeline event {needle} must be searchable after re-scan"
        );
    }
}

/// #2688: while the checkpoint cannot be written, no further batch is fetched
/// or committed, so at most one batch is ever replayed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn failed_checkpoint_write_holds_the_next_batch_until_it_is_saved() {
    use crate::search::{CrawlerRoomsNotification, SearchActor};
    use crate::store::test_support::{file_store_actor, make_key_id};

    let room_id = room_id!("!save-failure:example.invalid");
    let (_server, _client, session, _index_dir, _sdk_dir, _cache_dir) =
        setup_persisted_room(room_id, 600, "savefail payload").await;
    let data_dir = tempfile::tempdir().unwrap();
    let cred_dir = tempfile::tempdir().unwrap();
    let key_id = make_key_id();
    let store = file_store_actor(&data_dir, &cred_dir);
    let instance = store.search_index_instance(&key_id).unwrap();
    let notification = || CrawlerRoomsNotification {
        room_ids: vec![room_id.to_string()],
        latest_event_ids: [(
            room_id.to_string(),
            "$hist-newest:example.invalid".to_owned(),
        )]
        .into_iter()
        .collect(),
        disabled_room_ids: Default::default(),
        reopened_room_ids: Default::default(),
        indexing_held: false,
        settings: SearchCrawlerSettings::default(),
    };

    let (action_tx, _action_rx) = tokio::sync::mpsc::channel(128);
    let (event_tx, _event_rx) = tokio::sync::broadcast::channel(32);
    let (_tx, msg_rx) = tokio::sync::mpsc::channel(32);
    let mut actor = SearchActor::new_for_crawl_test(
        session.clone(),
        action_tx,
        event_tx,
        msg_rx,
        AccountWorkScheduler::default(),
        (store.clone(), key_id.clone(), instance),
    );
    actor.handle_rooms_available_for_test(notification()).await;
    let mut checkpoint = actor.pop_crawl_checkpoint_for_test().unwrap();
    checkpoint.commit_limits.max_events = 100;
    let result =
        run_history_crawl_page(session.clone(), AccountWorkScheduler::default(), checkpoint).await;

    // A directory where the record belongs makes the write fail.
    let record_path = store.account_search_progress_path(&key_id);
    std::fs::create_dir_all(record_path.join("blocker")).unwrap();
    actor.handle_crawl_result_for_test(result).await;
    assert!(
        !actor.pump_starts_page_for_test().await,
        "no batch may start while the previous checkpoint is unsaved"
    );
    actor.handle_rooms_available_for_test(notification()).await;
    assert!(!actor.pump_starts_page_for_test().await);

    std::fs::remove_dir_all(&record_path).unwrap();
    actor.handle_rooms_available_for_test(notification()).await;
    let saved = store.load_search_progress(&key_id).unwrap().unwrap();
    assert!(
        saved
            .room(room_id.as_str())
            .unwrap()
            .resume_checkpoint
            .is_some(),
        "the owed checkpoint is written before the crawl continues"
    );
    assert!(actor.pump_starts_page_for_test().await);
}

/// #2688: a resume cursor is only trusted when its anchor event is stored in the
/// chunk it names, not merely somewhere in the room.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn resume_cursor_anchor_must_lie_in_the_named_chunk() {
    let room_id = room_id!("!anchor-chunk:example.invalid");
    let (_server, _client, session, _index_dir, _sdk_dir, _cache_dir) =
        setup_persisted_room(room_id, 600, "anchorcheck payload").await;
    let page = koushi_sdk::persisted_room_event_page(
        &session,
        room_id.as_str(),
        None,
        100,
        koushi_diagnostics::HistoryOrigin::Crawler,
    )
    .await
    .unwrap();
    let cursor = page.next.expect("older chunks remain");
    let anchor = page.events.last().unwrap().event_id().unwrap().to_string();
    let validate = |anchor: String| {
        let session = session.clone();
        async move {
            koushi_sdk::validate_persisted_room_cursor(&session, room_id.as_str(), cursor, &anchor)
                .await
                .unwrap()
        }
    };

    assert!(validate(anchor).await);
    assert!(
        !validate("$hist-newest:example.invalid".to_owned()).await,
        "an event of another chunk must not validate the cursor"
    );
}

/// #2688: a redaction read in the committed prefix still suppresses an original
/// that the crawl only reaches after a restart.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn resumed_crawl_applies_redactions_from_the_committed_prefix() {
    use crate::search::{CrawlerRoomsNotification, SearchActor};
    use crate::store::test_support::{file_store_actor, make_key_id};
    use matrix_sdk::deserialized_responses::TimelineEvent;
    use matrix_sdk::linked_chunk::{ChunkIdentifier, LinkedChunkId, Position, Update};

    let server = MatrixMockServer::new().await;
    let index_dir = tempfile::tempdir().unwrap();
    let sdk_dir = tempfile::tempdir().unwrap();
    let cache_dir = tempfile::tempdir().unwrap();
    let store_kind = matrix_sdk::search_index::SearchIndexStoreKind::encrypted_directory_ngram(
        index_dir.path().to_owned(),
        "synthetic-redaction-key".into(),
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
                .search_index_store(store_kind)
        })
        .build()
        .await;
    let room_id = room_id!("!resume-redaction:example.invalid");
    server.sync_joined_room(&client, room_id).await;

    // Chunk 0 (older) holds the original; chunk 1 (newer) holds its redaction.
    let f = EventFactory::new()
        .room(room_id)
        .sender(user_id!("@writer:example.invalid"));
    let chunk = |prefix: &str, special: TimelineEvent| {
        let mut items = vec![special];
        for n in 0..99 {
            let id =
                matrix_sdk::ruma::OwnedEventId::try_from(format!("${prefix}{n}:example.invalid"))
                    .unwrap();
            items.push(TimelineEvent::from_plaintext(
                f.text_msg(format!("{prefix} filler"))
                    .event_id(&id)
                    .into_raw(),
            ));
        }
        items
    };
    let target = event_id!("$gone:example.invalid");
    let older = chunk(
        "older",
        TimelineEvent::from_plaintext(f.text_msg("secretdeletedbody").event_id(target).into_raw()),
    );
    let newer = chunk(
        "newer",
        TimelineEvent::from_plaintext(
            f.redaction(target)
                .event_id(event_id!("$redaction:example.invalid"))
                .into_raw(),
        ),
    );
    {
        let cache_store = client.event_cache_store().lock().await.unwrap();
        let guard = cache_store.as_clean().unwrap();
        let mut updates = vec![Update::Clear];
        let mut previous = None;
        for (index, items) in [older, newer].into_iter().enumerate() {
            let id = ChunkIdentifier::new(index as u64);
            updates.push(Update::NewItemsChunk {
                previous,
                new: id,
                next: None,
            });
            updates.push(Update::PushItems {
                at: Position::new(id, 0),
                items,
            });
            previous = Some(id);
        }
        guard
            .handle_linked_chunk_updates(LinkedChunkId::Room(room_id), updates)
            .await
            .unwrap();
    }

    let session = indexed_session_for(&client, &server, index_dir.path());
    let data_dir = tempfile::tempdir().unwrap();
    let cred_dir = tempfile::tempdir().unwrap();
    let key_id = make_key_id();
    let store = file_store_actor(&data_dir, &cred_dir);
    let instance = store.search_index_instance(&key_id).unwrap();
    let new_actor = || {
        let (action_tx, action_rx) = tokio::sync::mpsc::channel(128);
        let (event_tx, event_rx) = tokio::sync::broadcast::channel(32);
        let (tx, msg_rx) = tokio::sync::mpsc::channel(32);
        let actor = SearchActor::new_for_crawl_test(
            session.clone(),
            action_tx,
            event_tx,
            msg_rx,
            AccountWorkScheduler::default(),
            (store.clone(), key_id.clone(), instance.clone()),
        );
        (actor, (action_rx, event_rx, tx))
    };
    let notification = || CrawlerRoomsNotification {
        room_ids: vec![room_id.to_string()],
        latest_event_ids: [(room_id.to_string(), "$newer98:example.invalid".to_owned())]
            .into_iter()
            .collect(),
        disabled_room_ids: Default::default(),
        reopened_room_ids: Default::default(),
        indexing_held: false,
        settings: SearchCrawlerSettings::default(),
    };

    let (mut actor1, _channels1) = new_actor();
    actor1.handle_rooms_available_for_test(notification()).await;
    let mut checkpoint = actor1.pop_crawl_checkpoint_for_test().unwrap();
    // Commit all 100 events of the newer chunk (including the redaction at its
    // oldest slot) in Batch 1 so the redaction is persisted in the checkpoint.
    checkpoint.commit_limits.max_events = 100;
    let result =
        run_history_crawl_page(session.clone(), AccountWorkScheduler::default(), checkpoint).await;
    assert!(matches!(
        result,
        HistoryCrawlPageResult::Success {
            completed: false,
            ..
        }
    ));
    actor1.handle_crawl_result_for_test(result).await;
    let saved_prefix = store.load_search_progress(&key_id).unwrap().unwrap();
    assert!(
        saved_prefix
            .room(room_id.as_str())
            .unwrap()
            .resume_checkpoint
            .as_ref()
            .unwrap()
            .pending_redactions
            .contains(target.as_str()),
        "batch 1 must persist the redaction from the committed prefix"
    );
    drop(actor1);

    let (mut actor2, _channels2) = new_actor();
    actor2.adopt_loaded_progress(
        store.load_search_progress(&key_id).unwrap().unwrap(),
        instance.clone(),
    );
    actor2.handle_rooms_available_for_test(notification()).await;
    let resumed = actor2.pop_crawl_checkpoint_for_test().unwrap();
    assert!(resumed.resumed_from_durable);
    let HistoryCrawlPageResult::Success { completed, .. } =
        run_history_crawl_page(session.clone(), AccountWorkScheduler::default(), resumed).await
    else {
        panic!("resumed batch should succeed");
    };
    assert!(completed);
    assert!(
        !count_search_hits(&session, room_id, "older filler")
            .await
            .is_empty()
    );
    assert!(
        count_search_hits(&session, room_id, "secretdeletedbody")
            .await
            .is_empty(),
        "an original redacted in the committed prefix must stay unsearchable"
    );
}

/// #2688: a redaction created while the crawler is stopped inside a sync gap
/// must not be missed. The resumed crawl repairs the sync gap first so the
/// redacted original is NOT searchable immediately after ANY resumed commit
/// (not only for already-read ranges).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn resumed_crawl_applies_redaction_created_inside_sync_gap_while_stopped() {
    use crate::search::{CrawlerRoomsNotification, SearchActor};
    use crate::store::test_support::{file_store_actor, make_key_id};

    let server = MatrixMockServer::new().await;
    let index_dir = tempfile::tempdir().unwrap();
    let sdk_dir = tempfile::tempdir().unwrap();
    let cache_dir = tempfile::tempdir().unwrap();
    let store_kind = matrix_sdk::search_index::SearchIndexStoreKind::encrypted_directory_ngram(
        index_dir.path().to_owned(),
        "synthetic-gap-redaction-key".into(),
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
                .search_index_store(store_kind)
        })
        .build()
        .await;
    let room_id = room_id!("!resume-gap-redaction:example.invalid");
    let f = EventFactory::new()
        .room(room_id)
        .sender(user_id!("@writer:example.invalid"));
    let target = event_id!("$gone-in-gap:example.invalid");

    // Seed 300 persisted events via normal sync + back-pagination so the SDK's
    // chunk identifier generator stays in sync with SQLite:
    // - Oldest event is `$gone-in-gap` ("secretdeletedbody"), followed by
    //   99 older fillers, 100 mid fillers, 99 newer fillers, and `$hist-newest`.
    // `/messages` returns events newest-first.
    let mut fetched = Vec::with_capacity(299);
    for n in (0..99).rev() {
        let id = matrix_sdk::ruma::OwnedEventId::try_from(format!("$newer{n:02}:example.invalid"))
            .unwrap();
        fetched.push(
            f.text_msg(format!("newerfiller{n:02}"))
                .event_id(&id)
                .server_ts(600 + n as u64)
                .into_raw_timeline(),
        );
    }
    for n in (0..100).rev() {
        let id = matrix_sdk::ruma::OwnedEventId::try_from(format!("$mid{n:02}:example.invalid"))
            .unwrap();
        fetched.push(
            f.text_msg(format!("midfiller{n:02}"))
                .event_id(&id)
                .server_ts(400 + n as u64)
                .into_raw_timeline(),
        );
    }
    for n in (0..99).rev() {
        let id = matrix_sdk::ruma::OwnedEventId::try_from(format!("$older{n:02}:example.invalid"))
            .unwrap();
        fetched.push(
            f.text_msg(format!("olderfiller{n:02}"))
                .event_id(&id)
                .server_ts(200 + n as u64)
                .into_raw_timeline(),
        );
    }
    fetched.push(
        f.text_msg("secretdeletedbody")
            .event_id(target)
            .server_ts(100u64)
            .into_raw_timeline(),
    );
    server
        .mock_sync()
        .ok_and_run(&client, |builder| {
            builder.add_joined_room(
                JoinedRoomBuilder::new(room_id)
                    .set_timeline_limited()
                    .set_timeline_prev_batch("seed-gap-prev")
                    .add_timeline_event(
                        f.text_msg("session1newest")
                            .event_id(event_id!("$hist-newest:example.invalid"))
                            .server_ts(700u64),
                    ),
            );
        })
        .await;
    server
        .mock_room_messages()
        .match_from("seed-gap-prev")
        .ok(RoomMessagesResponseTemplate::default().events(fetched))
        .mock_once()
        .mount()
        .await;
    let (room_cache, _drop_handles) = client.event_cache().unwrap().room(room_id).await.unwrap();
    assert!(
        room_cache
            .pagination()
            .run_backwards_once(300)
            .await
            .unwrap()
            .reached_start
    );
    let (_events, subscriber) = room_cache.subscribe().await.unwrap();
    drop(subscriber);
    for _ in 0..100 {
        let diag = client.event_cache().unwrap().memory_diagnostics().await;
        if diag.events < 300 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    let session = indexed_session_for(&client, &server, index_dir.path());
    tokio::time::timeout(Duration::from_secs(20), async {
        while count_search_hits(&session, room_id, "secretdeletedbody")
            .await
            .is_empty()
        {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("SDK search_indexing_task should finish setup indexing before clear");
    client.search_index().clear().await.unwrap();
    assert!(segment_ids_on_disk(index_dir.path(), room_id).is_empty());
    let data_dir = tempfile::tempdir().unwrap();
    let cred_dir = tempfile::tempdir().unwrap();
    let key_id = make_key_id();
    let store = file_store_actor(&data_dir, &cred_dir);
    let instance = store.search_index_instance(&key_id).unwrap();
    let new_actor = || {
        let (action_tx, action_rx) = tokio::sync::mpsc::channel(128);
        let (event_tx, event_rx) = tokio::sync::broadcast::channel(32);
        let (tx, msg_rx) = tokio::sync::mpsc::channel(32);
        let actor = SearchActor::new_for_crawl_test(
            session.clone(),
            action_tx,
            event_tx,
            msg_rx,
            AccountWorkScheduler::default(),
            (store.clone(), key_id.clone(), instance.clone()),
        );
        (actor, (action_rx, event_rx, tx))
    };

    // Session 1: commit Chunk 2 (100 events) and stop mid-crawl. No redaction
    // exists yet, so `pending_redactions` in the durable checkpoint is empty.
    let (mut actor1, _channels1) = new_actor();
    actor1
        .handle_rooms_available_for_test(CrawlerRoomsNotification {
            room_ids: vec![room_id.to_string()],
            latest_event_ids: [(
                room_id.to_string(),
                "$hist-newest:example.invalid".to_owned(),
            )]
            .into_iter()
            .collect(),
            disabled_room_ids: Default::default(),
            reopened_room_ids: Default::default(),
            indexing_held: false,
            settings: SearchCrawlerSettings::default(),
        })
        .await;
    let mut batch1_cp = actor1.pop_crawl_checkpoint_for_test().unwrap();
    batch1_cp.commit_limits.max_events = 100;
    let batch1_res =
        run_history_crawl_page(session.clone(), AccountWorkScheduler::default(), batch1_cp).await;
    assert!(matches!(
        batch1_res,
        HistoryCrawlPageResult::Success {
            completed: false,
            ..
        }
    ));
    actor1.handle_crawl_result_for_test(batch1_res).await;
    let saved_after_batch1 = store.load_search_progress(&key_id).unwrap().unwrap();
    assert!(
        saved_after_batch1
            .room(room_id.as_str())
            .unwrap()
            .resume_checkpoint
            .as_ref()
            .unwrap()
            .pending_redactions
            .is_empty()
    );
    drop(actor1);

    // While the crawler is stopped, `$gone-in-gap` is redacted INSIDE a sync
    // gap (`stopped-gap-prev`) behind a limited sync delivering `$after-gap`.
    server
        .mock_room_messages()
        .match_from("stopped-gap-prev")
        .ok(RoomMessagesResponseTemplate::default().events(vec![
            f.redaction(target)
                .event_id(event_id!("$gap-redact:example.invalid"))
                .server_ts(900u64)
                .into_raw_timeline(),
            f.text_msg("gapmessagebody")
                .event_id(event_id!("$gap-msg:example.invalid"))
                .server_ts(800u64)
                .into_raw_timeline(),
            f.text_msg("session1newest")
                .event_id(event_id!("$hist-newest:example.invalid"))
                .server_ts(700u64)
                .into_raw_timeline(),
        ]))
        .mock_once()
        .mount()
        .await;
    server
        .mock_sync()
        .ok_and_run(&client, |builder| {
            builder.add_joined_room(
                JoinedRoomBuilder::new(room_id)
                    .set_timeline_limited()
                    .set_timeline_prev_batch("stopped-gap-prev")
                    .add_timeline_event(
                        f.text_msg("aftergapbody")
                            .event_id(event_id!("$after-gap:example.invalid"))
                            .server_ts(1_000u64),
                    ),
            );
        })
        .await;

    // Session 2: resume from durable checkpoint. Drive every commit with a
    // 100-event cap (so Chunk 1 and Chunk 0 commit in separate turns) and
    // assert IMMEDIATELY AFTER EACH RESUMED COMMIT that `secretdeletedbody` is
    // NEVER searchable!
    let (mut actor2, _channels2) = new_actor();
    actor2.adopt_loaded_progress(
        store.load_search_progress(&key_id).unwrap().unwrap(),
        instance.clone(),
    );
    actor2
        .handle_rooms_available_for_test(CrawlerRoomsNotification {
            room_ids: vec![room_id.to_string()],
            latest_event_ids: [(room_id.to_string(), "$after-gap:example.invalid".to_owned())]
                .into_iter()
                .collect(),
            disabled_room_ids: Default::default(),
            reopened_room_ids: Default::default(),
            indexing_held: false,
            settings: SearchCrawlerSettings::default(),
        })
        .await;

    let mut turn = 0usize;
    let final_cp = loop {
        turn += 1;
        assert!(turn <= 10, "resumed gap-redaction crawl did not finish");
        let mut cp = actor2.pop_crawl_checkpoint_for_test().unwrap();
        cp.commit_limits.max_events = 100;
        if turn == 2 {
            // The gap repair reaches the deferred-resume boundary on its
            // first persisted page, exactly at the elapsed limit.
            cp.clock = Some(Arc::new(SteppingFakeClock::new(1_000)));
            cp.commit_limits.max_elapsed = Duration::from_secs(1);
        }
        let res =
            run_history_crawl_page(session.clone(), AccountWorkScheduler::default(), cp).await;
        // Immediately after EVERY commit — before even advancing to the next
        // batch or post-completion catch-up — the redacted original must NEVER
        // be searchable.
        assert!(
            count_search_hits(&session, room_id, "secretdeletedbody")
                .await
                .is_empty(),
            "redacted original became searchable immediately after resumed commit #{turn}"
        );
        let HistoryCrawlPageResult::Success {
            checkpoint,
            messages,
            completed,
            work_permit,
        } = res
        else {
            panic!("resumed commit #{turn} should succeed");
        };
        if turn == 2 {
            assert_eq!(checkpoint.processed, 103, "no older page fits this turn");
            assert_eq!(checkpoint.history_source, CrawlHistorySource::Store);
            assert!(checkpoint.deferred_resume.is_none());
            assert!(
                checkpoint.network_pin.is_none(),
                "store walks must yield the room queue"
            );
        }
        actor2
            .handle_crawl_result_for_test(HistoryCrawlPageResult::Success {
                checkpoint: checkpoint.clone(),
                messages,
                completed,
                work_permit,
            })
            .await;
        if completed {
            break checkpoint;
        }
    };

    assert!(
        turn >= 4,
        "expected tail store + gap network + chunk 1 + chunk 0 commits, got {turn}"
    );
    // 300 original events + `$after-gap` + `$gap-msg` + `$gap-redact` = 303
    // (Chunk 2's 100 already-committed events were NOT replayed!).
    assert_eq!(final_cp.processed, 303);
    assert!(
        count_search_hits(&session, room_id, "secretdeletedbody")
            .await
            .is_empty(),
        "redacted original must stay unsearchable after completion"
    );
    for needle in [
        "olderfiller00",
        "midfiller00",
        "newerfiller00",
        "gapmessagebody",
        "aftergapbody",
    ] {
        assert!(
            !count_search_hits(&session, room_id, needle)
                .await
                .is_empty(),
            "surviving message {needle} must be searchable"
        );
    }
}

/// #2688: batching preserves round-robin fairness across rooms and pause/resume.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn batch_crawl_preserves_room_fairness_and_pause_resume() {
    use crate::search::{CrawlerRoomsNotification, SearchActor};
    use crate::store::test_support::{file_store_actor, make_key_id};

    let server = MatrixMockServer::new().await;
    let index_dir = tempfile::tempdir().unwrap();
    let sdk_dir = tempfile::tempdir().unwrap();
    let cache_dir = tempfile::tempdir().unwrap();
    let store_kind = matrix_sdk::search_index::SearchIndexStoreKind::encrypted_directory_ngram(
        index_dir.path().to_owned(),
        "synthetic-fairness-key".into(),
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
                .search_index_store(store_kind)
        })
        .build()
        .await;

    let room_a = room_id!("!fair-a:example.invalid");
    let room_b = room_id!("!fair-b:example.invalid");
    for (room_id, tag) in [(room_a, "alpha"), (room_b, "bravo")] {
        let f = EventFactory::new()
            .room(room_id)
            .sender(user_id!("@writer:example.invalid"));
        let fetched = (0..450)
            .rev()
            .map(|n| {
                let id = matrix_sdk::ruma::OwnedEventId::try_from(format!(
                    "${tag}{n:04}:example.invalid"
                ))
                .unwrap();
                f.text_msg(format!("{tag} message {n:04}")).event_id(&id)
            })
            .collect::<Vec<_>>();
        server
            .mock_sync()
            .ok_and_run(&client, |builder| {
                builder.add_joined_room(
                    JoinedRoomBuilder::new(room_id)
                        .set_timeline_limited()
                        .set_timeline_prev_batch(format!("{tag}-prev"))
                        .add_timeline_event(
                            f.text_msg(format!("{tag} newest")).event_id(
                                matrix_sdk::ruma::OwnedEventId::try_from(format!(
                                    "${tag}-newest:example.invalid"
                                ))
                                .unwrap(),
                            ),
                        ),
                );
            })
            .await;
        let prev_token = format!("{tag}-prev");
        server
            .mock_room_messages()
            .match_from(&prev_token)
            .ok(RoomMessagesResponseTemplate::default().events(fetched))
            .mock_once()
            .mount()
            .await;
        let (rc, _dh) = client.event_cache().unwrap().room(room_id).await.unwrap();
        assert!(
            rc.pagination()
                .run_backwards_once(500)
                .await
                .unwrap()
                .reached_start
        );
        let (_events, subscriber) = rc.subscribe().await.unwrap();
        drop(subscriber);
    }
    let session = indexed_session_for(&client, &server, index_dir.path());
    for (room_id, needle) in [
        (room_a, "alpha message 0000"),
        (room_b, "bravo message 0000"),
    ] {
        tokio::time::timeout(Duration::from_secs(20), async {
            while count_search_hits(&session, room_id, needle)
                .await
                .is_empty()
            {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("SDK search_indexing_task should finish setup indexing before clear");
    }
    client.search_index().clear().await.unwrap();
    let data_dir = tempfile::tempdir().unwrap();
    let cred_dir = tempfile::tempdir().unwrap();
    let key_id = make_key_id();
    let store = file_store_actor(&data_dir, &cred_dir);
    let instance = store.search_index_instance(&key_id).unwrap();
    let settings = SearchCrawlerSettings::default();
    let latest_map = [
        (
            room_a.to_string(),
            "$alpha-newest:example.invalid".to_owned(),
        ),
        (
            room_b.to_string(),
            "$bravo-newest:example.invalid".to_owned(),
        ),
    ]
    .into_iter()
    .collect::<std::collections::BTreeMap<_, _>>();

    let (action_tx, _action_rx) = tokio::sync::mpsc::channel(128);
    let (event_tx, _event_rx) = tokio::sync::broadcast::channel(32);
    let (_tx, msg_rx) = tokio::sync::mpsc::channel(32);
    let mut actor = SearchActor::new_for_crawl_test(
        session.clone(),
        action_tx,
        event_tx,
        msg_rx,
        AccountWorkScheduler::default(),
        (store, key_id, instance),
    );
    actor
        .handle_rooms_available_for_test(CrawlerRoomsNotification {
            room_ids: vec![room_a.to_string(), room_b.to_string()],
            latest_event_ids: latest_map.clone(),
            disabled_room_ids: Default::default(),
            reopened_room_ids: Default::default(),
            indexing_held: false,
            settings: settings.clone(),
        })
        .await;

    // Step 1: Room A runs one 250-event batch and is pushed to the back of the queue.
    let mut cp_a1 = actor.pop_crawl_checkpoint_for_test().unwrap();
    assert_eq!(cp_a1.room_id, room_a.as_str());
    cp_a1.commit_limits.max_events = 250;
    let res_a1 =
        run_history_crawl_page(session.clone(), AccountWorkScheduler::default(), cp_a1).await;
    actor.handle_crawl_result_for_test(res_a1).await;

    // Step 2: Room B gets the next turn (fairness across rooms!).
    let mut cp_b1 = actor.pop_crawl_checkpoint_for_test().unwrap();
    assert_eq!(
        cp_b1.room_id,
        room_b.as_str(),
        "unfinished room A must yield to room B before running its second batch"
    );
    cp_b1.commit_limits.max_events = 250;
    let res_b1 =
        run_history_crawl_page(session.clone(), AccountWorkScheduler::default(), cp_b1).await;
    actor.handle_crawl_result_for_test(res_b1).await;

    // Step 3: Pause clears the active queue, then Resume resumes BOTH rooms from
    // their committed durable checkpoints without starting over!
    actor
        .handle_rooms_available_for_test(CrawlerRoomsNotification {
            room_ids: vec![room_a.to_string(), room_b.to_string()],
            latest_event_ids: latest_map.clone(),
            disabled_room_ids: Default::default(),
            reopened_room_ids: Default::default(),
            indexing_held: false,
            settings: SearchCrawlerSettings {
                speed: SearchCrawlerSpeed::Paused,
                ..settings.clone()
            },
        })
        .await;
    assert!(actor.pop_crawl_checkpoint_for_test().is_none());

    actor
        .handle_rooms_available_for_test(CrawlerRoomsNotification {
            room_ids: vec![room_a.to_string(), room_b.to_string()],
            latest_event_ids: latest_map,
            disabled_room_ids: Default::default(),
            reopened_room_ids: Default::default(),
            indexing_held: false,
            settings,
        })
        .await;

    while let Some(cp) = actor.pop_crawl_checkpoint_for_test() {
        assert!(
            cp.resumed_from_durable,
            "resuming after pause should continue from committed checkpoint for {}",
            cp.room_id
        );
        let res =
            run_history_crawl_page(session.clone(), AccountWorkScheduler::default(), cp).await;
        actor.handle_crawl_result_for_test(res).await;
    }

    assert_eq!(segment_ids_on_disk(index_dir.path(), room_a).len(), 1);
    assert_eq!(segment_ids_on_disk(index_dir.path(), room_b).len(), 1);
    assert!(
        !count_search_hits(&session, room_a, "alpha message 0000")
            .await
            .is_empty()
    );
    assert!(
        !count_search_hits(&session, room_b, "bravo message 0000")
            .await
            .is_empty()
    );
}

// ---------------------------------------------------------------------------
// Repeatable synthetic benchmark harness (#2688)
// ---------------------------------------------------------------------------

#[cfg(target_os = "linux")]
fn process_cpu_seconds() -> f64 {
    let stat = std::fs::read_to_string("/proc/self/stat").unwrap_or_default();
    let Some(after_comm) = stat.rsplit_once(')').map(|(_, rest)| rest) else {
        return 0.0;
    };
    let fields: Vec<&str> = after_comm.split_whitespace().collect();
    // After ')': index 0 is state (field 3), so utime (field 14) is index 11
    // and stime (field 15) is index 12.
    let utime: u64 = fields.get(11).and_then(|s| s.parse().ok()).unwrap_or(0);
    let stime: u64 = fields.get(12).and_then(|s| s.parse().ok()).unwrap_or(0);
    (utime + stime) as f64 / 100.0
}

#[cfg(not(target_os = "linux"))]
fn process_cpu_seconds() -> f64 {
    0.0
}

#[cfg(target_os = "linux")]
fn process_peak_rss_kib() -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .unwrap_or_default()
        .lines()
        .find_map(|line| {
            let rest = line.strip_prefix("VmHWM:")?;
            rest.split_whitespace().next()?.parse::<u64>().ok()
        })
        .unwrap_or(0)
}

#[cfg(not(target_os = "linux"))]
fn process_peak_rss_kib() -> u64 {
    0
}

fn p95_ms(samples: &mut [f64]) -> f64 {
    if samples.is_empty() {
        return 0.0;
    }
    samples.sort_by(|a, b| a.total_cmp(b));
    let idx = ((samples.len() as f64 * 0.95).ceil() as usize).saturating_sub(1);
    samples[idx.min(samples.len() - 1)]
}

/// #2783 acceptance harness: one 1,600-message encrypted SQLite fixture.
///
/// Prints aggregate counters only (no room/chunk/event identities) for the
/// ordinary search crawl, a resident timeline revisit, and timeline walks
/// before/after forced history eviction. Run explicitly:
/// `cargo test -p koushi-core --lib search_crawler::tests::history_batching::benchmark_persisted_history_resume_1600 -- --ignored --nocapture --test-threads=1`
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "explicit #2783 1600-message acceptance harness"]
async fn benchmark_persisted_history_resume_1600() {
    use matrix_sdk::linked_chunk::LinkedChunkId;

    const TOTAL_EVENTS: usize = 1_600;
    let room_id = room_id!("!measure-2783:example.invalid");
    let (_server, client, session, _index_dir, _sdk_dir, _cache_dir) =
        setup_persisted_room(room_id, TOTAL_EVENTS, "history payload").await;

    let (event_chunks, total_items) = {
        let store = client.event_cache_store().lock().await.unwrap();
        let guard = store.as_clean().unwrap();
        let metadata = guard
            .load_all_chunks_metadata(LinkedChunkId::Room(room_id))
            .await
            .unwrap();
        let event_chunks = metadata.iter().filter(|chunk| chunk.num_items > 0).count();
        let total_items = metadata.iter().map(|chunk| chunk.num_items).sum::<usize>();
        (event_chunks, total_items)
    };
    assert_eq!(total_items, TOTAL_EVENTS);

    // Ordinary search crawl over the stored fixture.
    let mut checkpoint = HistoryCrawlCheckpoint::new(
        room_id.to_string(),
        SearchCrawlerSettings::default(),
        1,
        true,
    );
    let crawl_reads_before = persisted_reads(&session).await;
    let crawl_cpu_before = process_cpu_seconds();
    let crawl_wall_before = std::time::Instant::now();
    let mut turns = 0usize;
    let mut processed_before = 0u64;
    let mut consumed_total = 0u64;
    loop {
        turns += 1;
        assert!(turns <= 10, "crawl did not finish");
        let reads_before_turn = persisted_reads(&session).await;
        let HistoryCrawlPageResult::Success {
            checkpoint: next,
            completed,
            ..
        } = run_history_crawl_page(session.clone(), AccountWorkScheduler::default(), checkpoint)
            .await
        else {
            panic!("acceptance crawl should succeed");
        };
        let reads_after_turn = persisted_reads(&session).await;
        let decoded = reads_after_turn.body_rows_decoded - reads_before_turn.body_rows_decoded;
        let consumed = next.processed - processed_before;
        consumed_total += consumed;
        processed_before = next.processed;
        println!(
            "ISSUE2783 turn={turns} decoded={decoded} consumed={consumed} opens={} bounded_opens={} bounded_rows={}",
            reads_after_turn.chunk_body_opens - reads_before_turn.chunk_body_opens,
            reads_after_turn.bounded_chunk_body_opens - reads_before_turn.bounded_chunk_body_opens,
            reads_after_turn.bounded_body_rows_decoded
                - reads_before_turn.bounded_body_rows_decoded,
        );
        checkpoint = next;
        if completed {
            break;
        }
    }
    let crawl_reads_after = persisted_reads(&session).await;
    let crawl_cpu_s = process_cpu_seconds() - crawl_cpu_before;
    let crawl_wall_s = crawl_wall_before.elapsed().as_secs_f64();
    let total_decoded = crawl_reads_after.body_rows_decoded - crawl_reads_before.body_rows_decoded;
    let total_opens = crawl_reads_after.chunk_body_opens - crawl_reads_before.chunk_body_opens;
    let bounded_opens =
        crawl_reads_after.bounded_chunk_body_opens - crawl_reads_before.bounded_chunk_body_opens;
    let bounded_rows =
        crawl_reads_after.bounded_body_rows_decoded - crawl_reads_before.bounded_body_rows_decoded;
    let body_bytes = crawl_reads_after.body_bytes_decoded - crawl_reads_before.body_bytes_decoded;
    let sqlite_cpu_s = (crawl_reads_after.body_read_cpu_nanos
        - crawl_reads_before.body_read_cpu_nanos) as f64
        / 1_000_000_000.0;
    let repeated_opens = total_opens.saturating_sub(event_chunks as u64);
    let repeated_total = total_decoded.saturating_sub(TOTAL_EVENTS as u64);
    // Every bounded read returns a subset of a chunk that was already fully
    // decoded earlier, so its rows are repeated prefetched rows. Any other
    // repeated row was already consumed before the anchor.
    let repeated_prefetched = bounded_rows;
    let repeated_consumed = repeated_total.saturating_sub(repeated_prefetched);
    println!(
        "ISSUE2783 crawl rows={total_decoded} consumed={consumed_total} opens={total_opens} unique_chunks={event_chunks} repeated_opens={repeated_opens} bounded_opens={bounded_opens} repeated_prefetched={repeated_prefetched} repeated_consumed={repeated_consumed} bytes={body_bytes} sqlite_cpu_s={sqlite_cpu_s:.6} process_cpu_s={crawl_cpu_s:.6} wall_s={crawl_wall_s:.6} turns={turns}"
    );
    assert_eq!(consumed_total, TOTAL_EVENTS as u64);
    assert_eq!(
        repeated_consumed, 0,
        "no already-consumed row may be re-read"
    );
    assert!(
        total_decoded < TOTAL_EVENTS as u64 + 128,
        "ordinary crawl must decode fewer than the 1,728-row baseline: {total_decoded}"
    );

    async fn force_unload(client: &matrix_sdk::Client) {
        let event_cache = client.event_cache().unwrap();
        event_cache
            .set_unload_unretained_room_history(true)
            .await
            .unwrap();
        let _ = event_cache
            .unload_unretained_room_histories()
            .await
            .unwrap();
        for _ in 0..200 {
            if event_cache.memory_diagnostics().await.events == 0 {
                return;
            }
            let _ = event_cache
                .unload_unretained_room_histories()
                .await
                .unwrap();
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("room history did not unload");
    }

    // Timeline control: restore the stored sequence once, keep the resident
    // revisit read-free, then unload and restore it once more.
    force_unload(&client).await;
    let before_first_walk = persisted_reads(&session).await;
    let first_wall = std::time::Instant::now();
    let (room_cache, _handles) = client.event_cache().unwrap().room(room_id).await.unwrap();
    let (_initial, subscriber) = room_cache.subscribe().await.unwrap();
    let mut walk_batches = 0usize;
    loop {
        walk_batches += 1;
        assert!(walk_batches <= 30, "timeline walk did not reach start");
        if room_cache
            .pagination()
            .run_backwards_once(200)
            .await
            .unwrap()
            .reached_start
        {
            break;
        }
    }
    let resident_events = room_cache.events().await.unwrap().len();
    let after_first_walk = persisted_reads(&session).await;
    let first_walk_wall_s = first_wall.elapsed().as_secs_f64();
    let first_walk_rows = after_first_walk.body_rows_decoded - before_first_walk.body_rows_decoded;
    let first_walk_opens = after_first_walk.chunk_body_opens - before_first_walk.chunk_body_opens;
    let first_walk_bounded =
        after_first_walk.bounded_chunk_body_opens - before_first_walk.bounded_chunk_body_opens;
    assert_eq!(resident_events, TOTAL_EVENTS);
    assert_eq!(first_walk_rows, TOTAL_EVENTS as u64);
    assert_eq!(first_walk_bounded, 0);
    assert_eq!(first_walk_opens, event_chunks as u64);

    let resident_before = persisted_reads(&session).await;
    let _ = room_cache
        .pagination()
        .run_backwards_once(100)
        .await
        .unwrap();
    let resident_after = persisted_reads(&session).await;
    let resident_rows = resident_after.body_rows_decoded - resident_before.body_rows_decoded;
    let resident_opens = resident_after.chunk_body_opens - resident_before.chunk_body_opens;
    assert_eq!(
        resident_rows, 0,
        "resident timeline revisit must not read bodies"
    );
    assert_eq!(resident_opens, 0);

    drop(subscriber);
    force_unload(&client).await;
    let before_second_walk = persisted_reads(&session).await;
    let second_wall = std::time::Instant::now();
    let (_initial, _subscriber) = room_cache.subscribe().await.unwrap();
    let mut walk_batches = 0usize;
    loop {
        walk_batches += 1;
        assert!(
            walk_batches <= 30,
            "evicted timeline walk did not reach start"
        );
        if room_cache
            .pagination()
            .run_backwards_once(200)
            .await
            .unwrap()
            .reached_start
        {
            break;
        }
    }
    let restored_events = room_cache.events().await.unwrap().len();
    let after_second_walk = persisted_reads(&session).await;
    let second_walk_wall_s = second_wall.elapsed().as_secs_f64();
    let second_walk_rows =
        after_second_walk.body_rows_decoded - before_second_walk.body_rows_decoded;
    let second_walk_opens =
        after_second_walk.chunk_body_opens - before_second_walk.chunk_body_opens;
    let second_walk_bounded =
        after_second_walk.bounded_chunk_body_opens - before_second_walk.bounded_chunk_body_opens;
    assert_eq!(restored_events, TOTAL_EVENTS);
    assert_eq!(second_walk_rows, TOTAL_EVENTS as u64);
    assert_eq!(second_walk_bounded, 0);
    assert_eq!(second_walk_opens, event_chunks as u64);
    println!(
        "ISSUE2783 timeline first_rows={first_walk_rows} first_opens={first_walk_opens} first_bounded={first_walk_bounded} first_wall_s={first_walk_wall_s:.4} resident_rows={resident_rows} resident_opens={resident_opens} restore_rows={second_walk_rows} restore_opens={second_walk_opens} restore_bounded={second_walk_bounded} restore_wall_s={second_walk_wall_s:.4}"
    );
}

/// Repeatable synthetic benchmark comparing post-#2646 baseline (1 page = 100
/// events per commit) against multi-page history batching (500, 1000, 2000
/// events per commit) through the real `run_history_crawl_page` path over
/// encrypted SQLite persisted chunks and an encrypted Tantivy ngram(2, 4) index:
/// - 1 room × 10,000 events (with 6% edits/redactions)
/// - 200 rooms × 700 events (completed and interrupted mid-crawl)
///
/// Run in release mode for realistic CPU numbers:
/// `cargo test --release -p koushi-core --lib search_crawler::tests::history_batching::benchmark_ -- --ignored --nocapture --test-threads=1`
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "explicit #2688 synthetic history-batching benchmark"]
async fn benchmark_history_commit_batching_single_room_and_multi_room() {
    use matrix_sdk::deserialized_responses::TimelineEvent;
    use matrix_sdk::linked_chunk::{ChunkIdentifier, LinkedChunkId, Position, Update};
    use matrix_sdk::ruma::{OwnedRoomId, events::AnySyncTimelineEvent, serde::Raw};

    async fn seed_persisted_chunks(
        client: &matrix_sdk::Client,
        room_ids: &[OwnedRoomId],
        events_per_room: usize,
        include_edits_and_redactions: bool,
    ) {
        let cache_store = client.event_cache_store().lock().await.unwrap();
        let guard = cache_store.as_clean().unwrap();
        for (r_idx, room_id) in room_ids.iter().enumerate() {
            let mut updates = vec![Update::Clear];
            let mut prev_chunk: Option<ChunkIdentifier> = None;
            let mut chunk_seq = 0u64;
            let mut idx = 0usize;
            while idx < events_per_room {
                let end = (idx + 100).min(events_per_room);
                let mut items = Vec::with_capacity(end - idx);
                for n in idx..end {
                    let event_id = format!("$b{r_idx}e{n}:example.invalid");
                    let raw_json = if include_edits_and_redactions && n > 10 && n % 33 == 0 {
                        let target = format!("$b{r_idx}e{}:example.invalid", n - 3);
                        serde_json::json!({
                            "type": "m.room.redaction",
                            "event_id": event_id,
                            "sender": "@bench:example.invalid",
                            "origin_server_ts": (n + 1) as u64 * 1000,
                            "redacts": target,
                            "content": {}
                        })
                    } else if include_edits_and_redactions && n > 10 && n % 33 == 1 {
                        let target = format!("$b{r_idx}e{}:example.invalid", n - 2);
                        serde_json::json!({
                            "type": "m.room.message",
                            "event_id": event_id,
                            "sender": "@bench:example.invalid",
                            "origin_server_ts": (n + 1) as u64 * 1000,
                            "content": {
                                "msgtype": "m.text",
                                "body": format!("* edited synthetic benchword room{r_idx} msg{n}"),
                                "m.new_content": {
                                    "msgtype": "m.text",
                                    "body": format!("edited synthetic benchword room{r_idx} msg{n}")
                                },
                                "m.relates_to": {
                                    "rel_type": "m.replace",
                                    "event_id": target
                                }
                            }
                        })
                    } else {
                        serde_json::json!({
                            "type": "m.room.message",
                            "event_id": event_id,
                            "sender": "@bench:example.invalid",
                            "origin_server_ts": (n + 1) as u64 * 1000,
                            "content": {
                                "msgtype": "m.text",
                                "body": format!("synthetic history benchword room{r_idx} msg{n} needle{:04}", n % 1000)
                            }
                        })
                    };
                    let raw: Raw<AnySyncTimelineEvent> = serde_json::from_value(raw_json).unwrap();
                    items.push(TimelineEvent::from_plaintext(raw));
                }
                let chunk_id = ChunkIdentifier::new(chunk_seq);
                updates.push(Update::NewItemsChunk {
                    previous: prev_chunk,
                    new: chunk_id,
                    next: None,
                });
                updates.push(Update::PushItems {
                    at: Position::new(chunk_id, 0),
                    items,
                });
                prev_chunk = Some(chunk_id);
                chunk_seq += 1;
                idx = end;
            }
            guard
                .handle_linked_chunk_updates(LinkedChunkId::Room(room_id), updates)
                .await
                .unwrap();
        }
    }

    async fn run_room_set_workload(
        label: &str,
        rooms_count: usize,
        events_per_room: usize,
        commit_batch_events: usize,
        interrupt_halfway: bool,
    ) {
        let index_dir = tempfile::tempdir().unwrap();
        let sdk_dir = tempfile::tempdir().unwrap();
        let cache_dir = tempfile::tempdir().unwrap();
        let server = MatrixMockServer::new().await;
        let store = matrix_sdk::search_index::SearchIndexStoreKind::encrypted_directory_ngram(
            index_dir.path().to_owned(),
            "synthetic-bench-key".into(),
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

        let room_ids: Vec<OwnedRoomId> = (0..rooms_count)
            .map(|r| OwnedRoomId::try_from(format!("!bench{r:03}:example.invalid")).unwrap())
            .collect();
        server
            .mock_sync()
            .ok_and_run(&client, |builder| {
                for room_id in &room_ids {
                    builder.add_joined_room(JoinedRoomBuilder::new(room_id));
                }
            })
            .await;
        seed_persisted_chunks(&client, &room_ids, events_per_room, true).await;
        let session = indexed_session_for(&client, &server, index_dir.path());

        let limits = HistoryCommitLimits {
            max_events: commit_batch_events,
            max_bytes: usize::MAX,
            max_elapsed: Duration::from_secs(3600),
            max_pages: if commit_batch_events <= 100 { 1 } else { 64 },
        };
        let target_events_per_room = if interrupt_halfway {
            (events_per_room / 2) as u64
        } else {
            u64::MAX
        };

        let diag_before = client.search_index().diagnostics().await;
        let cpu_before = process_cpu_seconds();
        let wall_before = std::time::Instant::now();

        let mut total_commits = 0usize;
        let mut total_merges = 0usize;
        let mut segments_rewritten = 0usize;
        let mut first_searchable_ms: Option<f64> = None;

        for room_id in &room_ids {
            let mut segs_before = segment_ids_on_disk(index_dir.path(), room_id);
            let mut checkpoint = HistoryCrawlCheckpoint::new(
                room_id.to_string(),
                SearchCrawlerSettings::default(),
                1,
                true,
            );
            checkpoint.commit_limits = limits;
            loop {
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
                    panic!("benchmark crawl failed for {room_id}");
                };
                let segs_after = segment_ids_on_disk(index_dir.path(), room_id);
                if segs_after != segs_before {
                    total_commits += 1;
                    let vanished = segs_before.difference(&segs_after).count();
                    if vanished > 0 {
                        total_merges += 1;
                        segments_rewritten += vanished;
                    }
                    segs_before = segs_after;
                    if first_searchable_ms.is_none() {
                        first_searchable_ms = Some(wall_before.elapsed().as_secs_f64() * 1000.0);
                    }
                }
                checkpoint = next;
                if completed || checkpoint.processed >= target_events_per_room {
                    break;
                }
            }
        }

        let cpu_s = process_cpu_seconds() - cpu_before;
        let wall_s = wall_before.elapsed().as_secs_f64();
        let diag_after = client.search_index().diagnostics().await;
        let decrypted_bytes = diag_after.decrypted_bytes_total - diag_before.decrypted_bytes_total;
        let disk_bytes = dir_size_bytes(index_dir.path());
        let max_segments = room_ids
            .iter()
            .map(|r| segment_ids_on_disk(index_dir.path(), r).len())
            .max()
            .unwrap_or(0);

        let mut room_search_ms = Vec::new();
        for q in 0..20 {
            let needle = format!("needle{:04}", (q * 17) % 1000);
            let t0 = std::time::Instant::now();
            let _ = koushi_sdk::search_message_candidates_scoped(
                &session,
                &needle,
                koushi_sdk::MatrixSearchScope::CurrentRoom {
                    room_id: room_ids[0].to_string(),
                },
                20,
            )
            .await
            .unwrap();
            room_search_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
        }
        let mut global_search_ms = Vec::new();
        for q in 0..5 {
            let needle = format!("needle{:04}", (q * 29) % 1000);
            let t0 = std::time::Instant::now();
            let _ = koushi_sdk::search_message_candidates(&session, &needle, 20)
                .await
                .unwrap();
            global_search_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
        }

        println!(
            "BENCH workload={label} batch_events={commit_batch_events} interrupted={interrupt_halfway} \
             commits={total_commits} merges={total_merges} segs_rewritten={segments_rewritten} \
             max_segs_per_room={max_segments} cpu_s={cpu_s:.3} wall_s={wall_s:.3} \
             first_searchable_ms={:.1} disk_bytes={disk_bytes} decrypted_bytes={decrypted_bytes} \
             peak_rss_kib={} room_p95_ms={:.2} global_p95_ms={:.2}",
            first_searchable_ms.unwrap_or(0.0),
            process_peak_rss_kib(),
            p95_ms(&mut room_search_ms),
            p95_ms(&mut global_search_ms),
        );
    }

    for batch_size in [100, 500, 1_000, 2_000] {
        run_room_set_workload("1room_10k", 1, 10_000, batch_size, false).await;
    }
    for batch_size in [100, 1_000] {
        run_room_set_workload("200rooms_700", 200, 700, batch_size, false).await;
        run_room_set_workload("200rooms_700_interrupted", 200, 700, batch_size, true).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "explicit #2688 synthetic 100k-event history-batching benchmark"]
async fn benchmark_history_commit_batching_100k_single_room() {
    use matrix_sdk::deserialized_responses::TimelineEvent;
    use matrix_sdk::linked_chunk::{ChunkIdentifier, LinkedChunkId, Position, Update};
    use matrix_sdk::ruma::{events::AnySyncTimelineEvent, serde::Raw};

    for commit_batch_events in [100, 1_000, 2_000] {
        let index_dir = tempfile::tempdir().unwrap();
        let sdk_dir = tempfile::tempdir().unwrap();
        let cache_dir = tempfile::tempdir().unwrap();
        let server = MatrixMockServer::new().await;
        let store = matrix_sdk::search_index::SearchIndexStoreKind::encrypted_directory_ngram(
            index_dir.path().to_owned(),
            "synthetic-bench100k-key".into(),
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

        let room_id = room_id!("!bench100k:example.invalid");
        server
            .mock_sync()
            .ok_and_run(&client, |builder| {
                builder.add_joined_room(JoinedRoomBuilder::new(room_id));
            })
            .await;

        // Seed 100k events into SQLite in 100-event chunks (1,000 linked chunks).
        let total_events = 100_000usize;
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
            while idx < total_events {
                let end = (idx + 100).min(total_events);
                let mut items = Vec::with_capacity(end - idx);
                for n in idx..end {
                    let event_id = format!("$b100k_{n}:example.invalid");
                    let raw: Raw<AnySyncTimelineEvent> = serde_json::from_value(serde_json::json!({
                        "type": "m.room.message",
                        "event_id": event_id,
                        "sender": "@bench:example.invalid",
                        "origin_server_ts": (n + 1) as u64 * 1000,
                        "content": {
                            "msgtype": "m.text",
                            "body": format!("synthetic history benchword msg{n} needle{:04}", n % 1000)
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
        let limits = HistoryCommitLimits {
            max_events: commit_batch_events,
            max_bytes: usize::MAX,
            max_elapsed: Duration::from_secs(3600),
            max_pages: if commit_batch_events <= 100 { 1 } else { 64 },
        };

        let diag_before = client.search_index().diagnostics().await;
        let cpu_before = process_cpu_seconds();
        let wall_before = std::time::Instant::now();

        let mut total_commits = 0usize;
        let mut total_merges = 0usize;
        let mut segments_rewritten = 0usize;
        let mut first_searchable_ms: Option<f64> = None;
        let mut segs_before = segment_ids_on_disk(index_dir.path(), room_id);

        let mut checkpoint = HistoryCrawlCheckpoint::new(
            room_id.to_string(),
            SearchCrawlerSettings::default(),
            1,
            true,
        );
        checkpoint.commit_limits = limits;
        loop {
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
                panic!("100k benchmark crawl failed");
            };
            let segs_after = segment_ids_on_disk(index_dir.path(), room_id);
            if segs_after != segs_before {
                total_commits += 1;
                let vanished = segs_before.difference(&segs_after).count();
                if vanished > 0 {
                    total_merges += 1;
                    segments_rewritten += vanished;
                }
                segs_before = segs_after;
                if first_searchable_ms.is_none() {
                    first_searchable_ms = Some(wall_before.elapsed().as_secs_f64() * 1000.0);
                }
            }
            checkpoint = next;
            if completed {
                break;
            }
        }

        let cpu_s = process_cpu_seconds() - cpu_before;
        let wall_s = wall_before.elapsed().as_secs_f64();
        let diag_after = client.search_index().diagnostics().await;
        let decrypted_bytes = diag_after.decrypted_bytes_total - diag_before.decrypted_bytes_total;
        let disk_bytes = dir_size_bytes(index_dir.path());
        let final_segs = segment_ids_on_disk(index_dir.path(), room_id).len();
        let mut room_search_ms = Vec::new();
        for q in 0..20 {
            let needle = format!("needle{:04}", (q * 17) % 1000);
            let t0 = std::time::Instant::now();
            let _ = koushi_sdk::search_message_candidates_scoped(
                &session,
                &needle,
                koushi_sdk::MatrixSearchScope::CurrentRoom {
                    room_id: room_id.to_string(),
                },
                20,
            )
            .await
            .unwrap();
            room_search_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
        }
        println!(
            "BENCH workload=1room_100k batch_events={commit_batch_events} \
             commits={total_commits} merges={total_merges} segs_rewritten={segments_rewritten} \
             final_segs={final_segs} cpu_s={cpu_s:.3} wall_s={wall_s:.3} first_searchable_ms={:.1} \
             disk_bytes={disk_bytes} decrypted_bytes={decrypted_bytes} \
             peak_rss_kib={} room_p95_ms={:.2}",
            first_searchable_ms.unwrap_or(0.0),
            process_peak_rss_kib(),
            p95_ms(&mut room_search_ms),
        );
    }
}

/// #2688: timeline pagination can repair the gap and load the older chunks
/// before the crawler's repair turn runs. The room-wide paginator then reports
/// the start of the room without returning those resident events, so the crawl
/// must still read them from its committed position before completing.
#[tokio::test]
async fn gap_repaired_by_the_timeline_first_still_crawls_the_resident_older_events() {
    let server = MatrixMockServer::new().await;
    let index_dir = tempfile::tempdir().unwrap();
    let store = matrix_sdk::search_index::SearchIndexStoreKind::encrypted_directory_ngram(
        index_dir.path().to_owned(),
        "synthetic-resident-key".into(),
        2,
        4,
    )
    .unwrap();
    let client = server
        .client_builder()
        .on_builder(|builder| builder.search_index_store(store))
        .build()
        .await;
    let room_id = room_id!("!resident-gap:example.invalid");
    let f = EventFactory::new()
        .room(room_id)
        .sender(user_id!("@writer:example.invalid"));
    let target = event_id!("$resident-target:example.invalid");
    server
        .mock_sync()
        .ok_and_run(&client, |builder| {
            builder.add_joined_room(
                JoinedRoomBuilder::new(room_id)
                    .add_timeline_event(f.text_msg("secretdeletedbody").event_id(target))
                    .add_timeline_event(
                        f.text_msg("residentoldbody")
                            .event_id(event_id!("$resident-old:example.invalid")),
                    ),
            );
        })
        .await;
    let (room_cache, _drop_handles) = client.event_cache().unwrap().room(room_id).await.unwrap();
    let (_events, _subscriber) = room_cache.subscribe().await.unwrap();
    server
        .mock_sync()
        .ok_and_run(&client, |builder| {
            builder.add_joined_room(
                JoinedRoomBuilder::new(room_id)
                    .set_timeline_limited()
                    .set_timeline_prev_batch("resident-prev")
                    .add_timeline_event(
                        f.text_msg("residentnewbody")
                            .event_id(event_id!("$resident-new:example.invalid")),
                    ),
            );
        })
        .await;
    let session = indexed_session_for(&client, &server, index_dir.path());
    tokio::time::timeout(Duration::from_secs(20), async {
        while count_search_hits(&session, room_id, "residentnewbody")
            .await
            .is_empty()
        {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("SDK search_indexing_task should finish setup indexing before clear");
    client.search_index().clear().await.unwrap();
    // No end token: this one response reaches the start of the room, and it
    // does not repeat the events older than the gap.
    server
        .mock_room_messages()
        .match_from("resident-prev")
        .ok(RoomMessagesResponseTemplate::default().events(vec![
            f.redaction(target)
                .event_id(event_id!("$resident-redact:example.invalid"))
                .into_raw_timeline(),
            f.text_msg("residentgapbody")
                .event_id(event_id!("$resident-gap-msg:example.invalid"))
                .into_raw_timeline(),
        ]))
        .mock_once()
        .mount()
        .await;

    let checkpoint = HistoryCrawlCheckpoint::new(
        room_id.to_string(),
        SearchCrawlerSettings::default(),
        1,
        true,
    );
    let HistoryCrawlPageResult::Success {
        checkpoint,
        completed,
        ..
    } = run_history_crawl_page(session.clone(), AccountWorkScheduler::default(), checkpoint).await
    else {
        panic!("the walk down to the gap should succeed");
    };
    assert!(!completed);
    assert_eq!(checkpoint.history_source, CrawlHistorySource::Network);
    assert_eq!(checkpoint.processed, 1);

    // The timeline repairs the gap and loads everything below it.
    for _ in 0..10 {
        if room_cache
            .pagination()
            .run_backwards_once(100)
            .await
            .unwrap()
            .reached_start
        {
            break;
        }
    }
    assert!(
        room_cache.events().await.unwrap().iter().any(|event| event
            .event_id()
            .is_some_and(|id| id.as_str() == "$resident-old:example.invalid")),
        "the older events are resident before the crawler's repair turn"
    );

    let HistoryCrawlPageResult::Success {
        checkpoint,
        completed,
        ..
    } = run_history_crawl_page(session.clone(), AccountWorkScheduler::default(), checkpoint).await
    else {
        panic!("the repair turn should succeed");
    };
    assert!(completed);
    assert_eq!(
        checkpoint.processed, 5,
        "the new event, the redaction, the gap message and both older events"
    );
    for needle in ["residentnewbody", "residentgapbody", "residentoldbody"] {
        assert!(
            !count_search_hits(&session, room_id, needle)
                .await
                .is_empty(),
            "expected a search hit for {needle}"
        );
    }
    assert!(
        count_search_hits(&session, room_id, "secretdeletedbody")
            .await
            .is_empty()
    );
}

#[tokio::test]
async fn duplicate_delivery_after_receipt_eviction_commits_nothing() {
    let room_id = room_id!("!evicted-receipt:example.invalid");
    let (server, client, session, index_dir, _sdk_dir, _cache_dir) =
        setup_persisted_room(room_id, 300, "evictionword").await;
    let events = koushi_sdk::persisted_room_event_page(
        &session,
        room_id.as_str(),
        None,
        300,
        koushi_diagnostics::HistoryOrigin::Crawler,
    )
    .await
    .unwrap()
    .events;
    assert_eq!(events.len(), 300);
    let duplicate = EventFactory::new()
        .room(room_id)
        .sender(user_id!("@writer:example.invalid"))
        .text_msg("* editedevictionword")
        .edit(
            event_id!("$hist-newest:example.invalid"),
            matrix_sdk::ruma::events::room::message::RoomMessageEventContentWithoutRelation::text_plain("editedevictionword"),
        )
        .event_id(event_id!("$receipt-edit:example.invalid"))
        .into_event();
    server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(room_id).add_timeline_event(duplicate.raw().clone()),
        )
        .await;
    tokio::time::timeout(Duration::from_secs(20), async {
        while count_search_hits(&session, room_id, "editedevictionword")
            .await
            .is_empty()
        {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("SDK subscriber indexed the edit before evicting its receipt");
    koushi_sdk::index_room_events_now(&session, room_id.as_str(), vec![duplicate.clone()])
        .await
        .unwrap();
    // 299 distinct roots follow the target, beyond the SDK's 256 receipts.
    koushi_sdk::index_room_events_now(
        &session,
        room_id.as_str(),
        events.into_iter().skip(1).collect(),
    )
    .await
    .unwrap();
    let commit_before = commit_record(index_dir.path(), room_id);
    koushi_sdk::index_room_events_now(&session, room_id.as_str(), vec![duplicate])
        .await
        .unwrap();
    assert_eq!(
        commit_record(index_dir.path(), room_id),
        commit_before,
        "an evicted receipt must not turn an unchanged edit into another commit"
    );
    let candidates = count_search_hits(&session, room_id, "editedevictionword").await;
    let [candidate] = candidates.as_slice() else {
        panic!("expected exactly one index candidate after replay: {candidates:?}");
    };
    // Literal candidates retain the current revision ID for pagination.
    // Resolve it as production search does to verify the displayed root ID.
    let hit = koushi_sdk::resolve_cached_message(&session, room_id.as_str(), candidate)
        .await
        .unwrap()
        .expect("the replayed candidate resolves to its cached message");
    assert_eq!(hit.event_id, "$hist-newest:example.invalid");
    assert_eq!(hit.current_event_id, "$receipt-edit:example.invalid");
    assert!(
        count_search_hits(&session, room_id, "newest")
            .await
            .is_empty()
    );
}

fn delete_files_on_disk(index_dir: &Path, room_id: &matrix_sdk::ruma::RoomId) -> Vec<String> {
    std::fs::read_dir(index_dir.join(room_id.as_str()))
        .into_iter()
        .flatten()
        .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
        .filter(|name| name.ends_with(".del"))
        .collect()
}

/// #2688: the durable cursor survives the store-to-network transition, so a
/// fresh process (without the SDK's in-memory receipts) resumes below the
/// committed prefix and writes no replacement for its edited documents.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cold_restart_after_the_network_handoff_does_not_rewrite_committed_edits() {
    cold_restart_at_network_handoff(true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cold_restart_between_index_commit_and_progress_save_rewrites_nothing() {
    cold_restart_at_network_handoff(false).await;
}

async fn cold_restart_at_network_handoff(save_progress: bool) {
    use crate::search::{CrawlerRoomsNotification, SearchActor};
    use crate::store::test_support::{file_store_actor, make_key_id};

    let server = MatrixMockServer::new().await;
    let index_dir = tempfile::tempdir().unwrap();
    let sdk_dir = tempfile::tempdir().unwrap();
    let cache_dir = tempfile::tempdir().unwrap();
    let build_client = || async {
        let store = matrix_sdk::search_index::SearchIndexStoreKind::encrypted_directory_ngram(
            index_dir.path().to_owned(),
            "synthetic-cold-key".into(),
            2,
            4,
        )
        .unwrap();
        server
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
            .await
    };
    let room_id = room_id!("!cold-handoff:example.invalid");
    let f = EventFactory::new()
        .room(room_id)
        .sender(user_id!("@writer:example.invalid"));
    let root = event_id!("$cold-root:example.invalid");

    let client = build_client().await;
    server
        .mock_sync()
        .ok_and_run(&client, |builder| {
            builder.add_joined_room(
                JoinedRoomBuilder::new(room_id)
                    .set_timeline_limited()
                    .set_timeline_prev_batch("cold-prev")
                    .add_timeline_event(f.text_msg("originalversion").event_id(root))
                    .add_timeline_event(
                        f.text_msg("* editedversion")
                            .edit(
                                root,
                                matrix_sdk::ruma::events::room::message::RoomMessageEventContentWithoutRelation::text_plain(
                                    "editedversion",
                                ),
                            )
                            .event_id(event_id!("$cold-edit:example.invalid")),
                    ),
            );
        })
        .await;
    let session = indexed_session_for(&client, &server, index_dir.path());
    tokio::time::timeout(Duration::from_secs(20), async {
        while count_search_hits(&session, room_id, "editedversion")
            .await
            .is_empty()
        {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("SDK search_indexing_task should finish setup indexing before clear");
    client.search_index().clear().await.unwrap();

    let data_dir = tempfile::tempdir().unwrap();
    let cred_dir = tempfile::tempdir().unwrap();
    let key_id = make_key_id();
    let store = file_store_actor(&data_dir, &cred_dir);
    let instance = store.search_index_instance(&key_id).unwrap();
    let notification = || CrawlerRoomsNotification {
        room_ids: vec![room_id.to_string()],
        latest_event_ids: [(room_id.to_string(), "$cold-edit:example.invalid".to_owned())]
            .into_iter()
            .collect(),
        disabled_room_ids: Default::default(),
        reopened_room_ids: Default::default(),
        indexing_held: false,
        settings: SearchCrawlerSettings::default(),
    };

    let (action_tx, _action_rx) = tokio::sync::mpsc::channel(128);
    let (event_tx, _event_rx) = tokio::sync::broadcast::channel(32);
    let (_tx, msg_rx) = tokio::sync::mpsc::channel(32);
    let mut actor = SearchActor::new_for_crawl_test(
        session.clone(),
        action_tx,
        event_tx,
        msg_rx,
        AccountWorkScheduler::default(),
        (store.clone(), key_id.clone(), instance.clone()),
    );
    actor.handle_rooms_available_for_test(notification()).await;
    let checkpoint = actor.pop_crawl_checkpoint_for_test().unwrap();
    let result =
        run_history_crawl_page(session.clone(), AccountWorkScheduler::default(), checkpoint).await;
    let HistoryCrawlPageResult::Success { checkpoint, .. } = &result else {
        panic!("the walk down to the gap should succeed");
    };
    assert_eq!(checkpoint.history_source, CrawlHistorySource::Network);
    assert_eq!(checkpoint.processed, 2);
    if save_progress {
        actor.handle_crawl_result_for_test(result).await;
    } else {
        // Simulate interruption after the Tantivy acknowledgement but before
        // the actor receives the result and saves its progress.
        drop(result);
    }
    drop(actor);
    drop(session);
    drop(client);

    let client = build_client().await;
    let session = indexed_session_for(&client, &server, index_dir.path());
    let segments_before = segment_ids_on_disk(index_dir.path(), room_id);
    assert_eq!(segments_before.len(), 1);
    // Applying the edit already deleted from the segment once.
    let deletes_before = delete_files_on_disk(index_dir.path(), room_id);
    let loaded = store.load_search_progress(&key_id).unwrap();
    assert_eq!(
        loaded
            .as_ref()
            .and_then(|progress| progress.room(room_id.as_str()))
            .and_then(|room| room.resume_checkpoint.as_ref())
            .is_some(),
        save_progress,
    );
    // An empty page with a new token must keep the gap repair queued.
    server
        .mock_room_messages()
        .match_from("cold-prev")
        .ok(RoomMessagesResponseTemplate::default().end_token("cold-advanced"))
        .mock_once()
        .mount()
        .await;
    // Keep the room incomplete so completion merge cannot hide rewrites.
    server
        .mock_room_messages()
        .match_from("cold-advanced")
        .ok(RoomMessagesResponseTemplate::default()
            .events(vec![
                f.text_msg("olderbody")
                    .event_id(event_id!("$cold-older:example.invalid")),
            ])
            .end_token("cold-older"))
        .mock_once()
        .mount()
        .await;
    let (action_tx, _action_rx) = tokio::sync::mpsc::channel(128);
    let (event_tx, _event_rx) = tokio::sync::broadcast::channel(32);
    let (_tx, msg_rx) = tokio::sync::mpsc::channel(32);
    let mut actor = SearchActor::new_for_crawl_test(
        session.clone(),
        action_tx,
        event_tx,
        msg_rx,
        AccountWorkScheduler::default(),
        (store.clone(), key_id.clone(), instance.clone()),
    );
    if let Some(loaded) = loaded {
        actor.adopt_loaded_progress(loaded, instance.clone());
    }
    actor.handle_rooms_available_for_test(notification()).await;

    // Find the gap (replaying the batch if not saved), advance the empty
    // page's continuation, then fetch and index older history.
    let commit_before = commit_record(index_dir.path(), room_id);
    for turn in 0..3 {
        let checkpoint = actor.pop_crawl_checkpoint_for_test().unwrap();
        assert_eq!(checkpoint.resumed_from_durable, save_progress);
        if turn == 0 {
            assert_eq!(checkpoint.processed, if save_progress { 2 } else { 0 });
        }
        let result =
            run_history_crawl_page(session.clone(), AccountWorkScheduler::default(), checkpoint)
                .await;
        assert!(matches!(
            result,
            HistoryCrawlPageResult::Success {
                completed: false,
                ..
            }
        ));
        if turn == 1 {
            let HistoryCrawlPageResult::Success { checkpoint, .. } = &result else {
                unreachable!();
            };
            assert_eq!(checkpoint.processed, 2);
            assert!(checkpoint.network_pin.is_some());
        }
        actor.handle_crawl_result_for_test(result).await;
        if turn == 0 {
            assert_eq!(
                commit_record(index_dir.path(), room_id),
                commit_before,
                "a cold replay of the committed batch must not commit"
            );
        }
    }

    let checkpoint = actor.pop_crawl_checkpoint_for_test().unwrap();
    assert_eq!(
        checkpoint.processed, 3,
        "only the older event is read after the restart"
    );
    assert!(segment_ids_on_disk(index_dir.path(), room_id).is_superset(&segments_before));
    assert_eq!(
        delete_files_on_disk(index_dir.path(), room_id),
        deletes_before,
        "neither the saved nor the unsaved prefix is rewritten"
    );
    assert_eq!(
        count_search_hits(&session, room_id, "editedversion")
            .await
            .len(),
        1
    );
    assert_eq!(
        count_search_hits(&session, room_id, "olderbody")
            .await
            .len(),
        1
    );
}

/// #2688: other commits to the room can overtake every lookup. The crawler must
/// then still write only what the index lacks, not the whole batch: here the
/// receipts of 300 unchanged messages are evicted, so nothing else hides them.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn replay_overtaken_by_other_commits_writes_only_the_missing_documents() {
    let room_id = room_id!("!contended-replay:example.invalid");
    // Unencrypted, so the commit record tells how much each commit wrote.
    let store = |directory: &Path| {
        matrix_sdk::search_index::SearchIndexStoreKind::UnencryptedDirectory(directory.to_owned())
    };
    let (_server, client, session, index_dir, _sdk_dir, _cache_dir) =
        setup_persisted_room_in(room_id, 300, "contendedword", store).await;
    let mut events = koushi_sdk::persisted_room_event_page(
        &session,
        room_id.as_str(),
        None,
        300,
        koushi_diagnostics::HistoryOrigin::Crawler,
    )
    .await
    .unwrap()
    .events;
    assert_eq!(events.len(), 300);
    koushi_sdk::index_room_events_now(&session, room_id.as_str(), events.clone())
        .await
        .unwrap();

    let contender = ContendingWriter::start(&client, index_dir.path(), room_id).await;
    let before = contender.commits();
    koushi_sdk::index_room_events_now(&session, room_id.as_str(), events.clone())
        .await
        .unwrap();
    assert!(contender.commits() > before, "the replay must be contended");
    assert_eq!(
        contender.foreign_commits().await,
        0,
        "an overtaken replay of unchanged history must not commit"
    );

    let missing = EventFactory::new()
        .room(room_id)
        .sender(user_id!("@writer:example.invalid"))
        .text_msg("missingneedle")
        .event_id(event_id!("$missing:example.invalid"))
        .into_event();
    {
        let store = client.event_cache_store().lock().await.unwrap();
        let store = store.as_clean().unwrap();
        store.save_event(room_id, missing.clone()).await.unwrap();
    }
    events.push(missing);
    let contender = ContendingWriter::start(&client, index_dir.path(), room_id).await;
    for _ in 0..2 {
        koushi_sdk::index_room_events_now(&session, room_id.as_str(), events.clone())
            .await
            .unwrap();
    }
    let written = contender.foreign_writes().await;
    assert_eq!(
        written.commits, 1,
        "one missing document is one commit, and its replay is none"
    );
    // The added document and its commit. Rewriting the 300 unchanged messages
    // in the same commit would delete and add each of them.
    assert_eq!(
        written.operations,
        Some(2),
        "the commit must hold the missing document only"
    );
    assert_eq!(
        count_search_hits(&session, room_id, "missingneedle").await,
        ["$missing:example.invalid"]
    );
}

/// #2770 workstream B: end-to-end persisted history crawl pages and cold replay
/// against an encrypted room index with its search key avoid full Tantivy
/// reader construction across generations and replays.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn crawler_pages_and_replay_avoid_full_reader_builds_on_encrypted_index() {
    let room_id = room_id!("!crawl-fast-membership:example.invalid");
    let (server, client, _keyless_session, index_dir, _sdk_dir, _cache_dir) =
        setup_persisted_room(room_id, 250, "fastcrawlword").await;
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

    let first_commits = crawl_counting_commits(&session, index_dir.path(), room_id).await;
    assert!(
        first_commits >= 2,
        "expected multiple crawled commit batches"
    );

    let after_first = session.search_membership_diagnostics();
    assert_eq!(after_first.reader_builds_total, 0);
    assert_eq!(after_first.fallback_lookups_total, 0);
    assert!(after_first.fast_hits_total >= 2);

    // Cold replay of the entire room must commit nothing and build zero readers.
    let replay_commits = crawl_counting_commits(&session, index_dir.path(), room_id).await;
    assert_eq!(
        replay_commits, 0,
        "replaying indexed history must not commit"
    );

    let after_replay = session.search_membership_diagnostics();
    assert_eq!(after_replay.reader_builds_total, 0);
    assert_eq!(after_replay.fallback_lookups_total, 0);
    assert_eq!(
        after_replay.effective_writes_total,
        after_first.effective_writes_total
    );
    assert_eq!(
        client
            .get_room(room_id)
            .unwrap()
            .search("fastcrawlword", 1, None)
            .await
            .unwrap()
            .total_count,
        250
    );
}

/// #2780: a disabled room is excluded from automatic and manual history
/// crawling, and re-enabling catches up from the durable checkpoint.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn disabled_room_skips_crawl_and_re_enable_catches_up() {
    use crate::search::{CrawlerRoomsNotification, SearchActor, SearchActorMessage};
    use crate::store::test_support::{file_store_actor, make_key_id};
    use koushi_protocol::ids::{RequestId, RuntimeConnectionId};

    let room_id = room_id!("!disabled-crawl:example.invalid");
    let (_server, _client, session, _index_dir, _sdk_dir, _cache_dir) =
        setup_persisted_room(room_id, 8, "policycrawl").await;
    let data_dir = tempfile::tempdir().unwrap();
    let cred_dir = tempfile::tempdir().unwrap();
    let key_id = make_key_id();
    let store = file_store_actor(&data_dir, &cred_dir);
    let instance = store.search_index_instance(&key_id).unwrap();
    let settings = SearchCrawlerSettings::default();
    let disabled: BTreeSet<String> = [room_id.to_string()].into_iter().collect();

    let (action_tx, mut action_rx) = tokio::sync::mpsc::channel(128);
    let (event_tx, _event_rx) = tokio::sync::broadcast::channel(32);
    let (_tx, msg_rx) = tokio::sync::mpsc::channel(32);
    let mut actor = SearchActor::new_for_crawl_test(
        session.clone(),
        action_tx,
        event_tx,
        msg_rx,
        AccountWorkScheduler::default(),
        (store.clone(), key_id.clone(), instance.clone()),
    );
    actor
        .handle_rooms_available_for_test(CrawlerRoomsNotification {
            room_ids: vec![room_id.to_string()],
            latest_event_ids: [(
                room_id.to_string(),
                "$hist-newest:example.invalid".to_owned(),
            )]
            .into_iter()
            .collect(),
            disabled_room_ids: disabled.clone(),
            reopened_room_ids: Default::default(),
            indexing_held: false,
            settings: settings.clone(),
        })
        .await;
    assert!(
        actor.pop_crawl_checkpoint_for_test().is_none(),
        "disabled room must not enter the crawl queue"
    );
    actor
        .handle_actor_message_for_test(SearchActorMessage::StartHistoryCrawl {
            request_id: RequestId {
                connection_id: RuntimeConnectionId(1),
                sequence: 1,
            },
            room_id: room_id.to_string(),
            settings: settings.clone(),
        })
        .await;
    assert!(
        actor.pop_crawl_checkpoint_for_test().is_none(),
        "manual crawl must be rejected while disabled"
    );
    let actions: Vec<_> = std::iter::from_fn(|| action_rx.try_recv().ok())
        .flatten()
        .collect();
    assert!(
        actions
            .iter()
            .any(|action| matches!(action, koushi_state::AppAction::HistoryCrawlStopped { .. })),
        "rejected manual crawl settles the room row"
    );
    assert!(
        count_search_hits(&session, room_id, "policycrawl")
            .await
            .is_empty()
    );

    actor
        .handle_rooms_available_for_test(CrawlerRoomsNotification {
            room_ids: vec![room_id.to_string()],
            latest_event_ids: [(
                room_id.to_string(),
                "$hist-newest:example.invalid".to_owned(),
            )]
            .into_iter()
            .collect(),
            disabled_room_ids: BTreeSet::new(),
            reopened_room_ids: Default::default(),
            indexing_held: false,
            settings,
        })
        .await;
    let checkpoint = actor
        .pop_crawl_checkpoint_for_test()
        .expect("re-enabled room catches up");
    let result =
        run_history_crawl_page(session.clone(), AccountWorkScheduler::default(), checkpoint).await;
    assert!(matches!(result, HistoryCrawlPageResult::Success { .. }));
    assert!(
        !count_search_hits(&session, room_id, "policycrawl")
            .await
            .is_empty(),
        "catch-up writes the missing documents after re-enable"
    );
}

/// Fail after a committed prefix, then count all SQLite event bodies decoded
/// while catching up the last 50 messages. No app-global counters or timing.
#[tokio::test]
async fn retry_read_budget_is_independent_of_committed_history() {
    use crate::search::{CrawlerRoomsNotification, SearchActor};
    use crate::store::test_support::{file_store_actor, make_key_id};
    for total in [350, 1350] {
        let room_id = room_id!("!read-budget:example.invalid");
        let (_server, _client, session, _index, _sdk, _cache) =
            setup_persisted_room(room_id, total, "budget").await;
        let data_dir = tempfile::tempdir().unwrap();
        let cred_dir = tempfile::tempdir().unwrap();
        let key_id = make_key_id();
        let store = file_store_actor(&data_dir, &cred_dir);
        let instance = store.search_index_instance(&key_id).unwrap();
        let settings = SearchCrawlerSettings::default();

        let (action_tx, _action_rx) = tokio::sync::mpsc::channel(128);
        let (event_tx, _event_rx) = tokio::sync::broadcast::channel(32);
        let (_tx, msg_rx) = tokio::sync::mpsc::channel(32);
        let mut actor = SearchActor::new_for_crawl_test(
            session.clone(),
            action_tx,
            event_tx,
            msg_rx,
            AccountWorkScheduler::default(),
            (store.clone(), key_id.clone(), instance),
        );

        let notify = |latest: &str| CrawlerRoomsNotification {
            room_ids: vec![room_id.to_string()],
            latest_event_ids: [(room_id.to_string(), latest.to_owned())].into(),
            disabled_room_ids: Default::default(),
            reopened_room_ids: Default::default(),
            indexing_held: false,
            settings: settings.clone(),
        };
        let latest = "$hist-newest:example.invalid";
        actor
            .handle_rooms_available_for_test(notify("$hist00000:example.invalid"))
            .await;
        let initial = actor.pop_crawl_checkpoint_for_test().unwrap();
        actor
            .handle_crawl_result_for_test(HistoryCrawlPageResult::Success {
                checkpoint: initial,
                messages: vec![],
                completed: true,
                work_permit: None,
            })
            .await;
        actor.handle_rooms_available_for_test(notify(latest)).await;
        let mut cp = actor.pop_crawl_checkpoint_for_test().unwrap();
        assert!(cp.catch_up_after.is_some());
        let prefix = (total - 50) as u64;
        while cp.processed < prefix {
            cp.commit_limits.max_events = (prefix - cp.processed) as usize;
            let prior = cp.processed;
            let result =
                run_history_crawl_page(session.clone(), AccountWorkScheduler::default(), cp).await;
            actor.handle_crawl_result_for_test(result).await;
            cp = actor.pop_crawl_checkpoint_for_test().unwrap();
            assert!(cp.processed > prior);
        }
        assert_eq!(cp.processed, prefix);
        actor
            .handle_crawl_result_for_test(HistoryCrawlPageResult::Failed {
                checkpoint: cp,
                kind: SearchCrawlerFailureKind::Sdk,
            })
            .await;
        let before = persisted_reads(&session).await;
        for _ in 0..8 {
            actor.handle_rooms_available_for_test(notify(latest)).await;
        }
        assert!(actor.pop_crawl_checkpoint_for_test().is_none());
        let waiting = persisted_reads(&session).await;
        assert_eq!(waiting.body_bytes_decoded, before.body_bytes_decoded);
        tokio::time::pause();
        tokio::time::advance(Duration::from_secs(31)).await;
        tokio::time::resume();
        actor.handle_rooms_available_for_test(notify(latest)).await;
        let mut next = actor.pop_crawl_checkpoint_for_test().unwrap();
        let mut turns = 0;
        loop {
            turns += 1;
            assert!(turns <= 5, "retry did not finish");
            let result =
                run_history_crawl_page(session.clone(), AccountWorkScheduler::default(), next)
                    .await;
            let HistoryCrawlPageResult::Success {
                checkpoint,
                completed,
                ..
            } = result
            else {
                panic!("retry failed")
            };
            if completed {
                assert_eq!(checkpoint.processed, prefix + 49);
                break;
            }
            next = checkpoint;
        }
        let after = persisted_reads(&session).await;
        let bytes = after.body_bytes_decoded - before.body_bytes_decoded;
        let rows = after.body_rows_decoded - before.body_rows_decoded;
        // 49 missing messages plus the previous completion boundary.
        assert_eq!(rows, 50);
        assert!((1..=32 * 1024).contains(&bytes));
    }
}
