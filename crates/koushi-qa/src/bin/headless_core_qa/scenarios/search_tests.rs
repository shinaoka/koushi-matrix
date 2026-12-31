use super::{CRAWL_BUDGET_SECS, CRAWL_TIMEOUT_SECS, crawler_state_counts};
use crate::{SearchCrawlerFailureKind, SearchCrawlerRoomState};

/// Smallest per-room crawl budget the stage must leave the crawler after the
/// product's automatic-crawl startup hold. A focused stage that reaches the
/// crawler after the hold has elapsed completes one room in well under a
/// minute, so 60 s is a real margin rather than an arbitrary extension.
const MIN_CRAWL_BUDGET_SECS: u64 = 60;

// Compile-time half of the guard: a budget under the minimum leaves the crawler
// no room after the product hold, which is the #1198 failure mode.
const _: () = assert!(CRAWL_BUDGET_SECS >= MIN_CRAWL_BUDGET_SECS);

/// The `crawl_backfill` deadline must outlast the product's own automatic-crawl
/// startup hold plus a real crawl budget (#1198). A deadline that is only as
/// long as the hold expires with every room still `Queued` and no crawl ever
/// started; sizing it from `koushi_core::search::CRAWLER_STARTUP_DELAY` keeps
/// the waiter and the product from drifting apart again.
#[test]
fn crawl_backfill_deadline_covers_product_hold_and_minimum_budget() {
    let hold_secs = koushi_core::search::CRAWLER_STARTUP_DELAY.as_secs();
    assert!(
        CRAWL_TIMEOUT_SECS >= hold_secs + MIN_CRAWL_BUDGET_SECS,
        "crawl_backfill deadline {CRAWL_TIMEOUT_SECS}s must cover the {hold_secs}s product hold plus a {MIN_CRAWL_BUDGET_SECS}s crawl budget"
    );
}

#[test]
fn crawler_state_counts_bucket_every_room_state() {
    let mut rooms = koushi_state::SharedMap::default();
    rooms.insert("a".to_owned(), SearchCrawlerRoomState::Idle);
    rooms.insert("b".to_owned(), SearchCrawlerRoomState::Queued);
    rooms.insert(
        "c".to_owned(),
        SearchCrawlerRoomState::Running {
            processed: 3,
            indexed: 2,
        },
    );
    rooms.insert(
        "d".to_owned(),
        SearchCrawlerRoomState::WaitingForLiveSearch { processed: 5 },
    );
    rooms.insert(
        "e".to_owned(),
        SearchCrawlerRoomState::Completed { indexed: 4 },
    );
    rooms.insert(
        "f".to_owned(),
        SearchCrawlerRoomState::Failed {
            kind: SearchCrawlerFailureKind::RoomNotFound,
        },
    );

    assert_eq!(crawler_state_counts(&rooms), [1, 1, 1, 1, 1, 1]);
    assert_eq!(
        crawler_state_counts(&koushi_state::SharedMap::default()),
        [0, 0, 0, 0, 0, 0]
    );
}

/// The `crawl_backfill_timeout` token reads the crawler's own token-only backlog
/// sample. It must report the latest `core.search` sample and ignore every other
/// source, so one crate's diagnostics cannot be misread as crawler state.
#[test]
fn search_crawl_backlog_summary_reads_only_the_latest_crawler_sample() {
    use koushi_diagnostics::{
        DiagnosticEvent, DiagnosticField, DiagnosticLevel, DiagnosticRecord, DiagnosticSnapshot,
        DiagnosticValue,
    };

    let sample = |source: &'static str, queued_index: u64, pending_retries: u64| DiagnosticRecord {
        timestamp_ms: 1,
        event: DiagnosticEvent {
            level: DiagnosticLevel::Debug,
            source,
            stage: "crawl_pump_held",
            fields: vec![
                DiagnosticField {
                    key: "queued_index",
                    value: DiagnosticValue::Count(queued_index),
                },
                DiagnosticField {
                    key: "pending_retries",
                    value: DiagnosticValue::Count(pending_retries),
                },
            ],
        },
    };

    let snapshot = DiagnosticSnapshot {
        navigation: Default::default(),
        records: vec![
            sample("core.search", 3, 2),
            sample("core.sync", 9, 9),
            sample("core.search", 1, 4),
        ],
        dropped_records: 0,
    };
    assert_eq!(
        crate::diagnostics::search_crawl_backlog_summary(&snapshot),
        Some((1, 4))
    );
    assert_eq!(
        crate::diagnostics::search_crawl_backlog_summary(&DiagnosticSnapshot {
            navigation: Default::default(),
            records: Vec::new(),
            dropped_records: 0,
        }),
        None
    );
}

/// #1880: the search-selection assertion is a pure predicate over the Thread
/// pane, so the lane's pass/fail decision is checked without a live server.
#[test]
fn thread_pane_wait_outcome_requires_the_selected_reply_root_and_intent() {
    use super::ThreadPaneWaitOutcome;
    use super::thread_pane_wait_outcome;
    use koushi_state::{ComposerState, ThreadOpenIntent, ThreadPaneState};

    fn open(root: &str, intent: ThreadOpenIntent, is_subscribed: bool) -> ThreadPaneState {
        ThreadPaneState::Open {
            room_id: "!room:example.invalid".to_owned(),
            root_event_id: root.to_owned(),
            intent,
            is_subscribed,
            composer: ComposerState::default(),
            staged_uploads: Vec::new(),
        }
    }

    let pinned = ThreadOpenIntent::PinnedReply {
        event_id: "$reply:example.invalid".to_owned(),
    };
    let selected = |pane: &ThreadPaneState| {
        thread_pane_wait_outcome(
            pane,
            "!room:example.invalid",
            "$root:example.invalid",
            "$reply:example.invalid",
        )
    };

    assert_eq!(
        selected(&open("$root:example.invalid", pinned.clone(), true)),
        ThreadPaneWaitOutcome::Ready
    );
    // Still resolving, and a pane that has not subscribed yet, are both waits.
    assert_eq!(
        selected(&ThreadPaneState::Closed),
        ThreadPaneWaitOutcome::Waiting
    );
    assert_eq!(
        selected(&ThreadPaneState::Opening {
            room_id: "!room:example.invalid".to_owned(),
            root_event_id: "$root:example.invalid".to_owned(),
            intent: pinned.clone(),
        }),
        ThreadPaneWaitOutcome::Waiting
    );
    // A different root, a different intent and an unsubscribed pane cannot
    // stand in for the selection.
    assert!(matches!(
        selected(&open("$other-root:example.invalid", pinned.clone(), true)),
        ThreadPaneWaitOutcome::Failed(_)
    ));
    assert!(matches!(
        selected(&open(
            "$root:example.invalid",
            ThreadOpenIntent::ExistingThread,
            true
        )),
        ThreadPaneWaitOutcome::Failed(_)
    ));
    assert!(matches!(
        selected(&open("$root:example.invalid", pinned, false)),
        ThreadPaneWaitOutcome::Failed(_)
    ));
    assert!(matches!(
        selected(&ThreadPaneState::Failed {
            room_id: "!room:example.invalid".to_owned(),
            root_event_id: "$root:example.invalid".to_owned(),
            intent: ThreadOpenIntent::ExistingThread,
            failure_kind: koushi_state::OperationFailureKind::NotFound,
        }),
        ThreadPaneWaitOutcome::Failed(_)
    ));
}
