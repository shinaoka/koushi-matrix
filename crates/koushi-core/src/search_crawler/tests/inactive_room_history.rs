//! #2614 headless reproduction: rooms the user never opened must not keep
//! room-timeline history payloads in memory once sync work settles.
//!
//! Real SDK stores (encrypted SQLite on a temporary directory), a mock
//! homeserver, synthetic identifiers only. The baseline half shows the
//! pre-fix shape (every synced room keeps its last chunk with no subscriber
//! to drop); the second half binds the account to the app-wide room-history
//! budget exactly as the timeline manager does and requires zero resident
//! events in those rooms after settlement, with fresh traffic, a store gap
//! and a background index crawl, while persistence and unread counts stay
//! correct.

use std::time::Duration;

use koushi_protocol::ids::AccountKey;
use matrix_sdk::ruma::{OwnedEventId, OwnedRoomId};

use super::*;
use crate::timeline::{AccountRoomHistory, RoomHistoryBudget};

const ROOMS: usize = 120;

fn room(index: usize) -> OwnedRoomId {
    OwnedRoomId::try_from(format!("!unvisited{index}:example.invalid")).unwrap()
}

fn event(room: usize, index: usize) -> OwnedEventId {
    OwnedEventId::try_from(format!("$u{room}e{index}:example.invalid")).unwrap()
}

async fn sync_rooms(
    server: &MatrixMockServer,
    client: &matrix_sdk::Client,
    rooms: std::ops::Range<usize>,
    first: usize,
    count: usize,
    gap: Option<&str>,
) {
    server
        .mock_sync()
        .ok_and_run(client, |builder| {
            for index in rooms.clone() {
                let room_id = room(index);
                let f = EventFactory::new()
                    .room(&room_id)
                    .sender(user_id!("@peer:example.invalid"));
                let mut joined = JoinedRoomBuilder::new(&room_id);
                if let Some(token) = gap {
                    joined = joined
                        .set_timeline_limited()
                        .set_timeline_prev_batch(format!("{token}-{index}"));
                }
                for n in first..first + count {
                    joined = joined.add_timeline_event(
                        f.text_msg(format!("synthetic body {n}"))
                            .event_id(event(index, n)),
                    );
                }
                builder.add_joined_room(joined);
            }
        })
        .await;
}

async fn retention(session: &MatrixClientSession) -> koushi_sdk::MatrixEventCacheDiagnostics {
    koushi_sdk::retention_diagnostics(session).await.event_cache
}

async fn settle(
    session: &MatrixClientSession,
    done: impl Fn(&koushi_sdk::MatrixEventCacheDiagnostics) -> bool,
) -> koushi_sdk::MatrixEventCacheDiagnostics {
    let mut sample = retention(session).await;
    for _ in 0..400 {
        if done(&sample) {
            return sample;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
        sample = retention(session).await;
    }
    sample
}

async fn sqlite_client(
    server: &MatrixMockServer,
    sdk: &std::path::Path,
    cache: &std::path::Path,
) -> matrix_sdk::Client {
    server
        .client_builder()
        .on_builder(|builder| {
            builder.sqlite_store_with_cache_path(sdk, cache, Some("synthetic-sdk-secret"))
        })
        .build()
        .await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn never_opened_rooms_retain_no_history_payload_after_sync_settles() {
    let sdk = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let server = MatrixMockServer::new().await;
    let client = sqlite_client(&server, sdk.path(), cache.path()).await;
    let session = session_for(&client, &server);

    // Baseline: 120 joined rooms, never opened, each receives a limited
    // timeline (store gap) and three events by sync.
    sync_rooms(&server, &client, 0..ROOMS, 0, 3, Some("prev")).await;
    let baseline = retention(&session).await;
    assert_eq!(
        baseline.zero_subscriber_rooms_with_events, ROOMS as u64,
        "pre-fix shape: every synced room keeps its last chunk with no subscriber: {baseline:?}"
    );
    let unread_before: Vec<u64> = (0..ROOMS)
        .map(|index| client.get_room(&room(index)).unwrap().num_unread_messages())
        .collect();

    // Bind the account to the app-wide budget, as the timeline manager does
    // at session start. Nothing was opened, so nothing is retained.
    let budget = RoomHistoryBudget::new(20);
    let mut history = AccountRoomHistory::new(budget.clone());
    history.bind(
        AccountKey(client.user_id().unwrap().to_string()),
        client.clone(),
    );
    let settled = settle(&session, |sample| sample.unloaded_rooms == ROOMS as u64).await;
    assert_eq!(settled.events, 0, "{settled:?}");
    assert_eq!(settled.zero_subscriber_rooms_with_events, 0, "{settled:?}");
    assert_eq!(settled.unretained_rooms_with_events, 0, "{settled:?}");
    assert_eq!(settled.retained_rooms, 0);

    // Fresh traffic for every room is persisted and counted, but warms no
    // room permanently: there is no subscriber to drop afterwards.
    sync_rooms(&server, &client, 0..ROOMS, 3, 2, None).await;
    let after_traffic = settle(&session, |sample| sample.events == 0).await;
    assert_eq!(after_traffic.events, 0, "{after_traffic:?}");
    assert_eq!(after_traffic.unloaded_rooms, ROOMS as u64);
    assert!(after_traffic.history_rehydrations >= ROOMS as u64);
    for (index, before) in unread_before.iter().enumerate() {
        let room = client.get_room(&room(index)).unwrap();
        assert_eq!(
            room.num_unread_messages(),
            before + 2,
            "unread counts keep following background traffic"
        );
    }
    let (room_cache, _drop_handles) = client.event_cache().unwrap().room(&room(17)).await.unwrap();
    assert!(
        room_cache
            .find_event(&event(17, 4))
            .await
            .unwrap()
            .is_some(),
        "the fresh event is persisted"
    );

    // A store gap: a new limited sync leaves a persisted gap, still nothing
    // resident.
    sync_rooms(&server, &client, 0..4, 5, 1, Some("gap")).await;
    let gaps = room_cache.inspect_timeline_gaps().await.unwrap();
    let _ = gaps;
    let after_gap = settle(&session, |sample| sample.events == 0).await;
    assert_eq!(after_gap.events, 0, "{after_gap:?}");

    // Background indexing: a crawl back-paginates a never-opened room through
    // the network. The page is persisted and indexed, and nothing stays
    // resident afterwards.
    let crawled = room(2);
    server
        .mock_room_messages()
        .match_from("gap-2")
        .ok(RoomMessagesResponseTemplate::default()
            .events(vec![
                EventFactory::new()
                    .room(&crawled)
                    .sender(user_id!("@peer:example.invalid"))
                    .text_msg("crawled history")
                    .event_id(event(2, 100)),
            ])
            .end_token("crawl-start"))
        .mock_once()
        .mount()
        .await;
    let checkpoint = HistoryCrawlCheckpoint::new(
        crawled.to_string(),
        SearchCrawlerSettings::default(),
        1,
        true,
    );
    let (_, messages, _) = drain_crawl_pages(
        session.clone(),
        AccountWorkScheduler::default(),
        checkpoint,
        3,
    )
    .await;
    assert!(
        upserted_ids(&messages).contains(&event(2, 100).as_str()),
        "the crawl indexed the paginated page"
    );
    let after_crawl = settle(&session, |sample| sample.events == 0).await;
    assert_eq!(after_crawl.events, 0, "{after_crawl:?}");
    assert_eq!(after_crawl.unretained_idle_rooms_with_events, 0);
}

/// A room opened once and then evicted restores its fully local window from
/// the encrypted store after a process restart, with every history request
/// blocked (the mock server has no `/messages` route: any request would fail
/// and be recorded).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn evicted_room_restores_its_local_window_after_restart_without_history_requests() {
    let sdk = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let account;
    {
        let server = MatrixMockServer::new().await;
        let client = sqlite_client(&server, sdk.path(), cache.path()).await;
        account = AccountKey(client.user_id().unwrap().to_string());
        sync_rooms(&server, &client, 0..3, 0, 6, None).await;
        let session = session_for(&client, &server);
        let budget = RoomHistoryBudget::new(0);
        let mut history = AccountRoomHistory::new(budget.clone());
        history.bind(account.clone(), client.clone());

        // Open room 1 (a subscriber, as the displayed timeline holds), then
        // leave it for room 2: capacity 0 evicts room 1 once its subscriber
        // is gone.
        let (cache_1, _drop_1) = client.event_cache().unwrap().room(&room(1)).await.unwrap();
        let (events, subscriber) = cache_1.subscribe().await.unwrap();
        assert_eq!(events.len(), 6, "rehydrated from the store on open");
        budget.admit_foreground(&koushi_protocol::ids::TimelineKey::room(
            account.clone(),
            room(1).as_str(),
        ));
        history.reconcile();
        budget.admit_foreground(&koushi_protocol::ids::TimelineKey::room(
            account.clone(),
            room(2).as_str(),
        ));
        history.reconcile();
        drop(subscriber);
        let evicted = settle(&session, |sample| sample.events == 0).await;
        assert_eq!(evicted.events, 0, "{evicted:?}");
        assert_eq!(budget.diagnostics().evictions, 1);

        // Reopen after eviction, offline: local window, no history request.
        let (events, subscriber) = cache_1.subscribe().await.unwrap();
        let ids: Vec<_> = events.iter().filter_map(|event| event.event_id()).collect();
        let expected: Vec<_> = (0..6).map(|n| event(1, n)).collect();
        assert_eq!(ids, expected);
        drop(subscriber);
        let requests = server
            .server()
            .received_requests()
            .await
            .unwrap_or_default();
        assert!(
            !requests
                .iter()
                .any(|request| request.url.path().ends_with("/messages")),
            "reopening a fully local window needs no history request"
        );
    }

    // Restart: a new client on the same encrypted stores, an empty budget.
    let server = MatrixMockServer::new().await;
    let client = sqlite_client(&server, sdk.path(), cache.path()).await;
    let session = session_for(&client, &server);
    let mut history = AccountRoomHistory::new(RoomHistoryBudget::new(20));
    history.bind(account, client.clone());
    let (cache_1, _drop_1) = client.event_cache().unwrap().room(&room(1)).await.unwrap();
    let (events, subscriber) = cache_1.subscribe().await.unwrap();
    let ids: Vec<_> = events.iter().filter_map(|event| event.event_id()).collect();
    let expected: Vec<_> = (0..6).map(|n| event(1, n)).collect();
    assert_eq!(
        ids, expected,
        "the window restores from the store after restart"
    );
    drop(subscriber);
    let settled = settle(&session, |sample| sample.events == 0).await;
    assert_eq!(settled.events, 0, "{settled:?}");
    let requests = server
        .server()
        .received_requests()
        .await
        .unwrap_or_default();
    assert!(
        !requests
            .iter()
            .any(|request| request.url.path().ends_with("/messages")),
        "restart restore needs no history request"
    );
}

/// Process-wide resident set size in bytes (Linux `/proc/self/statm`), or 0.
fn process_rss_bytes() -> u64 {
    std::fs::read_to_string("/proc/self/statm")
        .ok()
        .and_then(|statm| statm.split_whitespace().nth(1)?.parse::<u64>().ok())
        .map_or(0, |pages| pages * 4096)
}

/// Return freed heap to the system (glibc), then sample RSS: separates live
/// memory from allocator retention. 0 off Linux/glibc.
fn process_rss_after_trim_bytes() -> u64 {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        unsafe extern "C" {
            fn malloc_trim(pad: usize) -> i32;
        }
        // SAFETY: glibc's malloc_trim has no preconditions.
        unsafe {
            malloc_trim(0);
        }
        process_rss_bytes()
    }
    #[cfg(not(all(target_os = "linux", target_env = "gnu")))]
    {
        0
    }
}

fn percentile(samples: &mut [Duration], fraction: f64) -> Duration {
    samples.sort_unstable();
    let index = ((samples.len() as f64 - 1.0) * fraction).round() as usize;
    samples[index]
}

/// Evidence run for docs/qa/2614-inactive-room-history.md, not a gate:
/// the same workload with the policy off (baseline) and on. Many unvisited
/// rooms with deep synced history, more than 20 distinct visits, revisits and
/// idle sync rounds. Prints resident counts, process RSS and the time to the
/// initial items of a revisit (subscribe) on warm and evicted rooms.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "measurement harness for #2614; run explicitly with --ignored --nocapture"]
async fn inactive_room_history_before_after_measurement() {
    const MEASURED_ROOMS: usize = 200;
    const DEPTH: usize = 60;
    const VISITS: usize = 30;
    // One mode per process so process RSS is comparable:
    // KOUSHI_2614_POLICY=off|on|inert (default: off and on, RSS then not
    // comparable). `inert` enables the policy but retains every room, so no
    // unload or rehydration ever runs: it separates the cost of the policy's
    // bookkeeping and lock traffic from the unload path itself.
    let modes: Vec<(bool, bool)> = match std::env::var("KOUSHI_2614_POLICY").as_deref() {
        Ok("off") => vec![(false, false)],
        Ok("on") => vec![(true, false)],
        Ok("inert") => vec![(true, true)],
        _ => vec![(false, false), (true, false)],
    };
    for (enabled, inert) in modes {
        let sdk = tempfile::tempdir().unwrap();
        let cache = tempfile::tempdir().unwrap();
        let server = MatrixMockServer::new().await;
        let client = sqlite_client(&server, sdk.path(), cache.path()).await;
        let session = session_for(&client, &server);
        let account = AccountKey(client.user_id().unwrap().to_string());
        let rss_start = process_rss_bytes();
        // Deep history in four sync rounds of DEPTH/4 events.
        for round in 0..4 {
            sync_rooms(
                &server,
                &client,
                0..MEASURED_ROOMS,
                round * DEPTH / 4,
                DEPTH / 4,
                (round == 0).then_some("prev"),
            )
            .await;
        }
        let rss_synced = process_rss_bytes();
        let budget = RoomHistoryBudget::new(if inert { 200 } else { 20 });
        let mut history = AccountRoomHistory::new(budget.clone());
        let event_cache = client.event_cache().unwrap();
        if inert {
            for index in 0..MEASURED_ROOMS {
                let _ = event_cache.room(&room(index)).await.unwrap();
                event_cache
                    .set_room_history_retained(&room(index), true)
                    .await
                    .unwrap();
            }
        }
        if enabled {
            history.bind(account.clone(), client.clone());
        }
        let mut warm = Vec::new();
        let mut evicted = Vec::new();
        for cycle in 0..3 {
            // 30 distinct rooms, then the 8 most recent again (warm hits).
            let order = (0..VISITS).chain(VISITS - 9..VISITS - 1);
            for index in order {
                let key =
                    koushi_protocol::ids::TimelineKey::room(account.clone(), room(index).as_str());
                let was_retained = budget
                    .inactive_keys()
                    .iter()
                    .any(|retained| retained == &key);
                let (room_cache, _drop) = event_cache.room(&room(index)).await.unwrap();
                let started = std::time::Instant::now();
                let (events, subscriber) = room_cache.subscribe().await.unwrap();
                let elapsed = started.elapsed();
                assert!(!events.is_empty());
                if cycle > 0 {
                    if was_retained {
                        warm.push(elapsed)
                    } else {
                        evicted.push(elapsed)
                    }
                }
                budget.admit_foreground(&key);
                history.reconcile();
                drop(subscriber);
            }
            // Idle sync: one new event in every room.
            sync_rooms(&server, &client, 0..MEASURED_ROOMS, DEPTH + cycle, 1, None).await;
        }
        let sample = settle(&session, |sample| {
            !enabled || inert || sample.unretained_idle_rooms_with_events == 0
        })
        .await;
        let rss_end = process_rss_bytes();
        let rss_end_trimmed = process_rss_after_trim_bytes();
        let requests = server
            .server()
            .received_requests()
            .await
            .unwrap_or_default();
        let history_requests = requests
            .iter()
            .filter(|request| request.url.path().ends_with("/messages"))
            .count();
        let fmt = |samples: &mut Vec<Duration>| {
            if samples.is_empty() {
                "n/a".to_owned()
            } else {
                format!(
                    "n={} p50_us={} p95_us={}",
                    samples.len(),
                    percentile(samples, 0.5).as_micros(),
                    percentile(samples, 0.95).as_micros()
                )
            }
        };
        println!(
            "issue2614 policy={} rooms={} resident_rooms={} resident_events={} unloaded_rooms={} \
             retained_rooms={} unretained_rooms_with_events={} unretained_events={} \
             unloads={} rehydrations={} budget={:?} history_requests={} \
             rss_start_bytes={} rss_synced_bytes={} rss_end_bytes={} rss_end_trimmed_bytes={} warm_revisit[{}] \
             evicted_revisit[{}]",
            match (enabled, inert) {
                (false, _) => "off",
                (true, false) => "on",
                (true, true) => "inert",
            },
            MEASURED_ROOMS,
            sample.rooms,
            sample.events,
            sample.unloaded_rooms,
            sample.retained_rooms,
            sample.unretained_rooms_with_events,
            sample.unretained_events,
            sample.history_unloads,
            sample.history_rehydrations,
            budget.diagnostics(),
            history_requests,
            rss_start,
            rss_synced,
            rss_end,
            rss_end_trimmed,
            fmt(&mut warm),
            fmt(&mut evicted),
        );
        if enabled && !inert {
            assert_eq!(sample.unretained_idle_rooms_with_events, 0, "{sample:?}");
            assert!(sample.retained_rooms <= 21, "{sample:?}");
        }
    }
}

/// #2614 blocker: with the policy on, a network crawl of a never-opened room
/// must keep its back-pagination position across pages, even when a sync
/// update for that room lands between pages (the sync path unloads
/// unretained rooms). Before the pin, every page after the first restarted at
/// the stored tail and re-read the same events: only one `/messages` request
/// was ever made and the crawl never completed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn network_crawl_drains_every_page_of_an_unretained_room_with_the_policy_on() {
    let sdk = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let server = MatrixMockServer::new().await;
    let client = sqlite_client(&server, sdk.path(), cache.path()).await;
    let session = session_for(&client, &server);
    sync_rooms(&server, &client, 0..1, 0, 3, Some("prev")).await;

    let budget = RoomHistoryBudget::new(20);
    let mut history = AccountRoomHistory::new(budget.clone());
    history.bind(
        AccountKey(client.user_id().unwrap().to_string()),
        client.clone(),
    );
    let settled = settle(&session, |sample| sample.events == 0).await;
    assert_eq!(settled.events, 0, "the room starts unloaded: {settled:?}");

    // Three network pages: prev-0 -> p2 -> p3 -> start of the room.
    let crawled = room(0);
    let f = EventFactory::new()
        .room(&crawled)
        .sender(user_id!("@peer:example.invalid"));
    for (from, page, end) in [
        ("prev-0", 0usize, Some("p2")),
        ("p2", 1, Some("p3")),
        ("p3", 2, None),
    ] {
        let mut template = RoomMessagesResponseTemplate::default().events(vec![
            f.text_msg(format!("network page {page} a"))
                .event_id(event(0, 200 + page * 2)),
            f.text_msg(format!("network page {page} b"))
                .event_id(event(0, 201 + page * 2)),
        ]);
        if let Some(end) = end {
            template = template.end_token(end);
        }
        server
            .mock_room_messages()
            .match_from(from)
            .ok(template)
            .mock_once()
            .mount()
            .await;
    }

    let scheduler = AccountWorkScheduler::default();
    let mut current = HistoryCrawlCheckpoint::new(
        crawled.to_string(),
        SearchCrawlerSettings::default(),
        1,
        true,
    );
    let mut indexed = Vec::new();
    let mut completed = false;
    for step in 0..20 {
        // On the first network turn, exhaust the page budget catching up the
        // intervening sync, before the walk can revisit the older cursor.
        current.commit_limits = HistoryCommitLimits::default();
        if step == 1 {
            current.commit_limits.max_pages = 1;
        }
        match run_history_crawl_page(session.clone(), scheduler.clone(), current).await {
            HistoryCrawlPageResult::Success {
                checkpoint,
                messages,
                completed: done,
                ..
            } => {
                if step == 1 {
                    assert_eq!(
                        checkpoint.history_source,
                        CrawlHistorySource::Network,
                        "the older gap remains"
                    );
                }
                indexed.extend(upserted_ids(&messages).into_iter().map(str::to_owned));
                current = checkpoint;
                if done {
                    completed = true;
                    break;
                }
            }
            HistoryCrawlPageResult::Failed { kind, .. } => {
                panic!("crawl page {step} failed: {kind:?}")
            }
            HistoryCrawlPageResult::Preempted { .. } => panic!("crawl page {step} preempted"),
            HistoryCrawlPageResult::Rejected { .. } => panic!("crawl page {step} rejected"),
        }
        // A sync update for the crawled room between pages: the sync path
        // unloads unretained rooms unless something holds them.
        sync_rooms(&server, &client, 0..1, 10 + step, 1, None).await;
    }
    let requests = server
        .server()
        .received_requests()
        .await
        .unwrap_or_default();
    let froms: Vec<String> = requests
        .iter()
        .filter(|request| request.url.path().ends_with("/messages"))
        .filter_map(|request| {
            request
                .url
                .query_pairs()
                .find(|(key, _)| key == "from")
                .map(|(_, value)| value.into_owned())
        })
        .collect();
    assert_eq!(
        froms,
        ["prev-0", "p2", "p3"],
        "the second and later network pages are fetched in order"
    );
    assert!(completed, "the crawl reaches the start of the room");
    for n in 200..206 {
        assert!(
            indexed.contains(&event(0, n).to_string()),
            "network event {n} indexed: {indexed:?}"
        );
    }

    // The crawl held nothing for the room, so nothing stays resident.
    let after = settle(&session, |sample| {
        sample.events == 0 && sample.pinned_rooms == 0
    })
    .await;
    assert_eq!(after.pinned_rooms, 0, "{after:?}");
    assert_eq!(after.events, 0, "{after:?}");
}
