//! Retry waits after failed catch-up attempts (#2724 part 5).
//!
//! Both catch-up enqueue paths — the room-list notification and the due timer —
//! go through `catch_up_checkpoint`, which now waits per room after a failure.
//! These tests drive the real actor methods with a fake clock and synthetic
//! rooms, so no wall-clock sleep decides an outcome.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use super::*;
use koushi_diagnostics::{HistoryMetric, HistoryOrigin, history_metric_value};
use koushi_state::{SearchCrawlerFailureKind, SessionAuthenticationMethod, SessionInfo};
use matrix_sdk::test_utils::mocks::MatrixMockServer;

const ROOM: &str = "!catchup-retry:example.invalid";
const OTHER_ROOM: &str = "!catchup-retry-other:example.invalid";

struct FakeClock {
    now_ms: AtomicU64,
}

impl FakeClock {
    fn new(now_ms: u64) -> Arc<Self> {
        Arc::new(Self {
            now_ms: AtomicU64::new(now_ms),
        })
    }

    fn now_ms(&self) -> u64 {
        self.now_ms.load(Ordering::SeqCst)
    }

    fn advance(&self, delta: Duration) {
        let delta_ms = delta.as_millis().min(u128::from(u64::MAX)) as u64;
        let now = self.now_ms();
        self.now_ms
            .store(now.saturating_add(delta_ms), Ordering::SeqCst);
    }
}

fn install_clock(actor: &mut SearchActor) -> Arc<FakeClock> {
    let clock = FakeClock::new(1_000_000);
    let source = clock.clone();
    actor.epoch_ms = Arc::new(move || source.now_ms());
    clock
}

fn active_settings() -> SearchCrawlerSettings {
    SearchCrawlerSettings {
        speed: SearchCrawlerSpeed::Standard,
        include_media_captions: true,
        include_filenames: true,
    }
}

async fn actor_fixture() -> (SearchActor, mpsc::Receiver<Vec<AppAction>>) {
    let server = MatrixMockServer::new().await;
    let client = server.client_builder().build().await;
    let session = MatrixClientSession::from_client_for_testing(
        client.clone(),
        SessionInfo {
            homeserver: server.server().uri(),
            user_id: client.user_id().expect("mock user id").to_string(),
            device_id: client.device_id().expect("mock device id").to_string(),
            authentication_method: SessionAuthenticationMethod::Unknown,
        },
    );
    let (action_tx, action_rx) = mpsc::channel(64);
    let (event_tx, _) = broadcast::channel(32);
    let (_, msg_rx) = mpsc::channel(32);
    let mut actor = SearchActor::new(
        Arc::new(session),
        action_tx,
        event_tx,
        msg_rx,
        AccountWorkScheduler::default(),
    );
    actor.crawler_settings = active_settings();
    // Keep automatic pages from spawning while these tests drive scheduling
    // directly; enqueue state is what they observe.
    actor.crawl_delay_elapsed = false;
    (actor, action_rx)
}

fn settle_room(actor: &mut SearchActor, room_id: &str, boundary: &str, latest: &str, now_ms: u64) {
    actor.available_crawl_rooms.insert(room_id.to_owned());
    actor
        .latest_event_ids
        .insert(room_id.to_owned(), latest.to_owned());
    actor.completed_rooms.insert(
        room_id.to_owned(),
        CompletedHistoryCrawl {
            latest_event_id: Some(boundary.to_owned()),
            completed_at_ms: now_ms,
            processed: 50,
            indexed: 50,
            catch_up_required: false,
        },
    );
}

fn notification(room_id: &str, latest: &str) -> CrawlerRoomsNotification {
    CrawlerRoomsNotification {
        room_ids: vec![room_id.to_owned()],
        latest_event_ids: [(room_id.to_owned(), latest.to_owned())].into(),
        disabled_room_ids: Default::default(),
        reopened_room_ids: Default::default(),
        indexing_held: false,
        settings: active_settings(),
    }
}

fn catch_up_checkpoint_for(
    actor: &SearchActor,
    room_id: &str,
    boundary: &str,
) -> HistoryCrawlCheckpoint {
    HistoryCrawlCheckpoint::catch_up(
        room_id.to_owned(),
        actor.crawler_settings.clone(),
        actor.crawl_settings_generation,
        boundary.to_owned(),
        50,
        50,
    )
}

async fn fail_catch_up(
    actor: &mut SearchActor,
    room_id: &str,
    boundary: &str,
    kind: SearchCrawlerFailureKind,
) {
    let checkpoint = catch_up_checkpoint_for(actor, room_id, boundary);
    actor
        .handle_history_crawl_page_result(HistoryCrawlPageResult::Failed { checkpoint, kind })
        .await;
    assert!(
        actor.catch_up_timer.is_some(),
        "a failed catch-up must arm its retry timer without another notification"
    );
}

#[test]
fn catch_up_retry_delay_doubles_and_is_bounded() {
    assert_eq!(catch_up_retry_delay(1), CATCH_UP_RETRY_BASE_DELAY);
    assert_eq!(catch_up_retry_delay(2), CATCH_UP_RETRY_BASE_DELAY * 2);
    assert_eq!(catch_up_retry_delay(0), CATCH_UP_RETRY_BASE_DELAY);
    assert_eq!(catch_up_retry_delay(u32::MAX), CATCH_UP_RETRY_MAX_DELAY);
}

#[tokio::test]
async fn catch_up_failure_waits_on_both_enqueue_paths_and_success_clears_it() {
    let _guard = koushi_diagnostics::test_support::lock_async().await;
    let (mut actor, _action_rx) = actor_fixture().await;
    let clock = install_clock(&mut actor);
    let settings = active_settings();
    settle_room(&mut actor, ROOM, "$old-boundary", "$new", clock.now_ms());

    // Before any failure the overdue room catches up immediately.
    assert!(
        actor.catch_up_checkpoint(ROOM, &settings).is_some(),
        "an overdue room catches up before a failure"
    );

    let failures_before =
        history_metric_value(HistoryOrigin::Crawler, HistoryMetric::CrawlerFailureSdk);
    let suppressed_before = history_metric_value(
        HistoryOrigin::Crawler,
        HistoryMetric::CrawlerRetriesSuppressed,
    );
    fail_catch_up(
        &mut actor,
        ROOM,
        "$old-boundary",
        SearchCrawlerFailureKind::Sdk,
    )
    .await;
    assert!(
        history_metric_value(HistoryOrigin::Crawler, HistoryMetric::CrawlerFailureSdk)
            > failures_before
    );
    assert_eq!(
        actor
            .catch_up_backoff
            .get(ROOM)
            .map(|backoff| backoff.failures),
        Some(1)
    );

    // Path 1: identical room notification while the wait is active.
    actor
        .handle_rooms_available(notification(ROOM, "$new"))
        .await;
    assert!(
        !actor.queued_crawl_rooms.contains(ROOM),
        "a room update must not bypass the failed catch-up wait"
    );
    let suppressed_after_notification = history_metric_value(
        HistoryOrigin::Crawler,
        HistoryMetric::CrawlerRetriesSuppressed,
    );
    assert!(suppressed_after_notification > suppressed_before);

    // Path 2: due-timer tick while the wait is active.
    actor.queue_due_catch_up().await;
    assert!(
        !actor.queued_crawl_rooms.contains(ROOM),
        "a due timer tick must not bypass the failed catch-up wait"
    );
    assert!(
        history_metric_value(
            HistoryOrigin::Crawler,
            HistoryMetric::CrawlerRetriesSuppressed
        ) > suppressed_after_notification
    );

    // One millisecond before the wait expires is still suppressed.
    clock.advance(CATCH_UP_RETRY_BASE_DELAY - Duration::from_millis(1));
    actor
        .handle_rooms_available(notification(ROOM, "$new"))
        .await;
    assert!(!actor.queued_crawl_rooms.contains(ROOM));

    // At the deadline the room catches up again.
    clock.advance(Duration::from_millis(1));
    actor
        .handle_rooms_available(notification(ROOM, "$new"))
        .await;
    assert!(
        actor.queued_crawl_rooms.contains(ROOM),
        "the room catches up once the failed-attempt wait expires"
    );

    // A committed catch-up clears the wait.
    let mut checkpoint = actor
        .pop_crawl_checkpoint_for_test()
        .expect("queued catch-up checkpoint");
    checkpoint.latest_event_id_at_start = Some("$new".to_owned());
    actor
        .handle_crawl_result_for_test(HistoryCrawlPageResult::Success {
            checkpoint,
            messages: Vec::new(),
            completed: true,
            work_permit: None,
        })
        .await;
    assert!(
        !actor.catch_up_backoff.contains_key(ROOM),
        "a successful catch-up clears the retry wait"
    );

    // A later event catches up immediately, proving the wait was reset.
    actor
        .handle_rooms_available(notification(ROOM, "$newer"))
        .await;
    assert!(
        actor.queued_crawl_rooms.contains(ROOM),
        "after a success the next catch-up does not inherit the old wait"
    );
}

#[tokio::test]
async fn failed_catch_up_wait_is_per_room() {
    let (mut actor, _action_rx) = actor_fixture().await;
    let clock = install_clock(&mut actor);
    let settings = active_settings();
    settle_room(&mut actor, ROOM, "$old-a", "$new-a", clock.now_ms());
    settle_room(&mut actor, OTHER_ROOM, "$old-b", "$new-b", clock.now_ms());

    fail_catch_up(&mut actor, ROOM, "$old-a", SearchCrawlerFailureKind::Sdk).await;

    // Both rooms are notified with new events; only the failed room waits.
    actor
        .handle_rooms_available(CrawlerRoomsNotification {
            room_ids: vec![ROOM.to_owned(), OTHER_ROOM.to_owned()],
            latest_event_ids: [
                (ROOM.to_owned(), "$new-a".to_owned()),
                (OTHER_ROOM.to_owned(), "$new-b".to_owned()),
            ]
            .into(),
            disabled_room_ids: Default::default(),
            reopened_room_ids: Default::default(),
            indexing_held: false,
            settings,
        })
        .await;
    assert!(!actor.queued_crawl_rooms.contains(ROOM));
    assert!(
        actor.queued_crawl_rooms.contains(OTHER_ROOM),
        "another room must not be starved by one room's failed-attempt wait"
    );
}

#[tokio::test]
async fn partial_catch_up_success_keeps_the_room_open_and_rearms_after_a_new_failure() {
    let (mut actor, _action_rx) = actor_fixture().await;
    let clock = install_clock(&mut actor);
    settle_room(&mut actor, ROOM, "$old-boundary", "$new", clock.now_ms());

    fail_catch_up(
        &mut actor,
        ROOM,
        "$old-boundary",
        SearchCrawlerFailureKind::Sdk,
    )
    .await;
    assert_eq!(
        actor
            .catch_up_backoff
            .get(ROOM)
            .map(|backoff| backoff.failures),
        Some(1)
    );
    clock.advance(CATCH_UP_RETRY_BASE_DELAY);
    actor
        .handle_rooms_available(notification(ROOM, "$new"))
        .await;
    assert!(actor.queued_crawl_rooms.contains(ROOM));

    // A successful partial page keeps the same failing cycle open.
    let mut checkpoint = actor
        .pop_crawl_checkpoint_for_test()
        .expect("queued catch-up checkpoint");
    checkpoint.latest_event_id_at_start = Some("$new".to_owned());
    actor
        .handle_crawl_result_for_test(HistoryCrawlPageResult::Success {
            checkpoint,
            messages: Vec::new(),
            completed: false,
            work_permit: None,
        })
        .await;
    assert_eq!(
        actor
            .catch_up_backoff
            .get(ROOM)
            .map(|backoff| backoff.failures),
        Some(1),
        "partial progress alone does not reset the failed-attempt wait"
    );
    assert!(
        actor.queued_crawl_rooms.contains(ROOM),
        "the continuation stays queued"
    );
    assert_eq!(
        actor
            .completed_rooms
            .get(ROOM)
            .and_then(|completed| completed.latest_event_id.as_deref()),
        Some("$old-boundary"),
        "a partial page must not report completion"
    );

    // The continuation fails: the wait doubles instead of restarting at base.
    let _continuation = actor
        .pop_crawl_checkpoint_for_test()
        .expect("queued continuation");
    fail_catch_up(
        &mut actor,
        ROOM,
        "$old-boundary",
        SearchCrawlerFailureKind::IndexUnavailable,
    )
    .await;
    assert_eq!(
        actor
            .catch_up_backoff
            .get(ROOM)
            .map(|backoff| backoff.failures),
        Some(2),
        "a partial success followed by a failure doubles the wait"
    );
    actor.queue_due_catch_up().await;
    assert!(
        !actor.queued_crawl_rooms.contains(ROOM),
        "the timer path also waits after the new failure"
    );
    clock.advance(CATCH_UP_RETRY_BASE_DELAY);
    actor.queue_due_catch_up().await;
    assert!(
        !actor.queued_crawl_rooms.contains(ROOM),
        "one base delay is not enough after two failures"
    );

    // A second partial-success-then-failure cycle doubles the wait again.
    clock.advance(CATCH_UP_RETRY_BASE_DELAY);
    actor.queue_due_catch_up().await;
    assert!(actor.queued_crawl_rooms.contains(ROOM));
    let mut checkpoint = actor
        .pop_crawl_checkpoint_for_test()
        .expect("recovered catch-up checkpoint");
    checkpoint.latest_event_id_at_start = Some("$new".to_owned());
    actor
        .handle_crawl_result_for_test(HistoryCrawlPageResult::Success {
            checkpoint,
            messages: Vec::new(),
            completed: false,
            work_permit: None,
        })
        .await;
    assert_eq!(
        actor
            .catch_up_backoff
            .get(ROOM)
            .map(|backoff| backoff.failures),
        Some(2),
        "a second partial success still keeps the wait"
    );
    let _continuation = actor
        .pop_crawl_checkpoint_for_test()
        .expect("queued second continuation");
    fail_catch_up(
        &mut actor,
        ROOM,
        "$old-boundary",
        SearchCrawlerFailureKind::IndexUnavailable,
    )
    .await;
    assert_eq!(
        actor
            .catch_up_backoff
            .get(ROOM)
            .map(|backoff| backoff.failures),
        Some(3),
        "repeated partial-success/failure cycles keep doubling"
    );
    clock.advance(CATCH_UP_RETRY_BASE_DELAY);
    actor.queue_due_catch_up().await;
    assert!(
        !actor.queued_crawl_rooms.contains(ROOM),
        "the doubled wait still applies"
    );

    // Full completion clears the wait.
    clock.advance(CATCH_UP_RETRY_BASE_DELAY * 3);
    actor.queue_due_catch_up().await;
    assert!(actor.queued_crawl_rooms.contains(ROOM));
    let mut checkpoint = actor
        .pop_crawl_checkpoint_for_test()
        .expect("recovered catch-up checkpoint");
    checkpoint.latest_event_id_at_start = Some("$new".to_owned());
    actor
        .handle_crawl_result_for_test(HistoryCrawlPageResult::Success {
            checkpoint,
            messages: Vec::new(),
            completed: true,
            work_permit: None,
        })
        .await;
    assert!(!actor.catch_up_backoff.contains_key(ROOM));
    assert_eq!(
        actor
            .completed_rooms
            .get(ROOM)
            .and_then(|completed| completed.latest_event_id.as_deref()),
        Some("$new"),
        "recovery completes the room at the new boundary"
    );
}

#[tokio::test]
async fn catch_up_failure_backoff_doubles_to_the_cap() {
    let (mut actor, _action_rx) = actor_fixture().await;
    let clock = install_clock(&mut actor);
    settle_room(&mut actor, ROOM, "$old-boundary", "$new", clock.now_ms());

    let expected_secs = [30, 60, 120, 240, 480, 900, 900];
    for (index, expected_secs) in expected_secs.into_iter().enumerate() {
        let now = clock.now_ms();
        fail_catch_up(
            &mut actor,
            ROOM,
            "$old-boundary",
            SearchCrawlerFailureKind::Sdk,
        )
        .await;
        let backoff = actor
            .catch_up_backoff
            .get(ROOM)
            .expect("backoff entry after failure");
        assert_eq!(backoff.failures, index as u32 + 1);
        assert_eq!(
            backoff.retry_at_ms,
            now + expected_secs * 1000,
            "failure {} wait",
            index + 1
        );
    }
}

#[tokio::test]
async fn busy_room_notifications_do_not_reset_the_retry_deadline() {
    let (mut actor, _action_rx) = actor_fixture().await;
    let clock = install_clock(&mut actor);
    settle_room(&mut actor, ROOM, "$old-boundary", "$new", clock.now_ms());

    fail_catch_up(
        &mut actor,
        ROOM,
        "$old-boundary",
        SearchCrawlerFailureKind::Sdk,
    )
    .await;
    let before = *actor
        .catch_up_backoff
        .get(ROOM)
        .expect("backoff entry after failure");
    clock.advance(Duration::from_secs(5));

    actor
        .handle_rooms_available(notification(ROOM, "$newer"))
        .await;
    assert!(!actor.queued_crawl_rooms.contains(ROOM));
    assert_eq!(
        actor.catch_up_backoff.get(ROOM),
        Some(&before),
        "a busy-room notification must not move the retry deadline"
    );

    actor.queue_due_catch_up().await;
    assert!(!actor.queued_crawl_rooms.contains(ROOM));
    assert_eq!(
        actor.catch_up_backoff.get(ROOM),
        Some(&before),
        "a due-timer tick must not move the retry deadline either"
    );
}

async fn actor_with_failed_catch_up() -> SearchActor {
    let (mut actor, _action_rx) = actor_fixture().await;
    let clock = install_clock(&mut actor);
    settle_room(&mut actor, ROOM, "$old-boundary", "$new", clock.now_ms());
    fail_catch_up(
        &mut actor,
        ROOM,
        "$old-boundary",
        SearchCrawlerFailureKind::Sdk,
    )
    .await;
    assert!(actor.catch_up_backoff.contains_key(ROOM));
    actor
}

#[tokio::test]
async fn failed_catch_up_wait_is_pruned_on_departure() {
    let mut actor = actor_with_failed_catch_up().await;
    actor
        .handle_rooms_available(CrawlerRoomsNotification {
            room_ids: Vec::new(),
            latest_event_ids: Default::default(),
            disabled_room_ids: Default::default(),
            reopened_room_ids: Default::default(),
            indexing_held: false,
            settings: active_settings(),
        })
        .await;
    assert!(!actor.catch_up_backoff.contains_key(ROOM));
}

#[tokio::test]
async fn failed_catch_up_wait_is_pruned_on_policy_disable() {
    let mut actor = actor_with_failed_catch_up().await;
    actor
        .handle_rooms_available(CrawlerRoomsNotification {
            room_ids: vec![ROOM.to_owned()],
            latest_event_ids: [(ROOM.to_owned(), "$new".to_owned())].into(),
            disabled_room_ids: [ROOM.to_owned()].into(),
            reopened_room_ids: Default::default(),
            indexing_held: false,
            settings: active_settings(),
        })
        .await;
    assert!(!actor.catch_up_backoff.contains_key(ROOM));
}

#[tokio::test]
async fn failed_catch_up_wait_is_pruned_on_reread() {
    let mut actor = actor_with_failed_catch_up().await;
    actor.note_reread_needed(ROOM);
    assert!(!actor.catch_up_backoff.contains_key(ROOM));
}

#[tokio::test]
async fn failed_catch_up_wait_is_pruned_on_pause() {
    let mut actor = actor_with_failed_catch_up().await;
    let mut paused = notification(ROOM, "$new");
    paused.settings.speed = SearchCrawlerSpeed::Paused;
    actor.handle_rooms_available(paused).await;
    assert!(!actor.catch_up_backoff.contains_key(ROOM));
    assert!(actor.catch_up_timer.is_none());
}

#[tokio::test]
async fn catch_up_failure_kinds_are_counted_without_identifiers() {
    let _guard = koushi_diagnostics::test_support::lock_async().await;
    let (mut actor, _action_rx) = actor_fixture().await;
    let clock = install_clock(&mut actor);
    const PRIVATE_ROOM: &str = "!private-catchup-room:example.invalid";
    const PRIVATE_EVENT: &str = "$private-catchup-event:example.invalid";
    settle_room(
        &mut actor,
        PRIVATE_ROOM,
        "$old-boundary",
        PRIVATE_EVENT,
        clock.now_ms(),
    );

    let sdk_before = history_metric_value(HistoryOrigin::Crawler, HistoryMetric::CrawlerFailureSdk);
    let unavailable_before = history_metric_value(
        HistoryOrigin::Crawler,
        HistoryMetric::CrawlerFailureIndexUnavailable,
    );
    fail_catch_up(
        &mut actor,
        PRIVATE_ROOM,
        "$old-boundary",
        SearchCrawlerFailureKind::Sdk,
    )
    .await;
    fail_catch_up(
        &mut actor,
        PRIVATE_ROOM,
        "$old-boundary",
        SearchCrawlerFailureKind::IndexUnavailable,
    )
    .await;

    assert!(
        history_metric_value(HistoryOrigin::Crawler, HistoryMetric::CrawlerFailureSdk) > sdk_before
    );
    assert!(
        history_metric_value(
            HistoryOrigin::Crawler,
            HistoryMetric::CrawlerFailureIndexUnavailable
        ) > unavailable_before
    );

    let summary = koushi_diagnostics::snapshot()
        .records
        .into_iter()
        .filter(|record| record.event.source == "core.history_origin")
        .map(|record| koushi_diagnostics::format_event(&record.event))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(summary.contains("crawler_failure_sdk="));
    assert!(summary.contains("crawler_failure_index_unavailable="));
    assert!(!summary.contains("crawler_failure_room_not_found"));
    assert!(!summary.contains("crawler_failure_decryption"));
    for forbidden in [
        PRIVATE_ROOM,
        PRIVATE_EVENT,
        "private",
        "example.invalid",
        "!",
        "$",
    ] {
        assert!(
            !summary.contains(forbidden),
            "{forbidden} leaked into failure diagnostics: {summary}"
        );
    }
}
