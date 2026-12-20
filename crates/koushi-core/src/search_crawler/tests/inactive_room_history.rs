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
                            .event_id(&event(index, n)),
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
    for index in 0..ROOMS {
        let room = client.get_room(&room(index)).unwrap();
        assert_eq!(
            room.num_unread_messages(),
            unread_before[index] + 2,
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
                    .event_id(&event(2, 100)),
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
