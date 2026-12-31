//! #2780: disabling a room races the crawler. Every test drives the production
//! page loop, index writer and durable record; only the moment the policy
//! changes is injected.

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use futures_util::FutureExt as _;
use matrix_sdk::event_cache::LiveSearchBatching;
use matrix_sdk::ruma::events::tag::{TagInfo, TagName, Tags};
use matrix_sdk::ruma::{RoomId, room_id};
use matrix_sdk_base::event_cache::store::{EventCacheStore as _, EventCacheStoreLockState};
use tokio::sync::{broadcast, mpsc};

use super::history_batching::{count_search_hits, persisted_reads, setup_persisted_room};
use super::*;
use crate::search::{
    CrawlerRoomsNotification, SearchActor, SearchActorHandle, SearchActorMessage,
    apply_room_list_indexing_policy, fence_indexing_policy,
};
use crate::store::StoreActor;
use crate::store::test_support::{file_store_actor, make_key_id};
use koushi_protocol::event::CoreEvent;
use koushi_protocol::ids::{RequestId, RuntimeConnectionId};
use koushi_state::AppAction;

const NEWEST: &str = "$hist-newest:example.invalid";

/// The stores that outlive one actor, so a second actor is a restart.
struct Installation {
    session: Arc<MatrixClientSession>,
    store: StoreActor,
    key_id: koushi_protocol::SessionKeyId,
    instance: String,
    _dirs: (tempfile::TempDir, tempfile::TempDir),
}

struct RunningActor {
    actor: SearchActor,
    action_rx: mpsc::Receiver<Vec<AppAction>>,
    _event_rx: broadcast::Receiver<CoreEvent>,
    _msg_tx: mpsc::Sender<SearchActorMessage>,
}

impl Installation {
    fn new(session: Arc<MatrixClientSession>) -> Self {
        let dirs = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let key_id = make_key_id();
        let store = file_store_actor(&dirs.0, &dirs.1);
        let instance = store.search_index_instance(&key_id).unwrap();
        Self {
            session,
            store,
            key_id,
            instance,
            _dirs: dirs,
        }
    }

    /// Start an actor from the durable record, as a launch does.
    fn start(&self) -> RunningActor {
        let (action_tx, action_rx) = mpsc::channel(512);
        let (event_tx, event_rx) = broadcast::channel(32);
        let (msg_tx, msg_rx) = mpsc::channel(32);
        let mut actor = SearchActor::new_for_crawl_test(
            self.session.clone(),
            action_tx,
            event_tx,
            msg_rx,
            AccountWorkScheduler::default(),
            (
                self.store.clone(),
                self.key_id.clone(),
                self.instance.clone(),
            ),
        );
        if let Some(progress) = self.store.load_search_progress(&self.key_id).unwrap() {
            actor.adopt_loaded_progress(progress, self.instance.clone());
        }
        RunningActor {
            actor,
            action_rx,
            _event_rx: event_rx,
            _msg_tx: msg_tx,
        }
    }

    fn record(&self, room_id: &RoomId) -> crate::store::search_progress::RoomCrawlProgress {
        self.store
            .load_search_progress(&self.key_id)
            .unwrap()
            .expect("a durable crawl record")
            .room(room_id.as_str())
            .expect("a record for the room")
            .clone()
    }

    async fn set_policy(&self, disabled: &[&RoomId]) {
        self.session
            .apply_search_indexing_policy(&room_set(disabled), false)
            .await;
    }

    async fn run_page(&self, checkpoint: HistoryCrawlCheckpoint) -> HistoryCrawlPageResult {
        run_history_crawl_page(
            self.session.clone(),
            AccountWorkScheduler::default(),
            checkpoint,
        )
        .await
    }

    /// Crawl until the actor has nothing queued.
    async fn crawl_all(&self, running: &mut RunningActor) {
        for _ in 0..60 {
            let Some(checkpoint) = running.actor.pop_crawl_checkpoint_for_test() else {
                return;
            };
            let result = self.run_page(checkpoint).await;
            assert!(matches!(result, HistoryCrawlPageResult::Success { .. }));
            running.actor.handle_crawl_result_for_test(result).await;
        }
        panic!("the crawl did not finish");
    }

    /// Whether message `n` of [`setup_persisted_room`] is indexed. A query also
    /// returns candidates that share its n-grams, so the event id decides.
    async fn finds(&self, room_id: &RoomId, n: usize) -> bool {
        count_search_hits(&self.session, room_id, &format!("token{n:05}"))
            .await
            .contains(&format!("$hist{n:05}:example.invalid"))
    }

    async fn hits(&self, room_id: &RoomId, query: &str) -> usize {
        count_search_hits(&self.session, room_id, query).await.len()
    }
}

impl RunningActor {
    async fn notify(&mut self, room_id: &RoomId, latest: &str, disabled: &[&RoomId]) {
        self.actor
            .handle_rooms_available_for_test(notification(room_id, latest, disabled))
            .await;
    }

    async fn start_manual_crawl(&mut self, room_id: &RoomId) {
        self.actor
            .handle_actor_message_for_test(SearchActorMessage::StartHistoryCrawl {
                request_id: RequestId {
                    connection_id: RuntimeConnectionId(1),
                    sequence: 1,
                },
                room_id: room_id.to_string(),
                settings: SearchCrawlerSettings::default(),
            })
            .await;
    }

    fn stopped_rows(&mut self) -> usize {
        std::iter::from_fn(|| self.action_rx.try_recv().ok())
            .flatten()
            .filter(|action| matches!(action, AppAction::HistoryCrawlStopped { .. }))
            .count()
    }
}

struct SpawnedActor {
    action_rx: mpsc::Receiver<Vec<AppAction>>,
    _event_rx: broadcast::Receiver<CoreEvent>,
    msg_tx: mpsc::Sender<SearchActorMessage>,
    _index_tx: mpsc::Sender<crate::search::SearchIndexMessage>,
    task: crate::executor::JoinHandle<()>,
    actions: Vec<AppAction>,
}

impl Drop for SpawnedActor {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl SpawnedActor {
    async fn notify(&self, room_id: &RoomId, latest: &str, disabled: &[&RoomId]) {
        self.msg_tx
            .send(SearchActorMessage::RoomsAvailable(notification(
                room_id, latest, disabled,
            )))
            .await
            .unwrap();
    }

    fn drain_actions(&mut self) {
        while let Ok(batch) = self.action_rx.try_recv() {
            self.actions.extend(batch);
        }
    }

    async fn wait_for(&mut self, what: &str, mut done: impl FnMut(&[AppAction]) -> bool) {
        tokio::time::timeout(Duration::from_secs(20), async {
            loop {
                self.drain_actions();
                if done(&self.actions) {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("timed out waiting for {what}"));
    }

    fn has_completed(&self, room_id: &RoomId) -> bool {
        self.actions.iter().any(|action| {
            matches!(action, AppAction::HistoryCrawlCompleted { room_id: done, .. } if done == room_id.as_str())
        })
    }
}

impl Installation {
    fn start_spawned(&self) -> SpawnedActor {
        let (action_tx, action_rx) = mpsc::channel(512);
        let (event_tx, event_rx) = broadcast::channel(32);
        let (msg_tx, msg_rx) = mpsc::channel(32);
        let (index_tx, index_rx) = mpsc::channel(64);
        let mut actor = SearchActor::new_for_crawl_test(
            self.session.clone(),
            action_tx,
            event_tx,
            msg_rx,
            AccountWorkScheduler::default(),
            (
                self.store.clone(),
                self.key_id.clone(),
                self.instance.clone(),
            ),
        );
        if let Some(progress) = self.store.load_search_progress(&self.key_id).unwrap() {
            actor.adopt_loaded_progress(progress, self.instance.clone());
        }
        let task = actor.spawn_run_for_crawl_test(index_rx);
        SpawnedActor {
            action_rx,
            _event_rx: event_rx,
            msg_tx,
            _index_tx: index_tx,
            task,
            actions: Vec::new(),
        }
    }
}

fn room_set(rooms: &[&RoomId]) -> BTreeSet<String> {
    rooms.iter().map(|room_id| room_id.to_string()).collect()
}

fn notification(room_id: &RoomId, latest: &str, disabled: &[&RoomId]) -> CrawlerRoomsNotification {
    CrawlerRoomsNotification {
        room_ids: vec![room_id.to_string()],
        latest_event_ids: [(room_id.to_string(), latest.to_owned())]
            .into_iter()
            .collect(),
        disabled_room_ids: room_set(disabled),
        reopened_room_ids: Default::default(),
        indexing_held: false,
        settings: SearchCrawlerSettings::default(),
    }
}

/// Disables the room when the crawler reads the clock after its first page: the
/// page has been read and is not committed.
struct DisableAfterFirstPage {
    session: Arc<MatrixClientSession>,
    room_id: String,
    calls: AtomicU64,
    /// Whether the batch then ends (and writes) or goes on to the next page.
    end_batch: bool,
}

impl CrawlClock for DisableAfterFirstPage {
    fn now(&self) -> Duration {
        match self.calls.fetch_add(1, Ordering::SeqCst) {
            0 => Duration::ZERO,
            _ => {
                self.session
                    .apply_search_indexing_policy(&[self.room_id.clone()].into(), false)
                    .now_or_never()
                    .expect("no queue is being dropped");
                if self.end_batch {
                    Duration::from_secs(24 * 60 * 60)
                } else {
                    Duration::ZERO
                }
            }
        }
    }
}

/// A page the SDK rejects, at either point of the race, must leave the durable
/// checkpoint at the last commit. Before, the rejected write counted as success
/// and the events of that page were never searchable again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_page_disabled_in_flight_never_advances_the_durable_checkpoint() {
    for (end_batch, name) in [
        (true, "!policy-race-write:example.invalid"),
        (false, "!policy-race-next-page:example.invalid"),
    ] {
        let room_id = RoomId::parse(name).unwrap();
        let (_server, _client, session, _index, _sdk, _cache) =
            setup_persisted_room(&room_id, 400, "racecrawl").await;
        let install = Installation::new(session.clone());
        let mut first = install.start();
        first.notify(&room_id, NEWEST, &[]).await;

        let mut checkpoint = first.actor.pop_crawl_checkpoint_for_test().unwrap();
        checkpoint.commit_limits.max_events = 100;
        let result = install.run_page(checkpoint).await;
        assert!(matches!(
            result,
            HistoryCrawlPageResult::Success {
                completed: false,
                ..
            }
        ));
        first.actor.handle_crawl_result_for_test(result).await;
        let committed = install.record(&room_id);
        assert!(committed.resume_checkpoint.is_some());

        let mut checkpoint = first.actor.pop_crawl_checkpoint_for_test().unwrap();
        let cursor = checkpoint.persisted_cursor;
        let anchor = checkpoint.persisted_cursor_anchor_event_id.clone();
        checkpoint.commit_limits.max_events = 10_000;
        checkpoint.clock = Some(Arc::new(DisableAfterFirstPage {
            session: session.clone(),
            room_id: room_id.to_string(),
            calls: AtomicU64::new(0),
            end_batch,
        }));
        let result = install.run_page(checkpoint).await;
        let HistoryCrawlPageResult::Rejected { checkpoint } = &result else {
            panic!("a disabled page must be rejected, not reported as indexed");
        };
        assert_eq!(checkpoint.persisted_cursor, cursor);
        assert_eq!(checkpoint.persisted_cursor_anchor_event_id, anchor);

        first.actor.handle_crawl_result_for_test(result).await;
        assert_eq!(
            install.record(&room_id),
            committed,
            "the rejected page must not change the durable record"
        );
        assert!(
            first.actor.pop_crawl_checkpoint_for_test().is_none(),
            "the rejected room waits for the policy instead of spinning"
        );
        assert!(first.stopped_rows() >= 1, "the room's crawl row settles");
        assert!(!install.finds(&room_id, 0).await);

        // The policy reaches the actor, the app restarts, the room is enabled.
        first.notify(&room_id, NEWEST, &[&room_id]).await;
        drop(first);
        let mut second = install.start();
        install.set_policy(&[]).await;
        second.notify(&room_id, NEWEST, &[]).await;
        install.crawl_all(&mut second).await;
        for n in [0, 98, 150, 199, 250, 299, 398] {
            assert!(
                install.finds(&room_id, n).await,
                "event {n} is searchable after the catch-up"
            );
        }
        assert!(install.record(&room_id).backfill_complete);
    }
}

/// The policy may be lifted before the actor hears that it was set. The rejected
/// room is then queued again at once, because no notification will name it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rejected_page_retries_when_the_room_is_enabled_again_already() {
    let room_id = room_id!("!policy-flap:example.invalid");
    let (_server, _client, session, _index, _sdk, _cache) =
        setup_persisted_room(room_id, 20, "flapcrawl").await;
    let install = Installation::new(session);
    let mut running = install.start();
    running.notify(room_id, NEWEST, &[]).await;
    let checkpoint = running.actor.pop_crawl_checkpoint_for_test().unwrap();
    install.set_policy(&[room_id]).await;
    let result = install.run_page(checkpoint).await;
    assert!(matches!(result, HistoryCrawlPageResult::Rejected { .. }));
    install.set_policy(&[]).await;
    running.actor.handle_crawl_result_for_test(result).await;
    install.crawl_all(&mut running).await;
    assert!(install.finds(room_id, 0).await);
}

/// A page queued before the room was disabled reads nothing for search: no
/// stored event body and no `/messages` request.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_queued_page_of_a_disabled_room_reads_neither_store_nor_network() {
    let room_id = room_id!("!policy-queued:example.invalid");
    let (server, _client, session, _index, _sdk, _cache) =
        setup_persisted_room(room_id, 200, "queuedcrawl").await;
    let install = Installation::new(session.clone());
    let mut running = install.start();
    running.notify(room_id, NEWEST, &[]).await;
    let checkpoint = running.actor.pop_crawl_checkpoint_for_test().unwrap();
    let mut network = checkpoint.clone();
    network.history_source = CrawlHistorySource::Network;

    install.set_policy(&[room_id]).await;
    let reads = persisted_reads(&session).await.body_rows_decoded;
    let requests = server.server().received_requests().await.unwrap().len();
    for checkpoint in [checkpoint, network] {
        let result = install.run_page(checkpoint).await;
        let HistoryCrawlPageResult::Rejected { checkpoint } = result else {
            panic!("a queued page of a disabled room must be rejected");
        };
        assert!(
            checkpoint.network_pin.is_none(),
            "a rejected gap repair must not pin the room's history"
        );
    }
    assert_eq!(persisted_reads(&session).await.body_rows_decoded, reads);
    assert_eq!(
        server.server().received_requests().await.unwrap().len(),
        requests
    );

    // Still queued in the actor: the notification removes it, and enabling the
    // room after a restart reads the whole room.
    let mut queued = install.start();
    queued.notify(room_id, NEWEST, &[]).await;
    queued.notify(room_id, NEWEST, &[room_id]).await;
    assert!(queued.actor.pop_crawl_checkpoint_for_test().is_none());
    assert!(queued.stopped_rows() >= 1);
    drop(queued);
    let mut restarted = install.start();
    install.set_policy(&[]).await;
    restarted.notify(room_id, NEWEST, &[]).await;
    install.crawl_all(&mut restarted).await;
    assert!(install.finds(room_id, 0).await);
}

/// Disable and enable can collapse into one undelivered notification. The SDK
/// dropped the room's live work in between, so the settled room is read again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_disable_lost_to_coalescing_still_owes_a_reread() {
    let room_id = room_id!("!policy-coalesced:example.invalid");
    let (_server, client, session, _index, _sdk, _cache) =
        setup_persisted_room(room_id, 20, "coalesced").await;
    let install = Installation::new(session);
    let mut running = install.start();
    running.notify(room_id, NEWEST, &[]).await;
    install.crawl_all(&mut running).await;
    assert!(install.record(room_id).backfill_complete);
    // What the SDK worker dropped while the room was disabled.
    client.search_index().clear().await.unwrap();

    let mut latest = notification(room_id, NEWEST, &[]);
    latest.supersede(notification(room_id, NEWEST, &[room_id]));
    running.actor.handle_rooms_available_for_test(latest).await;
    install.crawl_all(&mut running).await;
    assert!(install.finds(room_id, 0).await);
}

/// While the policy is unknown nothing is crawled and nothing is forgotten.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_held_notification_starts_no_crawl() {
    let room_id = room_id!("!policy-held:example.invalid");
    let (_server, _client, session, _index, _sdk, _cache) =
        setup_persisted_room(room_id, 20, "heldcrawl").await;
    let install = Installation::new(session);
    let mut running = install.start();
    let mut held = notification(room_id, NEWEST, &[]);
    held.indexing_held = true;
    running.actor.handle_rooms_available_for_test(held).await;
    assert!(running.actor.pop_crawl_checkpoint_for_test().is_none());
    running.notify(room_id, NEWEST, &[]).await;
    assert!(running.actor.pop_crawl_checkpoint_for_test().is_some());
}

/// Long enough for the worker to look at its queue several times.
const SEVERAL_LOOKS: Duration = Duration::from_secs(1);

fn low_priority_tag() -> Tags {
    Tags::from([(TagName::LowPriority, TagInfo::new())])
}

/// A room whose live messages wait in the durable queue, with an index and a
/// settled crawl record.
struct LiveRoom {
    server: MatrixMockServer,
    client: matrix_sdk::Client,
    install: Installation,
    room_id: &'static RoomId,
    factory: EventFactory,
    _dirs: [tempfile::TempDir; 3],
}

impl LiveRoom {
    /// Its queue is not due until [`Self::make_due`], however slow the host is.
    async fn start(room_id: &'static RoomId) -> Self {
        Self::start_with_batching(
            room_id,
            Duration::from_secs(24 * 60 * 60),
            Duration::from_millis(400),
            low_priority_tag(),
            Tags::new(),
        )
        .await
    }

    /// A room left on the 24 h low-priority delay after settling its history,
    /// so a later untag to normal priority exercises the capped completion wait.
    async fn start_low_priority_24h(room_id: &'static RoomId) -> Self {
        Self::start_with_batching(
            room_id,
            Duration::from_millis(400),
            Duration::from_secs(24 * 60 * 60),
            Tags::new(),
            low_priority_tag(),
        )
        .await
    }

    async fn start_with_batching(
        room_id: &'static RoomId,
        normal: Duration,
        low_priority: Duration,
        initial_tags: Tags,
        final_tags: Tags,
    ) -> Self {
        let server = MatrixMockServer::new().await;
        let dirs = [
            tempfile::tempdir().unwrap(),
            tempfile::tempdir().unwrap(),
            tempfile::tempdir().unwrap(),
        ];
        let index = matrix_sdk::search_index::SearchIndexStoreKind::encrypted_directory_ngram(
            dirs[0].path().to_owned(),
            "synthetic-policy-key".into(),
            2,
            4,
        )
        .unwrap();
        let client = server
            .client_builder()
            .on_builder(|builder| {
                builder
                    .sqlite_store_with_cache_path(
                        dirs[1].path(),
                        dirs[2].path(),
                        Some("synthetic-sdk-key"),
                    )
                    .search_index_store(index)
                    .with_live_search_batching(Some(LiveSearchBatching {
                        normal,
                        low_priority,
                    }))
            })
            .build()
            .await;
        let factory = EventFactory::new()
            .room(room_id)
            .sender(user_id!("@writer:example.invalid"));
        server
            .sync_room(
                &client,
                JoinedRoomBuilder::new(room_id)
                    .add_account_data(factory.tag(initial_tags))
                    .add_timeline_event(
                        factory
                            .text_msg("originalneedle")
                            .event_id(event_id!("$original:example.invalid")),
                    ),
            )
            .await;
        let session = indexed_session_for(&client, &server, dirs[0].path());
        let live = Self {
            server,
            client,
            install: Installation::new(session),
            room_id,
            factory,
            _dirs: dirs,
        };
        live.wait("the first message is indexed", async || {
            live.install.hits(room_id, "originalneedle").await == 1
        })
        .await;
        let mut running = live.install.start();
        running
            .notify(room_id, "$original:example.invalid", &[])
            .await;
        live.install.crawl_all(&mut running).await;
        assert!(live.install.record(room_id).backfill_complete);
        live.set_tags(final_tags).await;
        live
    }

    async fn set_tags(&self, tags: Tags) {
        self.server
            .sync_room(
                &self.client,
                JoinedRoomBuilder::new(self.room_id).add_account_data(self.factory.tag(tags)),
            )
            .await;
    }

    /// Let the worker commit the queue: the short delay applies from now on.
    async fn make_due(&self) {
        self.set_tags(low_priority_tag()).await;
    }

    async fn wait(&self, what: &str, mut done: impl AsyncFnMut() -> bool) {
        tokio::time::timeout(Duration::from_secs(20), async {
            while !done().await {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("timed out: {what}"));
    }

    async fn receive(
        &self,
        event: impl Into<
            matrix_sdk_base::ruma::serde::Raw<matrix_sdk_base::ruma::events::AnySyncTimelineEvent>,
        >,
    ) {
        self.server
            .sync_room(
                &self.client,
                JoinedRoomBuilder::new(self.room_id).add_timeline_event(event),
            )
            .await;
    }

    async fn pending(&self) -> usize {
        let (EventCacheStoreLockState::Clean(store) | EventCacheStoreLockState::Dirty(store)) =
            self.client.event_cache_store().lock().await.unwrap();
        store.deferred_search_rooms().await.unwrap().len()
    }

    /// Whether message `n` of [`passed_by_an_unfinished_crawl`] is indexed.
    async fn finds_passed(&self, n: usize) -> bool {
        count_search_hits(
            &self.install.session,
            self.room_id,
            &format!("passedneedle{n:03}"),
        )
        .await
        .contains(&format!("$passed{n:03}:example.invalid"))
    }

    /// Restart after [`passed_by_an_unfinished_crawl`] with every room enabled.
    /// A message the crawl resumes past is found only if the queue still has it.
    async fn resumes_past_the_queue_without_loss(&self, running: RunningActor) {
        drop(running);
        let mut restarted = self.install.start();
        self.install.set_policy(&[]).await;
        restarted.notify(self.room_id, LAST_PASSED, &[]).await;
        self.install.crawl_all(&mut restarted).await;
        self.make_due().await;
        self.wait("the queue is settled", async || self.pending().await == 0)
            .await;
        for n in [0, 150, 250, 299] {
            assert!(self.finds_passed(n).await, "message {n} was lost");
        }
    }

    /// Tell a running actor about the disable, restart, enable, and catch up.
    async fn restart_enabled(&self, latest: &str) {
        let mut running = self.install.start();
        running.notify(self.room_id, latest, &[self.room_id]).await;
        assert!(
            self.install.record(self.room_id).needs_reread,
            "the dropped live work is owed durably"
        );
        drop(running);
        let mut restarted = self.install.start();
        self.install.set_policy(&[]).await;
        restarted.notify(self.room_id, latest, &[]).await;
        self.install.crawl_all(&mut restarted).await;
    }
}

/// A live batch that becomes due after the disable is dropped, and the message
/// is found again after the room is enabled in the next session.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_live_batch_due_after_the_disable_is_dropped_and_caught_up_after_restart() {
    let live = LiveRoom::start(room_id!("!policy-live:example.invalid")).await;
    live.receive(
        live.factory
            .text_msg("dueneedle")
            .event_id(event_id!("$due:example.invalid")),
    )
    .await;
    live.wait("the message is queued", async || live.pending().await == 1)
        .await;
    live.install.set_policy(&[live.room_id]).await;
    live.make_due().await;
    live.wait("the due batch is dropped", async || {
        live.pending().await == 0
    })
    .await;
    assert_eq!(live.install.hits(live.room_id, "dueneedle").await, 0);
    assert_eq!(live.install.hits(live.room_id, "originalneedle").await, 1);

    live.restart_enabled("$due:example.invalid").await;
    assert_eq!(live.install.hits(live.room_id, "dueneedle").await, 1);
    assert_eq!(live.install.hits(live.room_id, "originalneedle").await, 1);
}

/// The newest message of [`passed_by_an_unfinished_crawl`].
const LAST_PASSED: &str = "$passed299:example.invalid";

/// 300 messages wait in the durable live queue, and an unfinished crawl has
/// saved a resume checkpoint past the newest of them.
async fn passed_by_an_unfinished_crawl(room_id: &'static RoomId) -> (LiveRoom, RunningActor) {
    let mut live = LiveRoom::start(room_id).await;
    // The same room without a crawl record, so its crawl starts over.
    live.install = Installation::new(live.install.session.clone());
    let mut messages = JoinedRoomBuilder::new(live.room_id);
    for n in 0..300 {
        let id = matrix_sdk::ruma::EventId::parse(format!("$passed{n:03}:example.invalid"));
        messages = messages.add_timeline_event(
            live.factory
                .text_msg(format!("passedneedle{n:03}"))
                .event_id(id.unwrap()),
        );
    }
    live.server.sync_room(&live.client, messages).await;
    live.wait("the messages are queued", async || {
        live.pending().await == 1
    })
    .await;

    let mut running = live.install.start();
    running.notify(live.room_id, LAST_PASSED, &[]).await;
    let mut checkpoint = running.actor.pop_crawl_checkpoint_for_test().unwrap();
    checkpoint.commit_limits.max_events = 100;
    let result = live.install.run_page(checkpoint).await;
    assert!(matches!(
        result,
        HistoryCrawlPageResult::Success {
            completed: false,
            ..
        }
    ));
    running.actor.handle_crawl_result_for_test(result).await;
    let passed = live.install.record(live.room_id);
    assert!(!passed.backfill_complete && !passed.needs_reread);
    let resume = passed.resume_checkpoint.expect("an unfinished crawl");
    assert_eq!(resume.store_tail_event_id.as_deref(), Some(LAST_PASSED));
    assert_eq!(live.pending().await, 1, "the page left them to the queue");
    (live, running)
}

/// A page leaves messages of the durable live queue to that queue and still moves
/// the resume checkpoint past them. Disabling the room then drops them, so an
/// unfinished crawl may not resume below them: no newer event would reveal it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn deferred_messages_an_unfinished_crawl_passed_are_read_after_the_enable() {
    let (live, running) =
        passed_by_an_unfinished_crawl(room_id!("!policy-passed:example.invalid")).await;
    drop(running);

    live.install.set_policy(&[live.room_id]).await;
    live.wait("the queue is dropped", async || live.pending().await == 0)
        .await;
    assert!(!live.finds_passed(299).await, "nothing had indexed them");

    live.restart_enabled(LAST_PASSED).await;
    for n in [0, 150, 250, 299] {
        assert!(
            live.finds_passed(n).await,
            "message {n} is searchable again"
        );
    }
}

/// The two ways a room becomes excluded.
#[derive(Clone, Copy)]
enum PolicyPath {
    /// The settings command and its fence.
    Fence,
    /// A room list, for example after a Space rule changed.
    RoomList { held: bool },
}

impl PolicyPath {
    /// Enforce `disabled` through production code, with `running` as the search
    /// actor. Returns whether the SDK is held afterwards.
    async fn apply(
        self,
        live: &LiveRoom,
        running: &mut RunningActor,
        disabled: &[&RoomId],
    ) -> bool {
        let (handle, mut inbox) = SearchActorHandle::controlled_inbox_for_testing();
        let session = live.install.session.clone();
        let disabled = room_set(disabled);
        let enforce = async move {
            match self {
                Self::Fence => {
                    fence_indexing_policy(&session, Some(&handle), disabled, false).await
                }
                Self::RoomList { held } => {
                    apply_room_list_indexing_policy(&session, Some(&handle), &disabled, held).await
                }
            }
            // The handle ends here, and with it the inbox below.
        };
        let serve = async {
            while let Some(message) = inbox.recv().await {
                running.actor.handle_actor_message_for_test(message).await;
            }
        };
        tokio::join!(enforce, serve).0
    }
}

/// The progress file while nothing can be written to it.
struct BlockedRecord {
    path: std::path::PathBuf,
    saved: Vec<u8>,
}

impl BlockedRecord {
    fn new(install: &Installation) -> Self {
        let path = install.store.account_search_progress_path(&install.key_id);
        let saved = std::fs::read(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        // A directory where the record belongs makes the write fail.
        std::fs::create_dir_all(path.join("blocker")).unwrap();
        Self { path, saved }
    }

    /// Allow writes again. The failed ones left the earlier record as it was.
    fn unblock(self) {
        std::fs::remove_dir_all(&self.path).unwrap();
        std::fs::write(&self.path, self.saved).unwrap();
    }
}

/// The reread that a disable owes cannot be saved, and the app ends before the
/// write is retried. The record on disk still resumes past the queued messages,
/// so the queue must have kept them, whichever way the room was excluded.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_progress_save_keeps_the_deferred_messages_across_a_restart() {
    let recover = async |path: PolicyPath, room_id: &'static RoomId| {
        let (live, mut running) = passed_by_an_unfinished_crawl(room_id).await;
        let record = BlockedRecord::new(&live.install);
        let held = path.apply(&live, &mut running, &[room_id]).await;
        // The worker has looked at the queue under the new policy when it either
        // reports held work or has dropped the queue.
        live.wait("the worker sees the policy", async || {
            live.install.session.take_search_indexing_blocked_work() || live.pending().await == 0
        })
        .await;
        assert!(
            !live.finds_passed(299).await,
            "an excluded room gets no new content, saved or not"
        );
        drop(running);
        record.unblock();
        let old = live.install.record(room_id);
        assert!(!old.needs_reread && old.resume_checkpoint.is_some());

        // The next session, in which the room is enabled again.
        let mut restarted = live.install.start();
        let still_held = PolicyPath::RoomList { held }
            .apply(&live, &mut restarted, &[])
            .await;
        assert!(!still_held);
        restarted.notify(room_id, LAST_PASSED, &[]).await;
        live.install.crawl_all(&mut restarted).await;
        live.make_due().await;
        live.wait("the queue is settled", async || live.pending().await == 0)
            .await;
        for n in [0, 150, 250, 299] {
            assert!(live.finds_passed(n).await, "message {n} was lost");
        }
        assert!(held, "the SDK is held while the reread is not saved");
    };
    tokio::join!(
        recover(
            PolicyPath::Fence,
            room_id!("!policy-unsaved-fence:example.invalid")
        ),
        recover(
            PolicyPath::RoomList { held: false },
            room_id!("!policy-unsaved-list:example.invalid")
        ),
    );
}

/// The progress directory while it cannot be synced. The record can still be
/// replaced or removed, but the change is not known to survive a crash.
#[cfg(unix)]
struct UnsyncedRecord {
    path: std::path::PathBuf,
    saved: Vec<u8>,
}

#[cfg(unix)]
impl UnsyncedRecord {
    fn new(install: &Installation) -> Self {
        let path = install.store.account_search_progress_path(&install.key_id);
        let saved = std::fs::read(&path).unwrap();
        let unsynced = Self { path, saved };
        // Without the read permission the directory cannot be opened for a sync.
        unsynced.set_directory_mode(0o300);
        assert!(std::fs::File::open(unsynced.path.parent().unwrap()).is_err());
        unsynced
    }

    fn set_directory_mode(&self, mode: u32) {
        use std::os::unix::fs::PermissionsExt as _;
        let directory = self.path.parent().unwrap();
        std::fs::set_permissions(directory, std::fs::Permissions::from_mode(mode)).unwrap();
    }

    /// The machine stops, and the directory comes back as it was last synced.
    fn crash(self) {
        self.set_directory_mode(0o700);
        std::fs::write(&self.path, self.saved).unwrap();
    }
}

/// The record is replaced or removed, but its directory cannot be synced, and a
/// crash brings the earlier record back. That record resumes past the queued
/// messages, so the queue must have kept them.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unsynced_progress_directory_keeps_the_deferred_messages_across_a_crash() {
    let recover = async |path: PolicyPath, removes: bool, room_id: &'static RoomId| {
        let (live, mut running) = passed_by_an_unfinished_crawl(room_id).await;
        if removes {
            // A session that could not read the record replaces it by an empty
            // one, and an empty record is a removed file.
            drop(running);
            running = live.install.start();
            running
                .actor
                .handle_actor_message_for_test(SearchActorMessage::AdoptCrawlProgress {
                    progress: Err(()),
                    index_instance: live.install.instance.clone(),
                    writer: Some((live.install.store.clone(), live.install.key_id.clone())),
                })
                .await;
        }
        let record = UnsyncedRecord::new(&live.install);
        let held = path.apply(&live, &mut running, &[room_id]).await;
        assert_eq!(record.path.exists(), !removes, "the file itself changed");
        // The retry of a removal finds no file and still has to sync.
        let still_held = PolicyPath::RoomList { held }
            .apply(&live, &mut running, &[room_id])
            .await;
        live.wait("the worker sees the policy", async || {
            live.install.session.take_search_indexing_blocked_work() || live.pending().await == 0
        })
        .await;
        drop(running);
        record.crash();
        let old = live.install.record(room_id);
        assert!(!old.needs_reread && old.resume_checkpoint.is_some());

        // The next session, in which the room is enabled again.
        let mut restarted = live.install.start();
        PolicyPath::RoomList { held: still_held }
            .apply(&live, &mut restarted, &[])
            .await;
        restarted.notify(room_id, LAST_PASSED, &[]).await;
        live.install.crawl_all(&mut restarted).await;
        live.make_due().await;
        live.wait("the queue is settled", async || live.pending().await == 0)
            .await;
        for n in [0, 150, 250, 299] {
            assert!(live.finds_passed(n).await, "message {n} was lost");
        }
        assert!(
            held && still_held,
            "the SDK is held until the sync succeeds"
        );
    };
    tokio::join!(
        recover(
            PolicyPath::Fence,
            false,
            room_id!("!policy-unsynced-fence:example.invalid")
        ),
        recover(
            PolicyPath::RoomList { held: false },
            false,
            room_id!("!policy-unsynced-list:example.invalid")
        ),
        recover(
            PolicyPath::Fence,
            true,
            room_id!("!policy-unsynced-removal:example.invalid")
        ),
    );
}

/// The worker is about to drop the queue of an excluded room when a hold starts.
/// Whichever comes first at the index writer lock decides: under the hold the
/// queue is kept, and a restart that resumes past it still finds its messages.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_hold_that_overtakes_an_exclusion_keeps_the_deferred_messages() {
    let room_id = room_id!("!policy-overtaken:example.invalid");
    let (live, running) = passed_by_an_unfinished_crawl(room_id).await;
    let index = live.client.search_index();
    let writer = index.lock().await;
    live.install.set_policy(&[room_id]).await;
    tokio::time::sleep(SEVERAL_LOOKS).await;
    live.install
        .session
        .apply_search_indexing_policy(&BTreeSet::new(), true)
        .await;
    drop(writer);
    live.wait("the worker sees the hold", async || {
        live.install.session.take_search_indexing_blocked_work() || live.pending().await == 0
    })
    .await;
    assert_eq!(live.pending().await, 1, "a hold keeps every queue");
    live.resumes_past_the_queue_without_loss(running).await;
}

/// The worker saw the exclusion and is dropping the queue, but another process has
/// the event store. A hold that starts then waits for the drop, so it never loses a
/// queue it promised to keep; what was dropped before it is owed on disk.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_hold_waits_for_a_drop_in_progress_whose_messages_are_owed() {
    a_hold_during_a_removal(false, room_id!("!policy-late-hold:example.invalid")).await;
}

/// The same for the other way a queue ends: its page was due and waited for the
/// index when the room was excluded, so the commit leaves the messages out and the
/// worker then acknowledges the page.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_hold_waits_for_the_acknowledgement_of_a_page_excluded_before_its_commit() {
    a_hold_during_a_removal(true, room_id!("!policy-late-hold-page:example.invalid")).await;
}

async fn a_hold_during_a_removal(page_is_due: bool, room_id: &'static RoomId) {
    let (live, mut running) = passed_by_an_unfinished_crawl(room_id).await;
    let other_process =
        matrix_sdk::SqliteEventCacheStore::open(live._dirs[2].path(), Some("synthetic-sdk-key"))
            .await
            .unwrap();
    let lease = async |duration_ms| {
        other_process
            .try_take_leased_lock(duration_ms, "default", "other process")
            .await
            .unwrap()
            .is_some()
    };
    let index = live.client.search_index();
    let mut writer = index.lock().await;
    if page_is_due {
        // The worker reads the page and then waits for the writer lock.
        live.make_due().await;
        tokio::time::sleep(SEVERAL_LOOKS).await;
    }
    running.notify(room_id, LAST_PASSED, &[room_id]).await;
    live.install.set_policy(&[room_id]).await;
    // Let the worker go on into the store only once it waits for the writer lock.
    // On a slow host it may not be there yet; then it gets another turn.
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            tokio::time::sleep(SEVERAL_LOOKS).await;
            live.wait("the other process has the store", async || {
                lease(60_000).await
            })
            .await;
            drop(writer);
            match tokio::time::timeout(Duration::from_millis(100), index.lock()).await {
                Err(_) => break,
                Ok(again) => writer = again,
            }
            assert!(lease(0).await, "the other process releases the store");
        }
    })
    .await
    .expect("the worker has the writer lock");

    let no_room = BTreeSet::new();
    let mut hold = std::pin::pin!(
        live.install
            .session
            .apply_search_indexing_policy(&no_room, true)
    );
    assert!(
        // The worker gives up on the store after about 1.3 seconds.
        tokio::time::timeout(Duration::from_millis(300), &mut hold)
            .await
            .is_err(),
        "a hold starts only after the queue was removed"
    );
    assert!(lease(0).await, "the other process releases the store");
    hold.await;
    assert_eq!(live.pending().await, 0, "the drop ended before the hold");
    assert!(live.install.record(room_id).needs_reread);
    live.resumes_past_the_queue_without_loss(running).await;
}

/// The queue is due, and the SDK worker is about to commit it, when the save
/// fails. The hold then rejects that commit, which must not acknowledge the page.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_progress_save_during_a_drain_keeps_the_deferred_messages() {
    let room_id = room_id!("!policy-unsaved-drain:example.invalid");
    let (live, mut running) = passed_by_an_unfinished_crawl(room_id).await;
    let record = BlockedRecord::new(&live.install);
    let index = live.client.search_index();
    // The worker reads its page and then waits here for the index.
    let writer = index.lock().await;
    live.make_due().await;
    tokio::time::sleep(SEVERAL_LOOKS).await;
    let session = live.install.session.clone();
    let release = async move {
        while session.search_indexing_allows_room(room_id.as_str()) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        drop(writer);
    };
    let excluded = [room_id];
    let (held, ()) = tokio::join!(
        PolicyPath::Fence.apply(&live, &mut running, &excluded),
        release
    );
    assert!(held);
    live.wait("the worker sees the hold", async || {
        live.install.session.take_search_indexing_blocked_work()
    })
    .await;
    tokio::time::sleep(SEVERAL_LOOKS).await;
    assert_eq!(live.pending().await, 1, "the rejected page stays queued");
    record.unblock();
}

/// The next room list retries the save. Once it succeeds, the exclusion applies
/// to its room only, the queue is dropped and the reread is owed on disk.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_room_list_applies_a_held_exclusion_once_the_reread_is_saved() {
    let room_id = room_id!("!policy-retry:example.invalid");
    let other = "!policy-retry-other:example.invalid";
    let (live, mut running) = passed_by_an_unfinished_crawl(room_id).await;
    let session = live.install.session.clone();
    let record = BlockedRecord::new(&live.install);
    let mut held = PolicyPath::Fence
        .apply(&live, &mut running, &[room_id])
        .await;
    assert!(held);
    held = PolicyPath::RoomList { held }
        .apply(&live, &mut running, &[room_id])
        .await;
    assert!(held, "the write still fails");
    assert!(!session.search_indexing_allows_room(other));

    record.unblock();
    held = PolicyPath::RoomList { held }
        .apply(&live, &mut running, &[room_id])
        .await;
    assert!(!held);
    assert!(live.install.record(room_id).needs_reread);
    assert!(session.search_indexing_allows_room(other));
    assert!(!session.search_indexing_allows_room(room_id.as_str()));
    live.wait("the queue is dropped", async || live.pending().await == 0)
        .await;
    drop(running);
    live.restart_enabled(LAST_PASSED).await;
    assert!(live.finds_passed(299).await);
}

/// A manual backfill keeps no durable position. Its page is rejected like any
/// other, and the room is read once it is enabled in the next session.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_manual_backfill_disabled_in_flight_is_rejected_and_caught_up_after_restart() {
    let room_id = room_id!("!policy-manual:example.invalid");
    let (_server, _client, session, _index, _sdk, _cache) =
        setup_persisted_room(room_id, 20, "manualcrawl").await;
    let install = Installation::new(session);
    let mut running = install.start();
    running.notify(room_id, NEWEST, &[]).await;
    // A manual start runs its page at once; take the page here instead.
    let mut checkpoint = running.actor.pop_crawl_checkpoint_for_test().unwrap();
    checkpoint.manual = true;
    install.set_policy(&[room_id]).await;
    let result = install.run_page(checkpoint).await;
    assert!(matches!(result, HistoryCrawlPageResult::Rejected { .. }));
    running.actor.handle_crawl_result_for_test(result).await;
    running.notify(room_id, NEWEST, &[room_id]).await;
    running.start_manual_crawl(room_id).await;
    assert!(
        running.actor.pop_crawl_checkpoint_for_test().is_none(),
        "a manual start does not override the exclusion"
    );
    assert!(!install.finds(room_id, 0).await);
    drop(running);

    let mut restarted = install.start();
    install.set_policy(&[]).await;
    restarted.notify(room_id, NEWEST, &[]).await;
    install.crawl_all(&mut restarted).await;
    assert!(install.finds(room_id, 0).await);
}

/// An edit received while the room is disabled removes the obsolete text at once
/// and indexes the replacement only after the room is enabled.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_edit_while_disabled_removes_the_old_text_and_is_caught_up_after_restart() {
    let live = LiveRoom::start(room_id!("!policy-edit:example.invalid")).await;
    live.install.set_policy(&[live.room_id]).await;
    live.receive(
        live.factory
            .text_msg("* replacementneedle")
            .edit(
                event_id!("$original:example.invalid"),
                matrix_sdk::ruma::events::room::message::RoomMessageEventContent::text_plain(
                    "replacementneedle",
                )
                .into(),
            )
            .event_id(event_id!("$edit:example.invalid")),
    )
    .await;
    live.wait("the obsolete text is removed", async || {
        live.install.hits(live.room_id, "originalneedle").await == 0
    })
    .await;
    live.wait("the queue is settled", async || live.pending().await == 0)
        .await;
    assert_eq!(
        live.install.hits(live.room_id, "replacementneedle").await,
        0,
        "the replacement is new content and stays out while disabled"
    );

    live.restart_enabled("$edit:example.invalid").await;
    assert_eq!(
        live.install.hits(live.room_id, "replacementneedle").await,
        1
    );
    assert_eq!(live.install.hits(live.room_id, "originalneedle").await, 0);
}

/// A key that arrives while the room is disabled makes no index work, and the
/// decrypted message is read once the room is enabled again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_late_decryption_while_disabled_waits_for_the_enable() {
    let room_id = room_id!("!policy-late:example.invalid");
    let (_server, client, session, _index, _sdk, _cache) =
        setup_persisted_room(room_id, 20, "latecrawl").await;
    let install = Installation::new(session.clone());
    let mut running = install.start();
    running.notify(room_id, NEWEST, &[]).await;
    install.crawl_all(&mut running).await;
    running.notify(room_id, NEWEST, &[room_id]).await;
    install.set_policy(&[room_id]).await;
    // The index lacks the message as long as it was undecryptable.
    client.search_index().clear().await.unwrap();

    let reads = persisted_reads(&session).await.body_rows_decoded;
    running
        .actor
        .handle_actor_message_for_test(SearchActorMessage::LateDecryptionResolved {
            room_id: room_id.to_string(),
        })
        .await;
    assert!(!running.actor.pump_starts_page_for_test().await);
    assert!(running.actor.pop_crawl_checkpoint_for_test().is_none());
    assert!(install.record(room_id).needs_reread);
    assert_eq!(persisted_reads(&session).await.body_rows_decoded, reads);
    assert!(!install.finds(room_id, 0).await);
    drop(running);

    let mut restarted = install.start();
    install.set_policy(&[]).await;
    restarted.notify(room_id, NEWEST, &[]).await;
    install.crawl_all(&mut restarted).await;
    assert!(install.finds(room_id, 0).await);
}

/// The page task of a room that is being disabled has ended when the policy is
/// acknowledged, so it cannot write afterwards.
#[tokio::test]
async fn an_active_page_is_stopped_before_the_policy_is_acknowledged() {
    struct EndedOnDrop(Arc<AtomicBool>);
    impl Drop for EndedOnDrop {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }
    let room_id = room_id!("!policy-active:example.invalid");
    let (_server, _client, session, _index, _sdk, _cache) =
        setup_persisted_room(room_id, 20, "activecrawl").await;
    let install = Installation::new(session);
    let mut running = install.start();
    running.notify(room_id, NEWEST, &[]).await;
    let ended = Arc::new(AtomicBool::new(false));
    let guard = EndedOnDrop(ended.clone());
    running.actor.hold_active_page_for_test(async move {
        let _guard = guard;
        std::future::pending::<()>().await;
    });
    tokio::task::yield_now().await;
    running.notify(room_id, NEWEST, &[room_id]).await;
    assert!(ended.load(Ordering::SeqCst), "the active page was awaited");
    assert!(running.stopped_rows() >= 1);
    assert!(running.actor.pop_crawl_checkpoint_for_test().is_none());

    running.start_manual_crawl(room_id).await;
    assert!(running.actor.pop_crawl_checkpoint_for_test().is_none());
}

/// #2844: a history crawl that finishes while the durable live-search queue
/// still owns roots must not report `Complete (N indexed)` until those roots
/// are actually searchable. This drives the real actor loop and its timer arm.
#[tokio::test]
async fn completed_status_waits_for_deferred_live_search_queue() {
    let room_id = room_id!("!status-live:example.invalid");
    let mut live = LiveRoom::start(room_id).await;
    // A fresh crawl record, as a first crawl after history arrived live.
    live.install = Installation::new(live.install.session.clone());
    let live_event = event_id!("$live-status:example.invalid");
    live.receive(live.factory.text_msg("liveneedle").event_id(live_event))
        .await;
    live.wait("the live message is queued", async || {
        live.pending().await == 1
    })
    .await;
    assert_eq!(live.install.hits(room_id, "liveneedle").await, 0);

    let mut running = live.install.start_spawned();
    running.notify(room_id, live_event.as_str(), &[]).await;
    running
        .wait_for("waiting-for-live-search status", |actions| {
            actions.iter().any(|action| {
                matches!(
                    action,
                    AppAction::HistoryCrawlWaitingForLiveSearch { room_id: done, processed, .. }
                        if done == room_id.as_str() && *processed > 0
                )
            })
        })
        .await;
    assert!(
        !running.actions.iter().any(|action| matches!(
            action,
            AppAction::HistoryCrawlProgress { room_id: done, .. } if done == room_id.as_str()
        )),
        "a deferred completion must not claim to be indexing: {:?}",
        running.actions
    );
    assert!(
        !running.has_completed(room_id),
        "Complete must wait for the deferred live queue"
    );
    assert_eq!(live.install.hits(room_id, "liveneedle").await, 0);

    // The timer was capped at CATCH_UP_POLICY_RECHECK (60 s), not the room's
    // 24 h normal batching delay. Advancing 60 s wakes the real actor loop,
    // which sees the queue still pending and re-arms for another recheck.
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(60)).await;
    tokio::time::resume();
    tokio::task::yield_now().await;
    assert!(
        !running.has_completed(room_id),
        "the room is still pending after one capped recheck"
    );

    live.make_due().await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(60)).await;
    tokio::time::resume();
    live.wait("the deferred live message is indexed", async || {
        live.install.hits(room_id, "liveneedle").await == 1
    })
    .await;
    live.wait("the queue is settled", async || live.pending().await == 0)
        .await;
    running
        .wait_for("HistoryCrawlCompleted", |actions| {
            actions.iter().any(|action| {
                matches!(action, AppAction::HistoryCrawlCompleted { room_id: done, .. } if done == room_id.as_str())
            })
        })
        .await;
    let completed: Vec<_> = running
        .actions
        .iter()
        .filter_map(|action| match action {
            AppAction::HistoryCrawlCompleted { indexed, .. } => Some(*indexed),
            _ => None,
        })
        .collect();
    assert_eq!(
        completed,
        vec![2],
        "Complete reports exactly the searchable messages"
    );
    assert_eq!(live.install.hits(room_id, "liveneedle").await, 1);
    assert_eq!(live.install.hits(room_id, "originalneedle").await, 1);
}

/// #2844: a low-priority room that finishes its crawl with deferred roots
/// arms a 24 h wait; untagging it to normal priority must wake the real actor
/// loop within the capped 60 s recheck, not hang until the old deadline.
#[tokio::test]
async fn low_priority_to_normal_tag_change_wakes_within_the_cap() {
    let room_id = room_id!("!status-low-to-normal:example.invalid");
    let mut live = LiveRoom::start_low_priority_24h(room_id).await;
    live.install = Installation::new(live.install.session.clone());
    let live_event = event_id!("$live-low-to-normal:example.invalid");
    live.receive(
        live.factory
            .text_msg("lowtonormalneedle")
            .event_id(live_event),
    )
    .await;
    live.wait("the live message is queued", async || {
        live.pending().await == 1
    })
    .await;

    let mut running = live.install.start_spawned();
    running.notify(room_id, live_event.as_str(), &[]).await;
    running
        .wait_for("waiting-for-live-search status", |actions| {
            actions.iter().any(|action| {
                matches!(
                    action,
                    AppAction::HistoryCrawlWaitingForLiveSearch { room_id: done, .. }
                        if done == room_id.as_str()
                )
            })
        })
        .await;
    assert!(!running.has_completed(room_id));
    assert_eq!(live.install.hits(room_id, "lowtonormalneedle").await, 0);

    live.set_tags(Tags::new()).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(60)).await;
    tokio::time::resume();
    live.wait("the deferred live message is indexed", async || {
        live.install.hits(room_id, "lowtonormalneedle").await == 1
    })
    .await;
    live.wait("the queue is settled", async || live.pending().await == 0)
        .await;
    running
        .wait_for("HistoryCrawlCompleted", |actions| {
            actions.iter().any(|action| {
                matches!(
                    action,
                    AppAction::HistoryCrawlCompleted { room_id: done, .. }
                        if done == room_id.as_str()
                )
            })
        })
        .await;
}

/// Build a room whose history crawl finished while its deferred live-search
/// queue is still pending, driven through the production crawl loop.
async fn waiting_room(room_id: &'static RoomId) -> (LiveRoom, RunningActor) {
    let mut live = LiveRoom::start(room_id).await;
    live.install = Installation::new(live.install.session.clone());
    let live_event = event_id!("$live-wait:example.invalid");
    live.receive(live.factory.text_msg("waitneedle").event_id(live_event))
        .await;
    live.wait("the live message is queued", async || {
        live.pending().await == 1
    })
    .await;
    let mut running = live.install.start();
    running.notify(room_id, live_event.as_str(), &[]).await;
    live.install.crawl_all(&mut running).await;
    assert!(
        running
            .actor
            .has_pending_live_completion_for_test(room_id.as_str())
    );
    assert!(running.actor.has_live_completion_timer_for_test());
    let deadline = running
        .actor
        .live_completion_timer_deadline_for_test()
        .expect("deferred completion timer");
    assert!(
        deadline <= crate::executor::Instant::now() + Duration::from_secs(61),
        "deferred completion wait must be capped at the 60 s policy recheck"
    );
    (live, running)
}

async fn assert_no_completed(running: &mut RunningActor) {
    let mut completed = Vec::new();
    while let Ok(actions) = running.action_rx.try_recv() {
        for action in actions {
            if let AppAction::HistoryCrawlCompleted { indexed, .. } = action {
                completed.push(indexed);
            }
        }
    }
    assert!(
        completed.is_empty(),
        "stale Complete emitted: {completed:?}"
    );
}

/// #2844 non-blocking: every lifecycle cleanup drops a pending deferred
/// completion and its timer so a stale Complete cannot surface later.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pending_live_completion_is_cleared_by_disable() {
    let room_id = room_id!("!wait-disable:example.invalid");
    let (live, mut running) = waiting_room(room_id).await;
    running
        .notify(room_id, "$live-wait:example.invalid", &[room_id])
        .await;
    assert!(
        !running
            .actor
            .has_pending_live_completion_for_test(room_id.as_str())
    );
    assert!(!running.actor.has_live_completion_timer_for_test());
    live.make_due().await;
    live.wait("the queue is dropped", async || live.pending().await == 0)
        .await;
    running
        .actor
        .settle_pending_live_completions_for_test()
        .await;
    assert_no_completed(&mut running).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pending_live_completion_is_cleared_when_the_room_leaves() {
    let room_id = room_id!("!wait-leave:example.invalid");
    let (_live, mut running) = waiting_room(room_id).await;
    running
        .actor
        .handle_rooms_available_for_test(CrawlerRoomsNotification {
            room_ids: Vec::new(),
            latest_event_ids: Default::default(),
            disabled_room_ids: Default::default(),
            reopened_room_ids: Default::default(),
            indexing_held: false,
            settings: SearchCrawlerSettings::default(),
        })
        .await;
    assert!(
        !running
            .actor
            .has_pending_live_completion_for_test(room_id.as_str())
    );
    assert!(!running.actor.has_live_completion_timer_for_test());
    running
        .actor
        .settle_pending_live_completions_for_test()
        .await;
    assert_no_completed(&mut running).await;
}

async fn assert_cleanup_clears(room_id: &'static RoomId, name: &str) {
    let (live, mut running) = waiting_room(room_id).await;
    match name {
        "reread" => {
            running
                .actor
                .handle_actor_message_for_test(SearchActorMessage::LateDecryptionResolved {
                    room_id: room_id.to_string(),
                })
                .await;
        }
        "invalidate" => {
            running
                .actor
                .handle_actor_message_for_test(SearchActorMessage::InvalidateCrawlerCache)
                .await;
        }
        "manual" => {
            running.start_manual_crawl(room_id).await;
        }
        _ => unreachable!(),
    }
    assert!(
        !running
            .actor
            .has_pending_live_completion_for_test(room_id.as_str()),
        "{name} did not clear pending completion"
    );
    assert!(
        !running.actor.has_live_completion_timer_for_test(),
        "{name} left the timer armed"
    );
    drop(running);
    drop(live);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pending_live_completion_is_cleared_by_reread_invalidation_and_manual_recrawl() {
    assert_cleanup_clears(room_id!("!wait-reread:example.invalid"), "reread").await;
    assert_cleanup_clears(room_id!("!wait-invalidate:example.invalid"), "invalidate").await;
    assert_cleanup_clears(room_id!("!wait-manual:example.invalid"), "manual").await;
}

/// Pausing stops the deferred-completion wait and publishes Stopped; resuming
/// republishes the waiting state and re-arms the timer.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pausing_stops_the_deferred_completion_wait_and_resuming_rearms_it() {
    let room_id = room_id!("!wait-pause:example.invalid");
    let (_live, mut running) = waiting_room(room_id).await;
    let mut paused = notification(room_id, "$live-wait:example.invalid", &[]);
    paused.settings.speed = SearchCrawlerSpeed::Paused;
    running.actor.handle_rooms_available_for_test(paused).await;
    assert!(
        running
            .actor
            .has_pending_live_completion_for_test(room_id.as_str())
    );
    assert!(!running.actor.has_live_completion_timer_for_test());
    let mut saw_stopped = false;
    while let Ok(actions) = running.action_rx.try_recv() {
        for action in actions {
            if matches!(
                action,
                AppAction::HistoryCrawlStopped { room_id: stopped } if stopped == room_id.as_str()
            ) {
                saw_stopped = true;
            }
        }
    }
    assert!(saw_stopped, "pausing must stop the waiting room row");

    running
        .notify(room_id, "$live-wait:example.invalid", &[])
        .await;
    assert!(running.actor.has_live_completion_timer_for_test());
    let mut saw_waiting = false;
    while let Ok(actions) = running.action_rx.try_recv() {
        for action in actions {
            if matches!(
                action,
                AppAction::HistoryCrawlWaitingForLiveSearch { room_id: waiting, .. }
                    if waiting == room_id.as_str()
            ) {
                saw_waiting = true;
            }
        }
    }
    assert!(saw_waiting, "resuming must republish the waiting state");
}

/// #2844 review: active settings may be adopted by a held notification, a
/// query's content policy, or an attachments content policy before the active
/// `RoomsAvailable` arrives. A pending wait left without a timer by pause must
/// still be re-armed by that active `RoomsAvailable`, not only when the same
/// notification flips speed from paused to active.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn active_settings_adopted_before_rooms_available_rearm_pending_live_completion() {
    for (room_id, path) in [
        (
            room_id!("!wait-rearm-held:example.invalid"),
            "indexing_held",
        ),
        (room_id!("!wait-rearm-query:example.invalid"), "query"),
        (
            room_id!("!wait-rearm-attachments:example.invalid"),
            "attachments",
        ),
    ] {
        let (_live, mut running) = waiting_room(room_id).await;
        let mut paused = notification(room_id, "$live-wait:example.invalid", &[]);
        paused.settings.speed = SearchCrawlerSpeed::Paused;
        running.actor.handle_rooms_available_for_test(paused).await;
        assert!(
            running
                .actor
                .has_pending_live_completion_for_test(room_id.as_str())
        );
        assert!(!running.actor.has_live_completion_timer_for_test());
        while running.action_rx.try_recv().is_ok() {}

        match path {
            "indexing_held" => {
                let mut held = notification(room_id, "$live-wait:example.invalid", &[]);
                held.indexing_held = true;
                running.actor.handle_rooms_available_for_test(held).await;
            }
            "query" => {
                running
                    .actor
                    .handle_actor_message_for_test(SearchActorMessage::Query {
                        request_id: RequestId {
                            connection_id: RuntimeConnectionId(1),
                            sequence: 1,
                        },
                        query: String::new(),
                        scope: koushi_protocol::command::SearchScope::AllRooms,
                        room_filter: koushi_search::SearchRoomFilter::AllRooms,
                        content_policy: Some(SearchCrawlerSettings::default()),
                        enqueued_at: std::time::Instant::now(),
                    })
                    .await;
            }
            "attachments" => {
                running
                    .actor
                    .handle_actor_message_for_test(SearchActorMessage::Attachments {
                        request_id: RequestId {
                            connection_id: RuntimeConnectionId(1),
                            sequence: 1,
                        },
                        scope: koushi_state::AttachmentScope::Account,
                        filter: koushi_state::AttachmentFilter::default(),
                        sort: koushi_state::AttachmentSort::default(),
                        content_policy: Some(SearchCrawlerSettings::default()),
                    })
                    .await;
            }
            _ => unreachable!(),
        }
        assert!(
            running
                .actor
                .has_pending_live_completion_for_test(room_id.as_str()),
            "{path} must leave the pending completion in place"
        );
        assert!(
            !running.actor.has_live_completion_timer_for_test(),
            "{path} alone must not arm the timer"
        );

        running
            .notify(room_id, "$live-wait:example.invalid", &[])
            .await;
        assert!(
            running
                .actor
                .has_pending_live_completion_for_test(room_id.as_str()),
            "{path}: the still-pending queue keeps the completion waiting"
        );
        assert!(
            running.actor.has_live_completion_timer_for_test(),
            "{path}: active RoomsAvailable must re-arm the pending timer"
        );
        let mut saw_waiting = false;
        while let Ok(actions) = running.action_rx.try_recv() {
            for action in actions {
                if matches!(
                    action,
                    AppAction::HistoryCrawlWaitingForLiveSearch { room_id: waiting, .. }
                        if waiting == room_id.as_str()
                ) {
                    saw_waiting = true;
                }
            }
        }
        assert!(
            saw_waiting,
            "{path}: re-arming must republish the waiting state"
        );
    }
}

/// A catch-up enqueue supersedes the pending completion before it can publish.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pending_live_completion_is_cleared_by_a_superseding_catch_up() {
    let room_id = room_id!("!wait-catchup:example.invalid");
    let (live, mut running) = waiting_room(room_id).await;
    // Make the room's live batching delay short, then let it elapse so the
    // catch-up enqueue happens immediately on the next room notification.
    live.make_due().await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    running
        .notify(room_id, "$newer-wait:example.invalid", &[])
        .await;
    assert!(
        !running
            .actor
            .has_pending_live_completion_for_test(room_id.as_str())
    );
    assert!(!running.actor.has_live_completion_timer_for_test());
    running
        .actor
        .settle_pending_live_completions_for_test()
        .await;
    assert_no_completed(&mut running).await;
}
