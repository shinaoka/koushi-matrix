use std::time::Duration;

use tokio::sync::{mpsc, oneshot};
use tokio::time::Instant;

use super::{AccountWorkClass, AccountWorkKind, AccountWorkScheduler, RoomRepairWaitOutcome};
use koushi_state::SearchCrawlerSpeed;

const TEST_TIMEOUT: Duration = Duration::from_secs(1);

/// The published QA in-flight bound must stay tied to the admission policy it
/// models (#1171): media prefetch shares the cross-account background budget,
/// so its effective network concurrency is the shared slot, not the avatar
/// downloader's own per-account ceiling. An in-flight QA expectation sized from
/// this hook must never exceed it.
// Compile-time half of the guard: the published bound must never be zero, or a
// lane deriving an in-flight expectation from it would wait for nothing.
const _: () = assert!(super::MEDIA_PREFETCH_INFLIGHT_LIMIT >= 1);

#[test]
fn media_prefetch_inflight_limit_matches_shared_admission_policy() {
    assert!(
        AccountWorkKind::MediaPrefetch.uses_shared_background_budget(),
        "media prefetch must keep sharing the cross-account budget the QA bound models"
    );
    assert_eq!(
        super::MEDIA_PREFETCH_INFLIGHT_LIMIT,
        super::SHARED_WORK_CONCURRENCY
            .min(AccountWorkKind::MediaPrefetch.policy().max_concurrency as usize)
    );
}

#[test]
fn policy_bands_are_ordered_from_interactive_to_maintenance() {
    let ordered = [
        AccountWorkKind::MessageSend,
        AccountWorkKind::UserRoomOperation,
        AccountWorkKind::VisibleGapRepair,
        AccountWorkKind::ExplicitPagination,
        AccountWorkKind::OffscreenGapRepair,
        AccountWorkKind::MediaPrefetch,
        AccountWorkKind::SearchCrawl,
        AccountWorkKind::Maintenance,
    ];
    for pair in ordered.windows(2) {
        assert!(
            pair[0].policy().priority < pair[1].policy().priority,
            "{} must outrank {}",
            pair[0].token(),
            pair[1].token()
        );
    }
    // Interactive work never queues, so it is never preempted.
    assert!(!AccountWorkKind::MessageSend.policy().preemptible);
    assert!(!AccountWorkKind::UserRoomOperation.policy().preemptible);
    assert!(AccountWorkKind::MessageSend.is_interactive());
    assert!(AccountWorkKind::UserRoomOperation.is_interactive());
    // Foreground work is user-visible; background work waits for an
    // interactive enqueue instead of re-contending.
    for kind in [
        AccountWorkKind::VisibleGapRepair,
        AccountWorkKind::ExplicitPagination,
    ] {
        assert_eq!(kind.policy().class, AccountWorkClass::Foreground);
    }
    for kind in [
        AccountWorkKind::OffscreenGapRepair,
        AccountWorkKind::MediaPrefetch,
        AccountWorkKind::SearchCrawl,
        AccountWorkKind::Maintenance,
    ] {
        assert_eq!(kind.policy().class, AccountWorkClass::Background);
    }
    // Every scheduled kind yields and reports a bounded batch.
    for kind in [
        AccountWorkKind::VisibleGapRepair,
        AccountWorkKind::ExplicitPagination,
        AccountWorkKind::OffscreenGapRepair,
        AccountWorkKind::SearchCrawl,
        AccountWorkKind::Maintenance,
    ] {
        assert!(kind.policy().preemptible, "{} must yield", kind.token());
        assert!(
            kind.policy().batch_limit > 0,
            "{} needs a batch bound",
            kind.token()
        );
        assert_eq!(kind.policy().max_concurrency, 1);
    }
    assert!(!AccountWorkKind::MediaPrefetch.policy().preemptible);
    assert_eq!(AccountWorkKind::MediaPrefetch.policy().batch_limit, 1);
}

#[tokio::test]
async fn better_priority_waiter_is_admitted_before_a_queued_background_waiter() {
    let scheduler = AccountWorkScheduler::default();
    let initial = scheduler.acquire(AccountWorkKind::SearchCrawl).await;
    let (tx, mut rx) = mpsc::unbounded_channel();

    let crawl = {
        let scheduler = scheduler.clone();
        let tx = tx.clone();
        tokio::spawn(async move {
            let _permit = scheduler.acquire(AccountWorkKind::SearchCrawl).await;
            tx.send("crawl").expect("receiver alive");
        })
    };
    tokio::task::yield_now().await;

    let pagination = {
        let scheduler = scheduler.clone();
        let tx = tx.clone();
        tokio::spawn(async move {
            let _permit = scheduler.acquire(AccountWorkKind::ExplicitPagination).await;
            tx.send("pagination").expect("receiver alive");
        })
    };
    tokio::task::yield_now().await;

    drop(initial);

    let first = tokio::time::timeout(TEST_TIMEOUT, rx.recv())
        .await
        .expect("a waiter must be admitted")
        .expect("sender alive");
    assert_eq!(first, "pagination");
    pagination.await.expect("pagination task finished");

    let second = tokio::time::timeout(TEST_TIMEOUT, rx.recv())
        .await
        .expect("the background waiter must follow")
        .expect("sender alive");
    assert_eq!(second, "crawl");
    crawl.await.expect("crawl task finished");
}

#[tokio::test]
async fn equal_priority_waiters_are_admitted_first_in_first_out() {
    let scheduler = AccountWorkScheduler::default();
    let initial = scheduler.acquire(AccountWorkKind::SearchCrawl).await;
    let (tx, mut rx) = mpsc::unbounded_channel();

    for label in ["first", "second"] {
        let scheduler = scheduler.clone();
        let tx = tx.clone();
        tokio::spawn(async move {
            let _permit = scheduler.acquire(AccountWorkKind::SearchCrawl).await;
            tx.send(label).expect("receiver alive");
        });
        tokio::task::yield_now().await;
    }

    drop(initial);
    for expected in ["first", "second"] {
        let observed = tokio::time::timeout(TEST_TIMEOUT, rx.recv())
            .await
            .expect("waiter must be admitted")
            .expect("sender alive");
        assert_eq!(observed, expected);
    }
}

#[tokio::test]
async fn better_priority_waiter_asks_active_background_work_to_yield() {
    let scheduler = AccountWorkScheduler::default();
    let crawl = scheduler.acquire(AccountWorkKind::SearchCrawl).await;

    let pagination = {
        let scheduler = scheduler.clone();
        tokio::spawn(async move {
            let _permit = scheduler.acquire(AccountWorkKind::ExplicitPagination).await;
        })
    };
    tokio::task::yield_now().await;

    tokio::time::timeout(TEST_TIMEOUT, crawl.cancelled())
        .await
        .expect("active crawl must be asked to yield");

    drop(crawl);
    tokio::time::timeout(TEST_TIMEOUT, pagination)
        .await
        .expect("pagination must run once the crawl yields")
        .expect("pagination task finished");
}

#[tokio::test]
async fn interactive_work_never_queues_and_preempts_active_background_work() {
    let scheduler = AccountWorkScheduler::default();
    let crawl = scheduler.acquire(AccountWorkKind::SearchCrawl).await;

    // The guard is taken without waiting even though the slot is busy.
    let send = tokio::time::timeout(
        TEST_TIMEOUT,
        std::future::ready(scheduler.begin_interactive(AccountWorkKind::MessageSend)),
    )
    .await
    .expect("interactive work must not queue");

    tokio::time::timeout(TEST_TIMEOUT, crawl.cancelled())
        .await
        .expect("interactive work must preempt active background work");
    assert_eq!(
        scheduler.active_kinds(),
        vec![AccountWorkKind::SearchCrawl],
        "the interactive guard must not consume the history slot"
    );

    // While the send is enqueuing, a yielding crawl must not re-enter.
    drop(crawl);
    let (tx, mut rx) = mpsc::unbounded_channel();
    let requeued = {
        let scheduler = scheduler.clone();
        tokio::spawn(async move {
            let _permit = scheduler.acquire(AccountWorkKind::SearchCrawl).await;
            tx.send(()).expect("receiver alive");
        })
    };
    tokio::task::yield_now().await;
    assert!(
        tokio::time::timeout(Duration::from_millis(50), rx.recv())
            .await
            .is_err(),
        "background work must wait for the interactive guard"
    );

    drop(send);
    tokio::time::timeout(TEST_TIMEOUT, rx.recv())
        .await
        .expect("background work must resume after the interactive guard")
        .expect("sender alive");
    requeued.await.expect("requeued crawl finished");
}

#[tokio::test]
async fn interactive_work_does_not_block_foreground_pagination() {
    let scheduler = AccountWorkScheduler::default();
    // A send outranks pagination numerically, but pagination is foreground:
    // it must still be admitted while an interactive enqueue is in flight.
    let _send = scheduler.begin_interactive(AccountWorkKind::MessageSend);
    let permit = tokio::time::timeout(
        TEST_TIMEOUT,
        scheduler.acquire(AccountWorkKind::ExplicitPagination),
    )
    .await;
    assert!(
        permit.is_ok(),
        "pagination must not be deferred behind an interactive enqueue"
    );
}

#[tokio::test]
async fn a_dropped_waiter_does_not_starve_background_work() {
    let scheduler = AccountWorkScheduler::default();
    let initial = scheduler.acquire(AccountWorkKind::ExplicitPagination).await;

    let abandoned = {
        let scheduler = scheduler.clone();
        tokio::spawn(async move {
            let _permit = scheduler.acquire(AccountWorkKind::ExplicitPagination).await;
        })
    };
    tokio::task::yield_now().await;
    abandoned.abort();
    let _ = abandoned.await;

    let (tx, mut rx) = mpsc::unbounded_channel();
    let crawl = {
        let scheduler = scheduler.clone();
        tokio::spawn(async move {
            let _permit = scheduler.acquire(AccountWorkKind::SearchCrawl).await;
            tx.send(()).expect("receiver alive");
        })
    };
    tokio::task::yield_now().await;
    drop(initial);

    tokio::time::timeout(TEST_TIMEOUT, rx.recv())
        .await
        .expect("crawl must be admitted after the abandoned waiter left");
    crawl.await.expect("crawl task finished");
}

#[tokio::test]
async fn a_panicking_holder_releases_its_slot() {
    let scheduler = AccountWorkScheduler::default();
    let panicked = {
        let scheduler = scheduler.clone();
        tokio::spawn(async move {
            let _permit = scheduler.acquire(AccountWorkKind::SearchCrawl).await;
            panic!("synthetic holder panic");
        })
    };
    assert!(panicked.await.is_err(), "the holder must have panicked");

    let permit = tokio::time::timeout(
        TEST_TIMEOUT,
        scheduler.acquire(AccountWorkKind::SearchCrawl),
    )
    .await
    .expect("a panicking holder must not leak its slot");
    assert_eq!(scheduler.active_kinds().len(), 1);
    drop(permit);
    assert!(scheduler.active_kinds().is_empty());
}

#[tokio::test]
async fn background_work_progresses_on_an_idle_account() {
    let scheduler = AccountWorkScheduler::default();
    for _ in 0..3 {
        let permit = tokio::time::timeout(
            TEST_TIMEOUT,
            scheduler.acquire(AccountWorkKind::Maintenance),
        )
        .await
        .expect("idle accounts must admit maintenance work");
        assert_eq!(
            AccountWorkKind::Maintenance.policy().batch_limit,
            32,
            "maintenance batches stay bounded"
        );
        drop(permit);
    }
    assert!(scheduler.active_kinds().is_empty());
}

#[tokio::test(start_paused = true)]
async fn search_crawler_speed_sets_one_rate_limit_for_search_and_media_work() {
    let scheduler = AccountWorkScheduler::default();
    scheduler.set_search_crawler_speed(SearchCrawlerSpeed::Slow);
    drop(scheduler.acquire(AccountWorkKind::SearchCrawl).await);

    let media = scheduler.for_account("second");
    let (entered_tx, mut entered_rx) = mpsc::unbounded_channel();
    let media_task = tokio::spawn(async move {
        let _permit = media.acquire(AccountWorkKind::MediaPrefetch).await;
        entered_tx.send(()).expect("receiver alive");
    });
    tokio::task::yield_now().await;
    assert!(entered_rx.try_recv().is_err());

    tokio::time::advance(Duration::from_millis(499)).await;
    tokio::task::yield_now().await;
    assert!(entered_rx.try_recv().is_err());

    tokio::time::advance(Duration::from_millis(1)).await;
    tokio::time::timeout(TEST_TIMEOUT, entered_rx.recv())
        .await
        .expect("slow budget admits the next account after its interval")
        .expect("sender alive");
    media_task.await.expect("media task finished");
}

#[tokio::test(start_paused = true)]
async fn search_crawler_speed_does_not_gate_other_background_work() {
    let scheduler = AccountWorkScheduler::default();
    scheduler.set_search_crawler_speed(SearchCrawlerSpeed::Slow);
    drop(scheduler.acquire(AccountWorkKind::SearchCrawl).await);

    for kind in [
        AccountWorkKind::OffscreenGapRepair,
        AccountWorkKind::Maintenance,
    ] {
        let work = tokio::spawn({
            let scheduler = scheduler.clone();
            async move { scheduler.acquire(kind).await }
        });
        tokio::task::yield_now().await;
        assert!(
            work.is_finished(),
            "{kind:?} is not part of the crawler budget"
        );
        drop(work.await.expect("unbudgeted work must be admitted"));
    }

    scheduler.set_search_crawler_speed(SearchCrawlerSpeed::Paused);
    for kind in [
        AccountWorkKind::OffscreenGapRepair,
        AccountWorkKind::Maintenance,
    ] {
        let permit = scheduler.acquire(kind).await;
        drop(permit);
    }
}

#[tokio::test(start_paused = true)]
async fn automatic_crawl_pages_pause_in_proportion_to_the_last_one() {
    for (speed, pause) in [
        (SearchCrawlerSpeed::Fast, 0),
        (SearchCrawlerSpeed::Standard, 6_000),
        (SearchCrawlerSpeed::Slow, 18_000),
    ] {
        let scheduler = AccountWorkScheduler::default();
        scheduler.set_search_crawler_speed(speed);
        let page = scheduler.acquire_crawl_page(false).await;
        tokio::time::advance(Duration::from_secs(2)).await;
        drop(page);

        // The pause is shared, so more accounts do not mean more load.
        let ended = Instant::now();
        let second = scheduler.for_account("second");
        drop(second.acquire_crawl_page(false).await);
        let waited = ended.elapsed().as_millis();
        assert!(
            (pause..=pause + 5).contains(&waited),
            "{speed:?} waited {waited} ms"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn a_pausing_crawl_delays_neither_manual_pages_nor_other_work() {
    let scheduler = AccountWorkScheduler::default();
    scheduler.set_search_crawler_speed(SearchCrawlerSpeed::Slow);
    let page = scheduler.acquire_crawl_page(false).await;
    tokio::time::advance(Duration::from_secs(60)).await;
    drop(page);
    let ended = Instant::now();
    let automatic = tokio::spawn({
        let scheduler = scheduler.clone();
        async move { drop(scheduler.acquire_crawl_page(false).await) }
    });
    while scheduler.waiting_count() != 1 {
        tokio::task::yield_now().await;
    }

    drop(scheduler.acquire(AccountWorkKind::Maintenance).await);
    drop(scheduler.acquire_crawl_page(true).await);
    assert!(ended.elapsed() < Duration::from_millis(5));
    assert!(!automatic.is_finished());
    drop(scheduler.acquire(AccountWorkKind::MediaPrefetch).await);
    assert!(ended.elapsed() < Duration::from_secs(1));

    automatic.await.expect("the crawl goes on");
    // A page that hung does not stop indexing for minutes.
    let waited = ended.elapsed();
    assert!((30..31).contains(&waited.as_secs()), "waited {waited:?}");
}

#[tokio::test(start_paused = true)]
async fn queued_manual_crawl_page_keeps_priority_and_order_during_crawl_pause() {
    let scheduler = AccountWorkScheduler::default();
    scheduler.set_search_crawler_speed(SearchCrawlerSpeed::Slow);
    scheduler.set_selected_account(Some("alice"));
    let alice = scheduler.for_account("alice");
    let bob = scheduler.for_account("bob");

    // Establish an active post-page crawl pause (~18s at Slow speed).
    let automatic_page = alice.acquire_crawl_page(false).await;
    tokio::time::advance(Duration::from_secs(2)).await;
    drop(automatic_page);
    let pause_started = Instant::now();

    // Another account holds the shared slot so Alice's manual crawl page must queue.
    let bob_repair = bob.acquire(AccountWorkKind::OffscreenGapRepair).await;
    let (entered_tx, mut entered_rx) = mpsc::unbounded_channel();
    let alice_manual = tokio::spawn({
        let alice = alice.clone();
        let entered_tx = entered_tx.clone();
        async move {
            let _permit = alice.acquire_crawl_page(true).await;
            entered_tx.send("alice_manual").expect("receiver alive");
        }
    });
    wait_for_waiting_count(&scheduler, 1).await;

    // Release Bob's slot and immediately poll lower-priority Maintenance and
    // an unselected account's manual crawl before Alice's spawned task runs.
    // Neither may jump ahead of Alice's already-queued manual crawl page.
    drop(bob_repair);

    let mut maintenance = Box::pin(alice.acquire(AccountWorkKind::Maintenance));
    tokio::select! {
        biased;
        _permit = &mut maintenance => {
            panic!("lower-priority maintenance must not jump ahead of a queued manual crawl page");
        }
        () = std::future::ready(()) => {}
    }

    let mut bob_manual = Box::pin(bob.acquire_crawl_page(true));
    tokio::select! {
        biased;
        _permit = &mut bob_manual => {
            panic!("unselected-account manual crawl must not jump ahead of the selected account's queued manual crawl page");
        }
        () = std::future::ready(()) => {}
    }

    assert_eq!(
        tokio::time::timeout(TEST_TIMEOUT, entered_rx.recv())
            .await
            .expect("Alice's manual crawl page must be admitted first")
            .expect("sender alive"),
        "alice_manual"
    );
    alice_manual.await.expect("Alice manual task finished");
    assert!(
        pause_started.elapsed() < Duration::from_millis(5),
        "manual crawl page must not wait for the post-page crawl pause"
    );

    // Selected-account Maintenance outranks unselected-account SearchCrawl, and
    // Bob's manual crawl page follows without waiting for the crawl pause.
    let maintenance_permit = tokio::time::timeout(TEST_TIMEOUT, maintenance)
        .await
        .expect("selected-account maintenance must follow Alice's manual crawl");
    drop(maintenance_permit);

    let bob_permit = tokio::time::timeout(TEST_TIMEOUT, bob_manual)
        .await
        .expect("Bob's manual crawl page must follow without waiting for the crawl pause");
    drop(bob_permit);
    assert!(pause_started.elapsed() < Duration::from_millis(5));
    assert!(scheduler.active_kinds().is_empty());
    assert_eq!(scheduler.waiting_count(), 0);
}

#[tokio::test(start_paused = true)]
async fn queued_manual_crawl_page_preempts_active_lower_ranked_work_during_crawl_pause() {
    let scheduler = AccountWorkScheduler::default();
    scheduler.set_search_crawler_speed(SearchCrawlerSpeed::Slow);
    scheduler.set_selected_account(Some("alice"));
    let alice = scheduler.for_account("alice");
    let bob = scheduler.for_account("bob");

    // Establish an active post-page crawl pause (~18s at Slow speed).
    let automatic_page = alice.acquire_crawl_page(false).await;
    tokio::time::advance(Duration::from_secs(2)).await;
    drop(automatic_page);
    let pause_started = Instant::now();

    // Case 1: lower-priority Maintenance on the same account is active.
    let maintenance = alice.acquire(AccountWorkKind::Maintenance).await;
    let manual_crawl = tokio::spawn({
        let alice = alice.clone();
        async move { alice.acquire_crawl_page(true).await }
    });
    wait_for_waiting_count(&scheduler, 1).await;

    tokio::time::timeout(TEST_TIMEOUT, maintenance.cancelled())
        .await
        .expect("queued manual crawl page must preempt active maintenance during pause");

    drop(maintenance);
    let permit = tokio::time::timeout(TEST_TIMEOUT, manual_crawl)
        .await
        .expect("manual crawl page must be admitted immediately once maintenance yields")
        .expect("manual crawl task finished");
    drop(permit);
    assert!(
        pause_started.elapsed() < Duration::from_millis(5),
        "manual crawl page must not wait for the post-page crawl pause"
    );

    // Case 2: an unselected account's crawl holds the slot while the pause is still active.
    let bob_crawl = bob.acquire_crawl_page(true).await;
    let alice_manual = tokio::spawn({
        let alice = alice.clone();
        async move { alice.acquire_crawl_page(true).await }
    });
    wait_for_waiting_count(&scheduler, 1).await;

    tokio::time::timeout(TEST_TIMEOUT, bob_crawl.cancelled())
        .await
        .expect(
            "selected account's queued manual crawl must preempt unselected crawl during pause",
        );

    drop(bob_crawl);
    let permit = tokio::time::timeout(TEST_TIMEOUT, alice_manual)
        .await
        .expect("selected account's manual crawl must be admitted once Bob yields")
        .expect("Alice manual crawl task finished");
    drop(permit);
    assert!(pause_started.elapsed() < Duration::from_millis(5));
    assert!(scheduler.active_kinds().is_empty());
    assert_eq!(scheduler.waiting_count(), 0);
}

#[tokio::test]
async fn paused_speed_blocks_search_and_media_until_resumed() {
    for kind in [AccountWorkKind::SearchCrawl, AccountWorkKind::MediaPrefetch] {
        let scheduler = AccountWorkScheduler::default();
        scheduler.set_search_crawler_speed(SearchCrawlerSpeed::Paused);
        let task = tokio::spawn({
            let scheduler = scheduler.clone();
            async move { scheduler.acquire(kind).await }
        });
        tokio::task::yield_now().await;
        assert!(!task.is_finished(), "{kind:?} must wait while paused");

        scheduler.set_search_crawler_speed(SearchCrawlerSpeed::Fast);
        let permit = tokio::time::timeout(TEST_TIMEOUT, task)
            .await
            .expect("resuming the budget wakes its waiters")
            .expect("work task finished");
        drop(permit);
    }
}

#[tokio::test]
async fn paused_speed_does_not_let_queued_budget_waiters_block_maintenance() {
    let scheduler = AccountWorkScheduler::default();
    scheduler.set_search_crawler_speed(SearchCrawlerSpeed::Paused);

    // A budget waiter that queued while paused stays in the queue without
    // being admissible. It must not outrank work the budget does not gate.
    let paused_crawl = tokio::spawn({
        let scheduler = scheduler.clone();
        async move { scheduler.acquire(AccountWorkKind::SearchCrawl).await }
    });
    tokio::time::timeout(TEST_TIMEOUT, async {
        while scheduler.waiting_count() != 1 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the paused crawl must be queued");
    assert!(!paused_crawl.is_finished());

    let maintenance = tokio::time::timeout(
        TEST_TIMEOUT,
        scheduler.acquire(AccountWorkKind::Maintenance),
    )
    .await
    .expect("a waiting paused budget request must not block unrelated maintenance");
    drop(maintenance);

    paused_crawl.abort();
    let _ = paused_crawl.await;
}

#[tokio::test]
async fn shared_account_work_limits_background_load_and_prioritizes_selected_tab() {
    let scheduler = AccountWorkScheduler::default();
    scheduler.set_selected_account(Some("bob"));
    let alice = scheduler.for_account("alice");
    let bob = scheduler.for_account("bob");
    let active = bob.acquire(AccountWorkKind::OffscreenGapRepair).await;
    let (entered_tx, mut entered_rx) = mpsc::unbounded_channel();

    let (alice_release_tx, alice_release_rx) = oneshot::channel();
    let alice_task = tokio::spawn({
        let entered_tx = entered_tx.clone();
        async move {
            let _permit = alice.acquire(AccountWorkKind::SearchCrawl).await;
            entered_tx.send("alice").expect("receiver alive");
            let _ = alice_release_rx.await;
        }
    });
    tokio::time::timeout(TEST_TIMEOUT, async {
        while scheduler.waiting_count() != 1 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("Alice must queue behind Bob's active work");

    scheduler.set_selected_account(Some("alice"));
    let (bob_release_tx, bob_release_rx) = oneshot::channel();
    let bob_task = tokio::spawn({
        let entered_tx = entered_tx.clone();
        async move {
            let _permit = bob.acquire(AccountWorkKind::SearchCrawl).await;
            entered_tx.send("bob").expect("receiver alive");
            let _ = bob_release_rx.await;
        }
    });
    tokio::time::timeout(TEST_TIMEOUT, async {
        while scheduler.waiting_count() != 2 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("both account requests must share the queue");

    drop(active);
    assert_eq!(
        tokio::time::timeout(TEST_TIMEOUT, entered_rx.recv())
            .await
            .expect("selected account must be admitted")
            .expect("sender alive"),
        "alice"
    );
    tokio::task::yield_now().await;
    assert!(
        entered_rx.try_recv().is_err(),
        "only one account may run at once"
    );

    alice_release_tx.send(()).expect("Alice task alive");
    assert_eq!(
        tokio::time::timeout(TEST_TIMEOUT, entered_rx.recv())
            .await
            .expect("the other account must make progress")
            .expect("sender alive"),
        "bob"
    );
    bob_release_tx.send(()).expect("Bob task alive");
    alice_task.await.expect("Alice task finished");
    bob_task.await.expect("Bob task finished");
}

/// Let every ready task on the current-thread test runtime run its next step.
async fn settle_ready_tasks() {
    for _ in 0..16 {
        tokio::task::yield_now().await;
    }
}

async fn wait_for_waiting_count(scheduler: &AccountWorkScheduler, expected: usize) {
    tokio::time::timeout(TEST_TIMEOUT, async {
        while scheduler.waiting_count() != expected {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("expected {expected} queued requests"));
}

#[test]
fn initial_room_history_is_a_foreground_kind_with_its_own_slot_and_token() {
    let policy = AccountWorkKind::InitialRoomHistory.policy();
    assert_eq!(policy.class, AccountWorkClass::Foreground);
    assert_eq!(policy.max_concurrency, 1);
    // The initial-history request size stays the existing 100-event page.
    assert_eq!(policy.batch_limit, 100);
    assert_eq!(
        AccountWorkKind::OffscreenGapRepair.policy().batch_limit,
        64,
        "#2323 keeps the 64-event repair request limit"
    );
    assert_eq!(
        AccountWorkKind::InitialRoomHistory.token(),
        "initial_room_history"
    );
    assert!(AccountWorkKind::InitialRoomHistory.uses_foreground_slot());
    for kind in [
        AccountWorkKind::VisibleGapRepair,
        AccountWorkKind::ExplicitPagination,
        AccountWorkKind::OffscreenGapRepair,
        AccountWorkKind::MediaPrefetch,
        AccountWorkKind::SearchCrawl,
        AccountWorkKind::Maintenance,
    ] {
        assert!(!kind.uses_foreground_slot(), "{}", kind.token());
    }
}

#[test]
fn only_the_selected_room_handle_of_the_selected_account_uses_the_foreground_slot() {
    let scheduler = AccountWorkScheduler::default();
    scheduler.set_selected_account(Some("alice"));
    let alice = scheduler.for_account("alice");
    assert_eq!(
        alice.initial_room_history_kind(),
        AccountWorkKind::ExplicitPagination,
        "a resident or rebuilt room keeps ordinary admission"
    );
    let selected_room = alice.for_selected_room_initial_history();
    assert_eq!(
        selected_room.initial_room_history_kind(),
        AccountWorkKind::InitialRoomHistory
    );
    // Rechecked per round: switching accounts withdraws the foreground claim.
    scheduler.set_selected_account(Some("bob"));
    assert_eq!(
        selected_room.initial_room_history_kind(),
        AccountWorkKind::ExplicitPagination
    );
    // A handle derived for another account does not inherit the claim.
    assert_eq!(
        selected_room.for_account("bob").initial_room_history_kind(),
        AccountWorkKind::ExplicitPagination
    );
}

#[tokio::test]
async fn initial_room_history_is_admitted_while_offscreen_repair_holds_the_shared_slot() {
    let scheduler = AccountWorkScheduler::default();
    let repair = scheduler.acquire(AccountWorkKind::OffscreenGapRepair).await;
    let initial = tokio::time::timeout(
        TEST_TIMEOUT,
        scheduler.acquire(AccountWorkKind::InitialRoomHistory),
    )
    .await
    .expect("#2323: the selected room's initial history must not wait for offscreen repair");
    // The running repair is asked to stop after its current batch.
    tokio::time::timeout(TEST_TIMEOUT, repair.cancelled())
        .await
        .expect("offscreen repair must be asked to yield after its batch");
    assert_eq!(
        scheduler.active_kinds(),
        vec![
            AccountWorkKind::OffscreenGapRepair,
            AccountWorkKind::InitialRoomHistory
        ]
    );
    drop(initial);
    drop(repair);
    assert!(scheduler.active_kinds().is_empty());
    assert_eq!(scheduler.waiting_count(), 0);
}

#[tokio::test]
async fn foreground_initial_history_admits_one_load_across_accounts_and_defers_background() {
    let scheduler = AccountWorkScheduler::default();
    scheduler.set_selected_account(Some("alice"));
    let alice = scheduler.for_account("alice");
    let bob = scheduler.for_account("bob");
    let repair = bob.acquire(AccountWorkKind::OffscreenGapRepair).await;
    let alice_initial = alice.acquire(AccountWorkKind::InitialRoomHistory).await;

    let (entered_tx, mut entered_rx) = mpsc::unbounded_channel();
    let bob_initial = tokio::spawn({
        let bob = bob.clone();
        let entered_tx = entered_tx.clone();
        async move {
            let _permit = bob.acquire(AccountWorkKind::InitialRoomHistory).await;
            entered_tx.send("bob_initial").expect("receiver alive");
        }
    });
    wait_for_waiting_count(&scheduler, 1).await;
    // The current repair batch finishes; the next one must wait.
    drop(repair);
    let next_repair = tokio::spawn({
        let bob = bob.clone();
        let entered_tx = entered_tx.clone();
        async move {
            let _permit = bob.acquire(AccountWorkKind::OffscreenGapRepair).await;
            entered_tx.send("next_repair").expect("receiver alive");
        }
    });
    wait_for_waiting_count(&scheduler, 2).await;
    settle_ready_tasks().await;
    assert!(
        entered_rx.try_recv().is_err(),
        "at most one foreground load across accounts, and no offscreen batch while it runs"
    );
    assert_eq!(
        scheduler.active_kinds(),
        vec![AccountWorkKind::InitialRoomHistory]
    );

    // Message sends keep immediate admission, and ordinary foreground
    // pagination still uses the free shared slot.
    let send = scheduler.begin_interactive(AccountWorkKind::MessageSend);
    drop(send);
    let pagination = tokio::time::timeout(
        TEST_TIMEOUT,
        alice.acquire(AccountWorkKind::ExplicitPagination),
    )
    .await
    .expect("explicit pagination keeps using the shared slot");
    drop(pagination);

    // Alice's load ends: Bob's load claims the foreground slot, and the
    // repair is still deferred because foreground demand is running.
    drop(alice_initial);
    assert_eq!(
        tokio::time::timeout(TEST_TIMEOUT, entered_rx.recv())
            .await
            .expect("the second account's load must be admitted")
            .expect("sender alive"),
        "bob_initial"
    );
    bob_initial.await.expect("Bob initial task finished");
    // Bob's permit dropped with its task: background progress resumes.
    assert_eq!(
        tokio::time::timeout(TEST_TIMEOUT, entered_rx.recv())
            .await
            .expect("deferred repair must resume after foreground demand ends")
            .expect("sender alive"),
        "next_repair"
    );
    next_repair.await.expect("repair task finished");
    assert!(scheduler.active_kinds().is_empty());
    assert_eq!(scheduler.waiting_count(), 0);
}

#[tokio::test]
async fn latest_selection_claims_the_foreground_slot_after_rapid_switches() {
    // A -> B -> C on the selected account while another account's request
    // waits: the newest selected request wins, older ones still settle, and
    // every permit is released.
    let scheduler = AccountWorkScheduler::default();
    scheduler.set_selected_account(Some("alice"));
    let alice = scheduler.for_account("alice");
    let bob = scheduler.for_account("bob");
    let room_a = alice.acquire(AccountWorkKind::InitialRoomHistory).await;

    let (entered_tx, mut entered_rx) = mpsc::unbounded_channel();
    let labels = ["bob", "room_b", "room_c"];
    let mut tasks = Vec::new();
    for (label, handle) in labels.into_iter().zip([bob, alice.clone(), alice]) {
        let entered_tx = entered_tx.clone();
        tasks.push(tokio::spawn(async move {
            let _permit = handle.acquire(AccountWorkKind::InitialRoomHistory).await;
            entered_tx.send(label).expect("receiver alive");
            std::future::pending::<()>().await;
        }));
        wait_for_waiting_count(&scheduler, tasks.len()).await;
    }

    // Room A's load fails late: its permit drops without a result.
    drop(room_a);
    let mut order = Vec::new();
    for _ in 0..labels.len() {
        let label = tokio::time::timeout(TEST_TIMEOUT, entered_rx.recv())
            .await
            .expect("each waiter is eventually admitted")
            .expect("sender alive");
        settle_ready_tasks().await;
        assert!(
            entered_rx.try_recv().is_err(),
            "only one foreground load at a time"
        );
        order.push(label);
        // Teardown of the admitted load releases its permit.
        let index = labels
            .iter()
            .position(|candidate| *candidate == label)
            .expect("known label");
        tasks[index].abort();
    }
    assert_eq!(order, vec!["room_c", "room_b", "bob"]);
    for task in tasks {
        let _ = task.await;
    }
    assert!(scheduler.active_kinds().is_empty());
    assert_eq!(scheduler.waiting_count(), 0);
}

#[tokio::test]
async fn a_cancelled_foreground_waiter_releases_background_deferral() {
    // Teardown of a pending selection: its waiter is dropped, and deferred
    // background work becomes eligible again.
    let scheduler = AccountWorkScheduler::default();
    let initial = scheduler.acquire(AccountWorkKind::InitialRoomHistory).await;
    let queued = tokio::spawn({
        let scheduler = scheduler.clone();
        async move {
            let _permit = scheduler.acquire(AccountWorkKind::InitialRoomHistory).await;
        }
    });
    wait_for_waiting_count(&scheduler, 1).await;
    let (entered_tx, mut entered_rx) = mpsc::unbounded_channel();
    let repair = tokio::spawn({
        let scheduler = scheduler.clone();
        async move {
            let _permit = scheduler.acquire(AccountWorkKind::OffscreenGapRepair).await;
            entered_tx.send(()).expect("receiver alive");
        }
    });
    wait_for_waiting_count(&scheduler, 2).await;
    drop(initial);
    queued.abort();
    let _ = queued.await;
    tokio::time::timeout(TEST_TIMEOUT, entered_rx.recv())
        .await
        .expect("background repair resumes once foreground demand is withdrawn")
        .expect("sender alive");
    repair.await.expect("repair task finished");
    assert!(scheduler.active_kinds().is_empty());
    assert_eq!(scheduler.waiting_count(), 0);
}

#[tokio::test]
async fn foreground_demand_hold_defers_background_between_initial_history_rounds() {
    // Between two bounded rounds no foreground permit is held, but the demand
    // must stay registered so the next offscreen batch cannot slip in.
    let scheduler = AccountWorkScheduler::default();
    let demand = scheduler.hold_foreground_demand();
    let round = scheduler.acquire(AccountWorkKind::InitialRoomHistory).await;
    drop(round);

    let (entered_tx, mut entered_rx) = mpsc::unbounded_channel();
    let repair = tokio::spawn({
        let scheduler = scheduler.clone();
        async move {
            let _permit = scheduler.acquire(AccountWorkKind::OffscreenGapRepair).await;
            entered_tx.send(()).expect("receiver alive");
        }
    });
    wait_for_waiting_count(&scheduler, 1).await;
    settle_ready_tasks().await;
    assert!(
        entered_rx.try_recv().is_err(),
        "no offscreen batch between initial-history rounds"
    );
    // Foreground pagination of the shared slot is not deferred by the hold.
    let pagination = tokio::time::timeout(
        TEST_TIMEOUT,
        scheduler.acquire(AccountWorkKind::ExplicitPagination),
    )
    .await
    .expect("explicit pagination is not deferred by foreground demand");
    drop(pagination);

    drop(demand);
    tokio::time::timeout(TEST_TIMEOUT, entered_rx.recv())
        .await
        .expect("background repair resumes when the demand ends")
        .expect("sender alive");
    repair.await.expect("repair task finished");
    assert!(scheduler.active_kinds().is_empty());
    assert_eq!(scheduler.waiting_count(), 0);
}

/// #2328 review: the same-room repair settles and the room is re-selected
/// (claim bumped) before the parked selector is polled again. Both wakeups are
/// ready on that poll; the stale selector must report `Withdrawn`, not
/// `Settled`, so it cannot proceed as if it still owned the room.
#[tokio::test]
async fn room_repair_wait_withdraws_when_the_room_is_reselected_after_settlement() {
    const ROOM_B: &str = "!b:example.invalid";
    let scheduler = AccountWorkScheduler::default().for_account("alice");
    let first_selection = scheduler.set_selected_room(Some(ROOM_B));
    let selector = scheduler.for_selected_room_claim(ROOM_B, first_selection);
    let repair = scheduler
        .for_room_repair(ROOM_B)
        .acquire(AccountWorkKind::OffscreenGapRepair)
        .await;

    // Barrier 1: the selector is parked on B's in-flight repair.
    let mut wait = Box::pin(selector.wait_for_active_room_repair(ROOM_B));
    tokio::select! {
        biased;
        outcome = &mut wait => panic!("the repair is still in flight: {outcome:?}"),
        () = std::future::ready(()) => {}
    }
    assert_eq!(scheduler.active_room_repair_waiters_for_testing(ROOM_B), 1);

    // Barrier 2: the repair settles, then B is selected again, both before the
    // parked selector runs.
    drop(repair);
    let second_selection = scheduler.set_selected_room(Some(ROOM_B));
    assert!(second_selection > first_selection);

    let outcome = tokio::time::timeout(TEST_TIMEOUT, wait)
        .await
        .expect("a settled repair ends the wait");
    assert_eq!(
        outcome,
        RoomRepairWaitOutcome::Withdrawn,
        "#2328: a selector whose claim went stale must not report the settlement"
    );
    assert_eq!(scheduler.active_room_repair_waiters_for_testing(ROOM_B), 0);

    // The current selection of B still reuses a settled repair.
    let current = scheduler.for_selected_room_claim(ROOM_B, second_selection);
    let repair = scheduler
        .for_room_repair(ROOM_B)
        .acquire(AccountWorkKind::OffscreenGapRepair)
        .await;
    let mut wait = Box::pin(current.wait_for_active_room_repair(ROOM_B));
    tokio::select! {
        biased;
        outcome = &mut wait => panic!("the repair is still in flight: {outcome:?}"),
        () = std::future::ready(()) => {}
    }
    drop(repair);
    assert_eq!(
        tokio::time::timeout(TEST_TIMEOUT, wait)
            .await
            .expect("a settled repair ends the wait"),
        RoomRepairWaitOutcome::Settled
    );
}

#[tokio::test]
async fn queued_foreground_initial_history_withdraws_on_same_account_room_switch() {
    // #2323 / #2328: switching rooms within the same account withdraws a queued
    // foreground initial-history waiter immediately, without waiting for the
    // active foreground slot to free, and background work resumes once the
    // active permit drops.
    let scheduler = AccountWorkScheduler::default();
    scheduler.set_selected_account(Some("alice"));
    let alice = scheduler.for_account("alice");
    let active_foreground = alice.acquire(AccountWorkKind::InitialRoomHistory).await;

    let gen_b = alice.set_selected_room(Some("!room-b:example.invalid"));
    let claim_b = alice.for_selected_room_claim("!room-b:example.invalid", gen_b);
    let queued_b = tokio::spawn(async move {
        claim_b
            .acquire_if_claim_current(AccountWorkKind::InitialRoomHistory)
            .await
            .is_some()
    });
    wait_for_waiting_count(&scheduler, 1).await;

    let (bg_tx, mut bg_rx) = mpsc::unbounded_channel();
    let background = tokio::spawn({
        let alice = alice.clone();
        async move {
            let _permit = alice.acquire(AccountWorkKind::OffscreenGapRepair).await;
            bg_tx.send(()).expect("receiver alive");
        }
    });
    wait_for_waiting_count(&scheduler, 2).await;

    // Switching rooms on the same account withdraws B's queued load while the
    // foreground slot is still occupied.
    let gen_c = alice.set_selected_room(Some("!room-c:example.invalid"));
    assert!(gen_c > gen_b);
    let acquired_b = tokio::time::timeout(TEST_TIMEOUT, queued_b)
        .await
        .expect("room switch must withdraw queued foreground load immediately")
        .expect("task completed");
    assert!(
        !acquired_b,
        "withdrawn foreground load must return None and never be dispatched"
    );
    assert_eq!(
        scheduler.waiting_count(),
        1,
        "only the deferred background repair remains queued"
    );
    assert_eq!(
        scheduler.active_kinds(),
        vec![AccountWorkKind::InitialRoomHistory],
        "the active foreground holder is still running"
    );
    assert!(
        bg_rx.try_recv().is_err(),
        "background repair stays deferred while foreground slot is held"
    );

    // Releasing the active foreground permit lets background progress resume.
    alice.set_selected_room(None);
    drop(active_foreground);
    tokio::time::timeout(TEST_TIMEOUT, bg_rx.recv())
        .await
        .expect("deferred background repair must resume after foreground completes")
        .expect("sender alive");
    background.await.expect("background task finished");
    assert!(scheduler.active_kinds().is_empty());
    assert_eq!(scheduler.waiting_count(), 0);
}

/// #2795: only another account's tab hides an account.
#[tokio::test]
async fn an_account_is_hidden_only_while_another_tab_is_shown() {
    let scheduler = AccountWorkScheduler::default();
    let untabbed = scheduler.account_visibility();
    let mut first = scheduler.for_account("a").account_visibility();
    assert!(untabbed.is_shown() && first.is_shown(), "no tab chosen yet");

    scheduler.set_selected_account(Some("b"));
    first.changed().await;
    assert!(!first.is_shown());
    assert!(
        untabbed.is_shown(),
        "a runtime without tabs is always shown"
    );

    let shown = tokio::spawn(first.clone().shown());
    scheduler.set_selected_account(Some("c"));
    settle_ready_tasks().await;
    assert!(!shown.is_finished(), "c's tab is not a's");
    // Shutdown clears the selection. Held work must not start then.
    scheduler.set_selected_account(None);
    settle_ready_tasks().await;
    assert!(!first.is_shown() && !shown.is_finished());

    scheduler.set_selected_account(Some("a"));
    shown.await.expect("the wait ends when the tab returns");
    assert!(first.is_shown());
}
