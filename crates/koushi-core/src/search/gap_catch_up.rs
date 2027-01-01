//! Catch-up of a room whose stored history has a gap the server does not fill
//! (#2724). Each attempt is measured in four separate units: chunks the SDK
//! reads from the local store, `/messages` requests, events the crawler reads
//! from persisted pages, and committed coverage.

use std::time::Duration;

use super::*;
use crate::search_crawler::tests::history_batching::setup_persisted_room;
use crate::search_crawler::{
    CrawlCoverage, CrawlGapState, CrawlHistorySource, CrawlRetryReason, CrawlRoomHistory,
};
use crate::timeline::{AccountRoomHistory, RoomHistoryBudget};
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
        let directories = [index, sdk, cache];
        let mut room = Self::start(room_id, server, client, session, directories);
        room.sync(room_id, Some("gap"), "newer", 0..newer).await;
        room.completed(room_id, older, "$hist-newest:example.invalid");
        room.latest(room_id, event_id("newer", newer - 1));
        room
    }

    /// The client is closed and opened again on what it stored. The completed
    /// rooms are what the durable progress record says about them.
    async fn restart(self) -> Self {
        let Self {
            room_id,
            server,
            client,
            session,
            actor,
            _actions,
            _history,
            _directories: directories,
        } = self;
        let completed = actor.completed_rooms.clone();
        let latest = actor.latest_event_ids.clone();
        let available = actor.available_crawl_rooms.clone();
        drop((actor, _history, session, client));

        let [index, sdk, cache] = &directories;
        // As `setup_persisted_room` opens them.
        let index_store =
            matrix_sdk::search_index::SearchIndexStoreKind::encrypted_directory_ngram(
                index.path().to_owned(),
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
                        sdk.path(),
                        cache.path(),
                        Some("synthetic-sdk-key"),
                    )
                    .search_index_store(index_store)
            })
            .build()
            .await;
        let session =
            crate::search_crawler::tests::indexed_session_for(&client, &server, index.path());
        let mut room = Self::start(room_id, server, client, session, directories);
        room.actor.completed_rooms = completed;
        room.actor.latest_event_ids = latest;
        room.actor.available_crawl_rooms = available;
        room
    }

    fn start(
        room_id: &'static RoomId,
        server: MatrixMockServer,
        client: matrix_sdk::Client,
        session: Arc<MatrixClientSession>,
        directories: [tempfile::TempDir; 3],
    ) -> Self {
        // Rooms nobody displays leave memory, as in the running product.
        let mut history = AccountRoomHistory::new(RoomHistoryBudget::new(20));
        history.bind(
            AccountKey(client.user_id().unwrap().to_string()),
            client.clone(),
        );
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
        Self {
            room_id,
            server,
            client,
            session,
            actor,
            _actions: actions,
            _history: history,
            _directories: directories,
        }
    }

    /// Store `count` more gaps right before the one there is, as that many
    /// limited updates without an event would.
    async fn more_gaps(self, count: u64) -> Self {
        use matrix_sdk::linked_chunk::{ChunkContent, ChunkIdentifier, LinkedChunkId, Update};
        let id = LinkedChunkId::Room(self.room_id);
        let store = self.client.event_cache_store().lock().await.unwrap();
        let store = store.as_clean().unwrap();
        let chunks = store.load_all_chunks_metadata(id).await.unwrap();
        let free = 1 + chunks
            .iter()
            .map(|chunk| chunk.identifier.index())
            .max()
            .unwrap();
        let mut next = store.load_last_chunk(id).await.unwrap().0.unwrap();
        while !matches!(next.content, ChunkContent::Gap(_)) {
            next = store
                .load_previous_chunk(id, next.identifier)
                .await
                .unwrap()
                .expect("the room has a gap");
        }
        let mut previous = next.previous;
        let updates = (0..count)
            .map(|n| {
                let new = ChunkIdentifier::new(free + n);
                Update::NewGapChunk {
                    previous: previous.replace(new),
                    new,
                    next: Some(next.identifier),
                    gap: matrix_sdk_base::event_cache::Gap {
                        token: format!("gap{n}"),
                    },
                }
            })
            .collect();
        store
            .handle_linked_chunk_updates(id, updates)
            .await
            .unwrap();
        // The client has not seen this.
        self.restart().await
    }

    /// Another room of the account, with its own events and gap token.
    async fn add_room(&mut self, room_id: &RoomId, name: &str, older: usize, newer: usize) {
        let (older_name, newer_name) = (format!("{name}older"), format!("{name}newer"));
        self.sync(room_id, None, &older_name, 0..older).await;
        self.sync(room_id, Some(&format!("{name}gap")), &newer_name, 0..newer)
            .await;
        let boundary = event_id(&older_name, older - 1);
        self.completed(room_id, older, boundary.as_str());
        self.latest(room_id, event_id(&newer_name, newer - 1));
    }

    /// Deliver `events`, behind a gap that starts at `gap` if there is one.
    async fn sync(
        &self,
        room_id: &RoomId,
        gap: Option<&str>,
        name: &str,
        events: std::ops::Range<usize>,
    ) {
        let f = factory(room_id);
        self.server
            .mock_sync()
            .ok_and_run(&self.client, |builder| {
                let mut joined = JoinedRoomBuilder::new(room_id);
                if let Some(gap) = gap {
                    joined = joined.set_timeline_limited().set_timeline_prev_batch(gap);
                }
                for n in events {
                    joined = joined.add_timeline_event(
                        f.text_msg(format!("{name}{n:05}"))
                            .event_id(event_id(name, n)),
                    );
                }
                builder.add_joined_room(joined);
            })
            .await;
    }

    /// The room is indexed down to its start from `boundary`.
    fn completed(&mut self, room_id: &RoomId, events: usize, boundary: &str) {
        self.actor.available_crawl_rooms.insert(room_id.to_string());
        self.actor.completed_rooms.insert(
            room_id.to_string(),
            CompletedHistoryCrawl {
                latest_event_id: Some(boundary.to_owned()),
                completed_at_ms: 0,
                processed: events as u64,
                indexed: events as u64,
                catch_up_required: false,
            },
        );
    }

    fn latest(&mut self, room_id: &RoomId, event: OwnedEventId) {
        self.actor
            .latest_event_ids
            .insert(room_id.to_string(), event.to_string());
    }

    /// The server answers `from` with text messages (newest first) and `end`.
    async fn answer(&self, from: &str, events: &[OwnedEventId], end: Option<&str>) {
        let f = factory(self.room_id);
        let mut response = RoomMessagesResponseTemplate::default().events(
            events
                .iter()
                .map(|id| {
                    let body = id
                        .as_str()
                        .trim_start_matches('$')
                        .replace(":example.invalid", "");
                    f.text_msg(body).event_id(id)
                })
                .collect::<Vec<_>>(),
        );
        if let Some(end) = end {
            response = response.end_token(end);
        }
        self.server
            .mock_room_messages()
            .match_from(from)
            .ok(response)
            .mount()
            .await;
    }

    fn row(&self, room_id: &RoomId) -> CrawlRoomHistory {
        self.actor
            .crawl_history
            .room(room_id.as_str())
            .expect("the room crawled")
    }

    /// What the SDK counted for the room itself. The crawl is not in it unless
    /// it paginates the room like a timeline does.
    fn timeline_row(&self) -> RoomHistoryDiagnostics {
        let alias = crawl_room_diagnostic_alias(self.room_id.as_str());
        let history = self.actor.history_activity_diagnostics();
        history
            .rooms
            .iter()
            .find(|row| row.room_alias == alias)
            .copied()
            .unwrap_or_default()
    }

    fn persisted_events(&self) -> u64 {
        self.timeline_row()
            .crawler
            .map_or(0, |crawler| crawler.local_events)
    }

    fn retry_is_due(&mut self) {
        for backoff in self.actor.catch_up_backoff.values_mut() {
            backoff.retry_at = executor::Instant::now();
        }
    }

    /// Run the next queued page.
    async fn turn(&mut self) -> Option<HistoryCrawlPageResult> {
        let checkpoint = self.actor.pop_crawl_checkpoint_for_test()?;
        Some(
            crate::search_crawler::spawn_history_crawl_page(
                self.session.clone(),
                self.actor.account_work.clone(),
                checkpoint,
            )
            .await
            .unwrap(),
        )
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
        self.retry_is_due();
        self.actor.queue_due_catch_up().await;

        let visits_before = self.timeline_row().room.stored_chunks;
        let persisted_before = self.persisted_events();
        let requests_before = self.requests().await;
        let mut attempt = Attempt::default();
        loop {
            assert!(attempt.turns < 1_200, "an attempt must end: {attempt:?}");
            attempt.turns += 1;
            let result = self.turn().await.expect("a catch-up is due");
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
        attempt.sdk_chunk_visits = self.timeline_row().room.stored_chunks - visits_before;
        attempt.persisted_events = self.persisted_events() - persisted_before;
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
    for attempt in &attempts {
        assert!(!attempt.completed, "the gap is still there: {attempt:?}");
        assert_eq!(attempt.server_requests, 1, "{attempt:?}");
        assert_eq!(attempt.processed, 1_020, "{attempt:?}");
    }
    let row = room.row(room.room_id);
    assert_eq!((row.server.attempts, row.server.server_requests), (4, 4));
    assert_eq!((row.server.token_unmoved, row.server.gap_unchanged), (4, 4));
    assert_eq!(row.server.server_events, 0);
    assert_eq!(row.retries_for(CrawlRetryReason::GapUnchanged), 4);
    assert_eq!(row.local_events, 1_000);
    assert_eq!(row.local_repeated_reads, 0);
    assert_eq!(row.indexed_items, 1_000);
    assert_eq!(row.gap, CrawlGapState::Unchanged);
    assert_eq!(row.coverage, CrawlCoverage::Incomplete);
    assert_eq!(attempts[0].persisted_events, 1_000);
    for retry in &attempts[1..] {
        assert_eq!(retry.persisted_events, 0, "{retry:?}");
        assert_eq!(retry.sdk_chunk_visits, 0, "{retry:?}");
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
            f.text_msg("missing00001").event_id(event_id("missing", 1)),
            f.text_msg("missing00000").event_id(event_id("missing", 0)),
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
    let row = room.row(room.room_id);
    assert_eq!((row.server.new_events, row.server.duplicate_events), (2, 1));
    assert_eq!(row.gap, CrawlGapState::Closed);
    assert_eq!(row.coverage, CrawlCoverage::Complete);
    assert_eq!(
        row.last_retry,
        Some(CrawlRetryReason::GapUnchanged),
        "the reason outlives the wait and the success"
    );
}

/// Events that sync delivers again move to the end of the room and can leave
/// an empty chunk behind. It is no answer of the server: the gap below it is
/// still to be asked for.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_emptied_stored_chunk_above_the_gap_is_not_a_failed_repair() {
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
                        .event_id(event_id("newer", n)),
                );
            }
            builder.add_joined_room(joined);
        })
        .await;
    room.server
        .mock_room_messages()
        .match_from("gap")
        .ok(RoomMessagesResponseTemplate::default().events(vec![
            f.text_msg("missing00000").event_id(event_id("missing", 0)),
            f.text_msg("older newest")
                .event_id(matrix_sdk::ruma::event_id!("$hist-newest:example.invalid")),
        ]))
        .mount()
        .await;
    let attempt = room.attempt().await;
    assert_eq!(attempt.server_requests, 1, "{attempt:?}");
    assert!(attempt.completed, "{attempt:?}");
    assert!(room.finds("missing00000").await);
}

/// An answer without events that points further back is progress, and nothing
/// else about it is: the room stays incomplete until the history is there.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_token_that_moves_without_events_keeps_the_catch_up_going() {
    let mut room = GapRoom::new(room_id!("!gap-token:example.invalid"), 20, 300).await;
    room.answer("gap", &[], Some("further")).await;
    room.answer("further", &[], Some("stuck")).await;
    let stuck = room
        .server
        .mock_room_messages()
        .match_from("stuck")
        .ok(RoomMessagesResponseTemplate::default().end_token("stuck"))
        .mount_as_scoped()
        .await;
    let attempt = room.attempt().await;
    assert!(!attempt.completed, "{attempt:?}");
    assert_eq!(attempt.server_requests, 3, "{attempt:?}");
    let row = room.row(room.room_id);
    assert_eq!((row.server.token_moved, row.server.token_unmoved), (2, 1));
    assert_eq!((row.server.gap_advanced, row.server.gap_unchanged), (2, 1));
    assert_eq!(row.local_cursor_moves, 1, "only the walk down to the gap");
    assert_eq!(row.coverage, CrawlCoverage::Incomplete);

    drop(stuck);
    let boundary = OwnedEventId::try_from("$hist-newest:example.invalid").unwrap();
    room.answer("stuck", &[event_id("missing", 0), boundary], None)
        .await;
    let attempt = room.attempt().await;
    assert!(attempt.completed, "{attempt:?}");
    assert_eq!(attempt.server_requests, 1, "the earlier tokens are done");
    assert!(room.finds("missing00000").await);
}

/// The history that a timeline fetches while the catch-up waits is indexed
/// without a request of the crawler.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_gap_that_a_timeline_repaired_is_read_from_the_store() {
    let mut room = GapRoom::new(room_id!("!gap-elsewhere:example.invalid"), 20, 300).await;
    let failing = room
        .server
        .mock_room_messages()
        .error500()
        .mount_as_scoped()
        .await;
    assert!(!room.attempt().await.completed);
    let row = room.row(room.room_id);
    assert_eq!(row.retries_for(CrawlRetryReason::ServerFailed), 1);
    assert_eq!(row.retries_for(CrawlRetryReason::StoreFailed), 0);
    assert_eq!(row.last_retry, Some(CrawlRetryReason::ServerFailed));
    assert_eq!(
        (row.server.server_requests, row.server.server_failures),
        (1, 1)
    );
    assert_eq!(row.gap, CrawlGapState::Unknown, "no answer, no knowledge");
    drop(failing);

    let boundary = OwnedEventId::try_from("$hist-newest:example.invalid").unwrap();
    room.answer("gap", &[event_id("missing", 0), boundary], None)
        .await;
    let (cache, _drop_handles) = room
        .client
        .event_cache()
        .unwrap()
        .room(room.room_id)
        .await
        .unwrap();
    let before = room.timeline_row().room;
    let (_, subscriber) = cache.subscribe().await.unwrap();
    let pagination = cache.pagination();
    while !pagination
        .run_backwards_once(100)
        .await
        .unwrap()
        .reached_start
    {}
    drop(subscriber);

    let attempt = room.attempt().await;
    assert!(attempt.completed, "{attempt:?}");
    assert_eq!(attempt.server_requests, 0, "{attempt:?}");
    assert_eq!(room.row(room.room_id).gap, CrawlGapState::Disappeared);
    assert!(room.finds("missing00000").await);

    // The timeline's own work is in its own row.
    let row = room.timeline_row();
    assert_eq!(row.room.server_requests - before.server_requests, 1);
    assert_eq!(row.room.gap_closed - before.gap_closed, 1);
    assert_eq!(row.room.new_events - before.new_events, 1);
    let crawler = row.crawler.unwrap();
    assert_eq!(crawler.server.server_requests, 1, "the one that failed");
}

/// A timeline takes the connection after the answer for the gap is stored and
/// before the crawl has read it. The next turn goes on from the position above
/// the old gap, so it reads the answer, and does not ask for that gap again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_page_preempted_after_the_gap_was_resolved_loses_nothing() {
    for (room_id, end, state) in [
        (
            room_id!("!gap-preempt-closed:example.invalid"),
            None,
            CrawlGapState::Closed,
        ),
        (
            room_id!("!gap-preempt-advanced:example.invalid"),
            Some("further"),
            CrawlGapState::Advanced,
        ),
    ] {
        let mut room = GapRoom::new(room_id, 20, 10).await;
        let boundary = OwnedEventId::try_from("$hist-newest:example.invalid").unwrap();
        let mut first = vec![event_id("missing", 1)];
        if end.is_some() {
            room.answer("further", &[event_id("missing", 0), boundary], None)
                .await;
        } else {
            first.extend([event_id("missing", 0), boundary]);
        }
        room.answer("gap", &first, end).await;
        let requests_before = room.requests().await as u64;
        room.actor.queue_due_catch_up().await;
        let at_gap = loop {
            let result = room.turn().await.unwrap();
            room.actor.handle_crawl_result_for_test(result).await;
            let next = room.actor.pop_crawl_checkpoint_for_test().unwrap();
            if next.history_source == CrawlHistorySource::Network {
                break next;
            }
            let result = HistoryCrawlPageResult::Preempted { checkpoint: next };
            room.actor.handle_crawl_result_for_test(result).await;
        };

        // The walk down to the gap ended with a read from the same position.
        crate::search_crawler::take_started_store_read_for_test(&at_gap);
        let scheduler = room.actor.account_work.clone();
        let mut page = Box::pin(crate::search_crawler::run_history_crawl_page(
            room.session.clone(),
            scheduler.clone(),
            at_gap.clone(),
        ));
        while !crate::search_crawler::take_started_store_read_for_test(&at_gap) {
            assert!(futures_util::poll!(&mut page).is_pending());
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        let mut timeline =
            Box::pin(scheduler.acquire(crate::account_work::AccountWorkKind::ExplicitPagination));
        assert!(futures_util::poll!(&mut timeline).is_pending());
        let result = page.await;
        drop(timeline.await);
        let HistoryCrawlPageResult::Preempted { checkpoint } = &result else {
            panic!("the timeline goes first");
        };
        assert!(checkpoint.persisted_cursor == at_gap.persisted_cursor);
        assert_eq!(checkpoint.processed, at_gap.processed);
        let row = room.row(room_id);
        assert_eq!(row.gap, state, "the answer arrived before the preemption");
        assert_eq!(row.interrupted_requests, 0);
        assert_eq!(row.retries_for(CrawlRetryReason::Preempted), 1);
        room.actor.handle_crawl_result_for_test(result).await;

        while let Some(result) = room.turn().await {
            room.actor.handle_crawl_result_for_test(result).await;
        }
        let requests = 1 + u64::from(end.is_some());
        let row = room.row(room_id);
        assert_eq!(row.coverage, CrawlCoverage::Complete);
        assert_eq!(room.requests().await as u64 - requests_before, requests);
        assert_eq!(row.server.attempts, requests, "no gap is asked for twice");
        assert_eq!(row.indexed_items, 12, "the crawl read the answer");
        for query in ["missing00000", "missing00001", "newer00000"] {
            assert!(room.finds(query).await, "{query} is searchable");
        }
    }
}

/// The stored history is replaced after the crawl found a gap in it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reset_room_is_read_again_and_its_old_gap_is_not_asked_for() {
    let mut room = GapRoom::new(room_id!("!gap-reset:example.invalid"), 20, 300).await;
    room.actor.queue_due_catch_up().await;
    loop {
        let result = room.turn().await.unwrap();
        let at_gap = matches!(&result, HistoryCrawlPageResult::Success { checkpoint, .. }
            if checkpoint.history_source == CrawlHistorySource::Network);
        room.actor.handle_crawl_result_for_test(result).await;
        if at_gap {
            break;
        }
    }

    let requests = room.requests().await;
    // The next turn asks for the gap, and the room is reset before it does.
    room.client
        .event_cache()
        .unwrap()
        .clear_all_rooms()
        .await
        .unwrap();
    room.sync(room.room_id, Some("after"), "after", 0..10).await;
    let result = room.turn().await.unwrap();
    assert_eq!(
        room.requests().await,
        requests,
        "the old gap means nothing now"
    );
    assert_eq!(room.row(room.room_id).gap, CrawlGapState::InvalidAfterReset);
    assert!(
        matches!(&result, HistoryCrawlPageResult::Success { completed: false, checkpoint, .. }
            if checkpoint.processed == 0 && checkpoint.persisted_cursor.is_none()),
        "the room is read again from its newest event"
    );
    room.actor.handle_crawl_result_for_test(result).await;

    room.answer("after", &[event_id("missing", 0)], None).await;
    while let Some(result) = room.turn().await {
        let completed =
            matches!(&result, HistoryCrawlPageResult::Success { completed, .. } if *completed);
        room.actor.handle_crawl_result_for_test(result).await;
        if completed {
            break;
        }
    }
    let row = room.row(room.room_id);
    assert_eq!(row.coverage, CrawlCoverage::Complete);
    assert_eq!(row.retries_for(CrawlRetryReason::PositionInvalid), 1);
    assert!(room.finds("after00000").await);
    assert!(room.finds("missing00000").await);
}

/// Nothing is missing at the gaps of `room`: the server answers each of them
/// with the newest event below.
async fn nothing_is_missing(room: &GapRoom) {
    let f = factory(room.room_id);
    room.server
        .mock_room_messages()
        .ok(RoomMessagesResponseTemplate::default()
            .events(vec![f.text_msg("older newest").event_id(
                matrix_sdk::ruma::event_id!("$hist-newest:example.invalid"),
            )]))
        .mount()
        .await;
}

/// Gaps with nothing between them. Each costs one request and a read that does
/// not depend on how many there are, and none is skipped.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn each_of_a_thousand_adjacent_gaps_costs_one_bounded_step() {
    const STEPS: u64 = 40;
    let mut room = GapRoom::new(room_id!("!gap-many:example.invalid"), 20, 10)
        .await
        .more_gaps(1_000)
        .await;
    nothing_is_missing(&room).await;
    let requests = room.requests().await;
    room.actor.queue_due_catch_up().await;
    // The walk down to the first gap, then one gap per turn.
    for _ in 0..=STEPS {
        let result = room.turn().await.unwrap();
        assert!(
            matches!(&result, HistoryCrawlPageResult::Success { completed: false, checkpoint, .. }
                if checkpoint.history_source == CrawlHistorySource::Network),
            "the next gap is next"
        );
        room.actor.handle_crawl_result_for_test(result).await;
    }
    assert_eq!(room.requests().await - requests, STEPS as usize);
    let row = room.row(room.room_id);
    assert_eq!(row.server.gap_closed, STEPS);
    assert_eq!(row.server.new_events, 0);
    assert_eq!(row.adjacent_gaps, STEPS);
    assert_eq!(row.local_events, 10, "the events above are read once");
    assert!(row.local_chunks <= 2 * (STEPS + 1), "{row:?}");
    assert_eq!(room.timeline_row().room.stored_chunks, 0);
    assert_eq!(row.coverage, CrawlCoverage::Incomplete);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_room_completes_once_all_of_its_adjacent_gaps_are_closed() {
    let mut room = GapRoom::new(room_id!("!gap-several:example.invalid"), 20, 10)
        .await
        .more_gaps(30)
        .await;
    nothing_is_missing(&room).await;
    let attempt = room.attempt().await;
    assert!(attempt.completed, "{attempt:?}");
    assert_eq!(attempt.server_requests, 31, "{attempt:?}");
    assert_eq!(attempt.processed, 30, "{attempt:?}");
}

/// A restart forgets the wait and the rows, not the gap.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unfilled_gap_is_still_there_after_a_restart() {
    let mut room = GapRoom::new(room_id!("!gap-restart:example.invalid"), 20, 300).await;
    let unfilled = room
        .server
        .mock_room_messages()
        .match_from("gap")
        .ok(RoomMessagesResponseTemplate::default().end_token("gap"))
        .mount_as_scoped()
        .await;
    assert!(!room.attempt().await.completed);
    drop(unfilled);

    let mut room = room.restart().await;
    let boundary = OwnedEventId::try_from("$hist-newest:example.invalid").unwrap();
    room.answer("gap", &[event_id("missing", 0), boundary], None)
        .await;
    let attempt = room.attempt().await;
    assert!(attempt.completed, "{attempt:?}");
    assert_eq!(attempt.server_requests, 1, "{attempt:?}");
    assert_eq!(attempt.sdk_chunk_visits, 0, "{attempt:?}");
    for query in ["missing00000", "newer00000", "newer00299"] {
        assert!(room.finds(query).await, "{query} is searchable");
    }
}

/// Five rooms whose gaps behave differently, over several retries: each row
/// tells its own room's story, and the exported rows name nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rooms_are_counted_apart_across_retries_and_reported_without_content() {
    const ROUNDS: u64 = 3;
    let filled = room_id!("!gap-five-filled:example.invalid");
    let duplicates = room_id!("!gap-five-duplicates:example.invalid");
    let empty = room_id!("!gap-five-empty:example.invalid");
    let failing = room_id!("!gap-five-failing:example.invalid");
    let secret = room_id!("!gap-five-secret:example.invalid");
    let mut room = GapRoom::new(filled, 20, 10).await;
    for (room_id, name) in [
        (duplicates, "duplicates"),
        (empty, "empty"),
        (failing, "failing"),
        (secret, "secret"),
    ] {
        room.add_room(room_id, name, 20, 10).await;
    }
    // New history, down to what is known.
    let boundary = OwnedEventId::try_from("$hist-newest:example.invalid").unwrap();
    let missing = [event_id("missing", 1), event_id("missing", 0), boundary];
    room.answer("gap", &missing, None).await;
    // Only events from above the gap, and no way past them.
    let known = [
        event_id("duplicatesnewer", 1),
        event_id("duplicatesnewer", 0),
    ];
    room.answer("duplicatesgap", &known, Some("duplicatesgap"))
        .await;
    // Nothing at all, one step further back, then no further.
    room.answer("emptygap", &[], Some("emptystuck")).await;
    room.answer("emptystuck", &[], Some("emptystuck")).await;
    room.server
        .mock_room_messages()
        .match_from("failinggap")
        .error500()
        .mount()
        .await;
    // New history nobody here has the key for.
    let f = factory(secret);
    room.server
        .mock_room_messages()
        .match_from("secretgap")
        .ok(RoomMessagesResponseTemplate::default()
            .events(vec![
                f.encrypted("ciphertext", "senderkey", "DEVICE", "session")
                    .event_id(event_id("secretmissing", 0)),
            ])
            .end_token("secretstuck"))
        .mount()
        .await;
    room.answer("secretstuck", &[], Some("secretstuck")).await;

    for _ in 0..ROUNDS {
        room.evicted().await;
        room.retry_is_due();
        room.actor.queue_due_catch_up().await;
        while let Some(result) = room.turn().await {
            room.actor.handle_crawl_result_for_test(result).await;
        }
    }

    let row = room.row(filled);
    assert_eq!(row.coverage, CrawlCoverage::Complete);
    assert_eq!(row.gap, CrawlGapState::Closed);
    assert_eq!(row.server.server_requests, 1);
    assert_eq!((row.server.new_events, row.server.duplicate_events), (2, 1));
    assert_eq!(row.indexed_items, 12, "ten newer, two missing");
    assert_eq!(row.last_retry, None);

    let row = room.row(duplicates);
    assert_eq!(row.server.server_requests, ROUNDS);
    assert_eq!(row.server.server_events, 2 * ROUNDS);
    assert_eq!(row.server.duplicate_events, 2 * ROUNDS);
    assert_eq!(row.server.new_events, 0);
    assert_eq!(row.server.gap_unchanged, ROUNDS);
    assert_eq!(row.coverage, CrawlCoverage::Incomplete);
    assert_eq!(row.indexed_items, 10);

    let row = room.row(empty);
    assert_eq!(row.server.server_requests, ROUNDS + 1);
    assert_eq!(
        (row.server.token_moved, row.server.token_unmoved),
        (1, ROUNDS)
    );
    assert_eq!(row.server.server_events, 0);
    assert_eq!(row.coverage, CrawlCoverage::Incomplete);
    assert_eq!(row.retries_for(CrawlRetryReason::GapUnchanged), ROUNDS);

    let row = room.row(failing);
    assert_eq!(row.server.server_failures, ROUNDS);
    assert_eq!(row.server.server_requests, ROUNDS);
    assert_eq!(row.server.token_moved + row.server.token_unmoved, 0);
    assert_eq!(row.gap, CrawlGapState::Unknown);
    assert_eq!(row.retries_for(CrawlRetryReason::ServerFailed), ROUNDS);

    let row = room.row(secret);
    assert_eq!(row.server.undecryptable_events, 1);
    assert_eq!(row.undecryptable_events, 1, "read from the store once");
    assert_eq!(row.server.new_events, 1);
    assert_eq!(row.indexed_items, 10, "an unreadable event is not indexed");
    assert_eq!(row.coverage, CrawlCoverage::Incomplete);
    for room_id in [filled, duplicates, empty, failing, secret] {
        let row = room.row(room_id);
        assert_eq!(row.local_repeated_reads, 0, "{row:?}");
        assert!(row.local_events <= 33, "{row:?}");
    }

    // The export, long after the trace records of the attempts are gone.
    let _guard = koushi_diagnostics::test_support::lock_async().await;
    let lines = history_lines(room.actor.history_activity_diagnostics());
    assert_eq!(
        lines
            .iter()
            .filter(|line| line.contains("scope=search_crawler"))
            .count(),
        5,
        "{lines:#?}"
    );
    assert!(
        lines.iter().any(|line| line.contains("gap_state=unknown")
            && line.contains("last_retry_reason=server_failed")
            && line.contains("retries_server_failed=3")
            && line.contains("server_failures=3")),
        "{lines:#?}"
    );
    for line in &lines {
        for private in [
            "example",
            "!",
            "$",
            "@",
            "gap-five",
            "missing0",
            "stuck",
            "ciphertext",
            "senderkey",
            "emptygap",
            "newer",
        ] {
            assert!(!line.contains(private), "{private} in {line}");
        }
    }
}

fn history_lines(history: HistoryActivityDiagnostics) -> Vec<String> {
    let cursor = koushi_diagnostics::test_support::detail_cursor();
    crate::diagnostic_report::record_search_retention_summaries(&[(
        0,
        Some(AccountRetentionDiagnostics {
            history,
            ..Default::default()
        }),
    )]);
    koushi_diagnostics::test_support::detail_records_since(cursor)
        .iter()
        .filter(|record| record.event.source == "core.history_catch_up")
        .map(|record| koushi_diagnostics::format_event(&record.event))
        .collect()
}

/// Own receipts that select a thread without an event for it, while the room
/// has a token (#2900): counted per room and per thread, and no gap is stored.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn receipts_for_inactive_threads_are_counted_and_reported_without_content() {
    use matrix_sdk::ruma::events::receipt::{ReceiptThread, ReceiptType};
    const ROUNDS: u64 = 3;
    let room = GapRoom::new(room_id!("!thread-receipts:example.invalid"), 20, 1).await;
    let event_cache = room.client.event_cache().unwrap();
    for n in 0..2 {
        event_cache
            .thread(room.room_id, &event_id("inactive", n))
            .await
            .unwrap();
    }
    let own = room.client.user_id().unwrap();
    for round in 1..=ROUNDS {
        room.server
            .sync_room(
                &room.client,
                JoinedRoomBuilder::new(room.room_id)
                    .set_timeline_prev_batch(format!("roomtoken{round}"))
                    .add_receipt(
                        factory(room.room_id)
                            .read_receipts()
                            .add(
                                event_id("newer", 0),
                                own,
                                ReceiptType::Read,
                                ReceiptThread::Unthreaded,
                            )
                            .into_event(),
                    ),
            )
            .await;
        tokio::time::timeout(Duration::from_secs(10), async {
            while room.timeline_row().thread_receipts.refreshed < 2 * round {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("every thread gets its receipt");
    }

    let history = room.actor.history_activity_diagnostics();
    let counts = |updates| matrix_sdk::event_cache::ReceiptOnlyThreadCounts {
        updates,
        refreshed: updates,
        gaps_created: 0,
    };
    assert_eq!(room.timeline_row().thread_receipts, counts(2 * ROUNDS));
    assert_eq!(
        history
            .receipt_threads
            .iter()
            .map(|row| (row.thread, row.counts))
            .collect::<Vec<_>>(),
        [(0, counts(ROUNDS)), (1, counts(ROUNDS))]
    );

    let _guard = koushi_diagnostics::test_support::lock_async().await;
    let lines = history_lines(history);
    let reported = |parts: [&str; 4]| {
        lines
            .iter()
            .filter(|line| parts.iter().all(|part| line.contains(part)))
            .count()
    };
    assert_eq!(
        reported([
            "scope=thread_timeline",
            "receipt_only_updates=6",
            "receipt_only_refreshed=6",
            "receipt_only_gaps_created=0",
        ]),
        1,
        "{lines:#?}"
    );
    assert_eq!(
        reported([
            "thread_alias=",
            "receipt_only_updates=3",
            "receipt_only_refreshed=3",
            "receipt_only_gaps_created=0",
        ]),
        2,
        "{lines:#?}"
    );
    for line in &lines {
        for private in ["example", "!", "$", "@", "inactive", "roomtoken", "newer"] {
            assert!(!line.contains(private), "{private} in {line}");
        }
    }
}

/// The threads that gained gaps come first, and the rows end at a limit.
#[tokio::test]
async fn the_rows_of_threads_with_receipts_are_bounded() {
    let _guard = koushi_diagnostics::test_support::lock_async().await;
    let receipt_threads = (0..40)
        .map(|thread| ThreadReceiptDiagnostics {
            room_alias: 1,
            thread,
            counts: matrix_sdk::event_cache::ReceiptOnlyThreadCounts {
                updates: 5,
                refreshed: 5 - u64::from(thread == 39),
                gaps_created: u64::from(thread == 39),
            },
        })
        .collect();
    let lines = history_lines(HistoryActivityDiagnostics {
        receipt_threads,
        ..Default::default()
    });
    let rows = lines
        .iter()
        .filter(|line| line.contains("thread_alias="))
        .collect::<Vec<_>>();
    assert_eq!(rows.len(), 24, "{lines:#?}");
    assert!(
        rows[0].contains("receipt_only_gaps_created=1"),
        "{lines:#?}"
    );
    assert!(
        lines.iter().any(|line| {
            line.contains("receipt_threads_total=40")
                && line.contains("receipt_threads_reported=24")
        }),
        "{lines:#?}"
    );
}

/// The ledger keeps a fixed number of rooms, the recently active ones.
#[test]
fn the_rows_of_the_catch_up_are_bounded() {
    let ledger = crate::search_crawler::CrawlHistoryLedger::default();
    let most = crate::search_crawler::MAX_LEDGER_ROOMS;
    for n in 0..most + 10 {
        ledger.record_turn_for_test("!kept:example.invalid");
        ledger.record_turn_for_test(&format!("!room{n}:example.invalid"));
    }
    let (rows, dropped) = ledger.snapshot();
    assert_eq!(rows.len(), most);
    assert_eq!(dropped, 11);
    let kept = ledger.room("!kept:example.invalid").unwrap();
    assert_eq!(kept.turns, most as u64 + 10);
}
