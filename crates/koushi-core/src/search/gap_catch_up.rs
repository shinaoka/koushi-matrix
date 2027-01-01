//! Catch-up of a room whose stored history has a gap the server does not fill
//! (#2724). Each attempt is measured in four separate units: chunks the SDK
//! reads from the local store, `/messages` requests, events the crawler reads
//! from persisted pages, and committed coverage.

use std::time::Duration;

use super::*;
use crate::search_crawler::tests::history_batching::setup_persisted_room;
use crate::timeline::{AccountRoomHistory, RoomHistoryBudget};
use koushi_diagnostics::{HistoryMetric, HistoryOrigin, history_metric_value};
use koushi_protocol::ids::AccountKey;
use koushi_state::SearchCrawlerFailureKind;
use matrix_sdk::{
    ruma::{OwnedEventId, RoomId, room_id, user_id},
    test_utils::mocks::{MatrixMockServer, RoomMessagesResponseTemplate},
};
use matrix_sdk_test::{JoinedRoomBuilder, event_factory::EventFactory};

/// What one catch-up attempt (from its start to its failure or completion) did.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct Attempt {
    turns: usize,
    sdk_chunk_visits: u64,
    server_requests: usize,
    persisted_events: u64,
    processed: u64,
    completed: bool,
}

/// A completed room: `older` events down to the start, a gap, then `newer`
/// events that fill several chunks.
struct GapRoom {
    room_id: &'static RoomId,
    server: MatrixMockServer,
    client: matrix_sdk::Client,
    session: Arc<MatrixClientSession>,
    actor: SearchActor,
    _actions: mpsc::Receiver<Vec<AppAction>>,
    _history: AccountRoomHistory,
    _directories: [tempfile::TempDir; 3],
}

fn event_id(name: &str, n: usize) -> OwnedEventId {
    OwnedEventId::try_from(format!("${name}{n:05}:example.invalid")).unwrap()
}

fn factory(room_id: &RoomId) -> EventFactory {
    EventFactory::new()
        .room(room_id)
        .sender(user_id!("@writer:example.invalid"))
}

impl GapRoom {
    async fn new(room_id: &'static RoomId, older: usize, newer: usize) -> Self {
        let (server, client, session, index, sdk, cache) =
            setup_persisted_room(room_id, older, "older").await;
        // Rooms nobody displays leave memory, as in the running product.
        let mut history = AccountRoomHistory::new(RoomHistoryBudget::new(20));
        history.bind(
            AccountKey(client.user_id().unwrap().to_string()),
            client.clone(),
        );
        let f = factory(room_id);
        server
            .mock_sync()
            .ok_and_run(&client, |builder| {
                let mut joined = JoinedRoomBuilder::new(room_id)
                    .set_timeline_limited()
                    .set_timeline_prev_batch("gap");
                for n in 0..newer {
                    joined = joined.add_timeline_event(
                        f.text_msg(format!("newer{n:05}"))
                            .event_id(&event_id("newer", n)),
                    );
                }
                builder.add_joined_room(joined);
            })
            .await;

        let (action_tx, actions) = mpsc::channel(1024);
        let (event_tx, _) = broadcast::channel(64);
        let (_, msg_rx) = mpsc::channel(32);
        let mut actor = SearchActor::new(
            session.clone(),
            action_tx,
            event_tx,
            msg_rx,
            AccountWorkScheduler::default(),
        );
        // The test starts the pages itself.
        actor.crawl_delay_elapsed = false;
        actor
            .available_crawl_rooms
            .insert(room_id.as_str().to_owned());
        actor.latest_event_ids.insert(
            room_id.as_str().to_owned(),
            event_id("newer", newer - 1).to_string(),
        );
        actor.completed_rooms.insert(
            room_id.as_str().to_owned(),
            CompletedHistoryCrawl {
                latest_event_id: Some("$hist-newest:example.invalid".to_owned()),
                completed_at_ms: 0,
                processed: older as u64,
                indexed: older as u64,
                catch_up_required: false,
            },
        );
        Self {
            room_id,
            server,
            client,
            session,
            actor,
            _actions: actions,
            _history: history,
            _directories: [index, sdk, cache],
        }
    }

    async fn requests(&self) -> usize {
        self.server
            .server()
            .received_requests()
            .await
            .unwrap_or_default()
            .iter()
            .filter(|request| request.url.path().ends_with("/messages"))
            .count()
    }

    /// Wait until the room has left memory, so that no attempt can go on from
    /// where the SDK stood in the one before.
    async fn evicted(&self) {
        for _ in 0..400 {
            let sample = self
                .client
                .event_cache()
                .unwrap()
                .memory_diagnostics()
                .await;
            if sample.events == 0 && sample.pinned_rooms == 0 {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("the room must leave memory between two attempts");
    }

    /// Let the wait after a failure pass, and run the catch-up that is due
    /// until it fails or completes.
    async fn attempt(&mut self) -> Attempt {
        self.evicted().await;
        if let Some(backoff) = self.actor.catch_up_backoff.get_mut(self.room_id.as_str()) {
            backoff.retry_at = executor::Instant::now();
        }
        self.actor.queue_due_catch_up().await;

        let chunk_visits =
            || history_metric_value(HistoryOrigin::GapRepair, HistoryMetric::StatementWork);
        let persisted =
            || history_metric_value(HistoryOrigin::Crawler, HistoryMetric::DecodedBodies);
        let (visits_before, persisted_before) = (chunk_visits(), persisted());
        let requests_before = self.requests().await;
        let mut attempt = Attempt::default();
        loop {
            assert!(attempt.turns < 200, "an attempt must end: {attempt:?}");
            let checkpoint = self
                .actor
                .pop_crawl_checkpoint_for_test()
                .expect("a catch-up is due");
            attempt.turns += 1;
            let result = crate::search_crawler::spawn_history_crawl_page(
                self.session.clone(),
                self.actor.account_work.clone(),
                checkpoint,
            )
            .await
            .unwrap();
            let ended = match &result {
                HistoryCrawlPageResult::Success {
                    checkpoint,
                    completed,
                    ..
                } => {
                    attempt.processed = checkpoint.processed;
                    attempt.completed = *completed;
                    *completed
                }
                HistoryCrawlPageResult::Failed { checkpoint, kind } => {
                    assert_eq!(*kind, SearchCrawlerFailureKind::Sdk);
                    attempt.processed = checkpoint.processed;
                    true
                }
                _ => panic!("nothing interrupts the crawl here"),
            };
            self.actor.handle_crawl_result_for_test(result).await;
            if ended {
                break;
            }
        }
        attempt.sdk_chunk_visits = chunk_visits() - visits_before;
        attempt.persisted_events = persisted() - persisted_before;
        attempt.server_requests = self.requests().await - requests_before;
        attempt
    }

    async fn finds(&self, query: &str) -> bool {
        !crate::search_crawler::tests::history_batching::count_search_hits(
            &self.session,
            self.room_id,
            query,
        )
        .await
        .is_empty()
    }
}

/// The reported shape: the server answers the gap's token with nothing and the
/// same token. Each retry after the wait may ask the server again, but must not
/// walk the history above the gap again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn retries_at_an_unfilled_gap_do_not_walk_the_stored_history_again() {
    let _guard = koushi_diagnostics::test_support::lock_async().await;
    let mut room = GapRoom::new(room_id!("!gap-retries:example.invalid"), 20, 1_000).await;
    let unfilled = room
        .server
        .mock_room_messages()
        .match_from("gap")
        .ok(RoomMessagesResponseTemplate::default().end_token("gap"))
        .mount_as_scoped()
        .await;

    let mut attempts = Vec::new();
    for _ in 0..4 {
        attempts.push(room.attempt().await);
    }
    println!("GAP2724 {attempts:#?}");
    for attempt in &attempts {
        assert!(!attempt.completed, "the gap is still there: {attempt:?}");
        assert_eq!(attempt.server_requests, 1, "{attempt:?}");
        assert_eq!(attempt.processed, 1_020, "{attempt:?}");
    }
    assert_eq!(attempts[0].persisted_events, 1_000);
    for retry in &attempts[1..] {
        assert_eq!(retry.persisted_events, 0, "{retry:?}");
        assert!(
            retry.sdk_chunk_visits <= 2,
            "a retry reads the gap, not the history above it: {retry:?}"
        );
    }
    assert_eq!(
        room.actor.completed_rooms[room.room_id.as_str()]
            .latest_event_id
            .as_deref(),
        Some("$hist-newest:example.invalid"),
        "an unfilled gap never completes the catch-up"
    );

    // The server recovers: the missing interval is indexed, then the room
    // completes.
    drop(unfilled);
    let f = factory(room.room_id);
    room.server
        .mock_room_messages()
        .match_from("gap")
        .ok(RoomMessagesResponseTemplate::default().events(vec![
            f.text_msg("missing00001").event_id(&event_id("missing", 1)),
            f.text_msg("missing00000").event_id(&event_id("missing", 0)),
            f.text_msg("older newest")
                .event_id(matrix_sdk::ruma::event_id!("$hist-newest:example.invalid")),
        ]))
        .mock_once()
        .mount()
        .await;
    let recovered = room.attempt().await;
    assert!(recovered.completed, "{recovered:?}");
    assert_eq!(recovered.server_requests, 1);
    assert_eq!(recovered.processed, 1_022);
    for query in ["missing00000", "missing00001", "newer00000"] {
        assert!(room.finds(query).await, "{query} is searchable");
    }
}

/// Events that sync delivers again move to the end of the room and can leave
/// an empty chunk behind. It is no answer of the server: the gap below it is
/// still to be asked for.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_emptied_stored_chunk_above_the_gap_is_not_a_failed_repair() {
    let _guard = koushi_diagnostics::test_support::lock_async().await;
    let mut room = GapRoom::new(room_id!("!gap-empty-chunk:example.invalid"), 20, 300).await;
    room.evicted().await;
    let f = factory(room.room_id);
    room.server
        .mock_sync()
        .ok_and_run(&room.client, |builder| {
            let mut joined = JoinedRoomBuilder::new(room.room_id);
            for n in (128..256).chain([300]) {
                joined = joined.add_timeline_event(
                    f.text_msg(format!("newer{n:05}"))
                        .event_id(&event_id("newer", n)),
                );
            }
            builder.add_joined_room(joined);
        })
        .await;
    room.server
        .mock_room_messages()
        .match_from("gap")
        .ok(RoomMessagesResponseTemplate::default().events(vec![
            f.text_msg("missing00000").event_id(&event_id("missing", 0)),
            f.text_msg("older newest")
                .event_id(matrix_sdk::ruma::event_id!("$hist-newest:example.invalid")),
        ]))
        .mount()
        .await;
    let attempt = room.attempt().await;
    println!("GAP2724 emptied chunk {attempt:?}");
    assert_eq!(attempt.server_requests, 1, "{attempt:?}");
    assert!(attempt.completed, "{attempt:?}");
    assert!(room.finds("missing00000").await);
}
