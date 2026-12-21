//! #2626: headless lifecycle checks for the Recreate WebView coordinator.

use super::*;
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;

/// Fake host modelling one window that holds at most one main webview. Every
/// created webview registers one listener set; the count of live listener
/// sets must stay at one however many resets run.
#[derive(Default)]
struct FakeHost {
    live_webviews: Cell<u32>,
    created: Cell<u32>,
    retired: Cell<u32>,
    retire_results: RefCell<VecDeque<Result<(), &'static str>>>,
    create_results: RefCell<VecDeque<Result<(), &'static str>>>,
}

impl FakeHost {
    fn with_one_webview() -> Self {
        let host = Self::default();
        host.live_webviews.set(1);
        host
    }
}

impl SwapHost for FakeHost {
    fn retire_main_webview(&self) -> Result<(), &'static str> {
        let result = self
            .retire_results
            .borrow_mut()
            .pop_front()
            .unwrap_or(Ok(()));
        if result.is_ok() {
            assert_eq!(
                self.live_webviews.get(),
                1,
                "retire needs exactly one webview"
            );
            self.live_webviews.set(0);
            self.retired.set(self.retired.get() + 1);
        }
        result
    }

    fn create_main_webview(&self) -> Result<(), &'static str> {
        let result = self
            .create_results
            .borrow_mut()
            .pop_front()
            .unwrap_or(Ok(()));
        if result.is_ok() {
            assert_eq!(self.live_webviews.get(), 0, "never two main webviews");
            self.live_webviews.set(1);
            self.created.set(self.created.get() + 1);
        }
        result
    }
}

fn handoff() -> RendererHandoff {
    RendererHandoff {
        account_tab_id: Some("tab-1".into()),
        room_id: Some("!synthetic:example.test".into()),
        thread_root_event_id: None,
        viewport: serde_json::json!([["key", { "mode": "live-edge" }]]),
    }
}

fn opted_in() -> WebviewRecreateCoordinator {
    let coordinator = WebviewRecreateCoordinator::new(true);
    coordinator.set_opt_in(true);
    coordinator
}

fn completion() -> RendererCompletion {
    RendererCompletion {
        selection_matched: true,
        viewport_restore: ViewportRestore::LiveEdge,
        viewport_entries: 1,
        reveal_ms: 5,
    }
}

#[test]
fn success_hands_off_once_and_returns_to_idle() {
    let coordinator = opted_in();
    let host = FakeHost::with_one_webview();
    let attempt = coordinator.begin(handoff()).expect("admitted");
    assert_eq!(
        coordinator.run_swap(attempt, &host),
        SwapOutcome::Created { attempt }
    );
    assert_eq!(coordinator.phase(), RecreatePhase::AwaitingRenderer);
    assert_eq!(coordinator.take_handoff(), Some(handoff()));
    // A reload of the new renderer must not see the handoff again.
    assert_eq!(coordinator.take_handoff(), None);
    assert!(coordinator.complete(completion()));
    assert_eq!(coordinator.phase(), RecreatePhase::Idle);
    assert_eq!(coordinator.availability().completed_attempts, 1);
    assert_eq!(host.live_webviews.get(), 1);
}

#[test]
fn unsupported_or_not_opted_in_is_rejected_without_touching_the_webview() {
    let unsupported = WebviewRecreateCoordinator::new(false);
    unsupported.set_opt_in(true);
    assert!(!unsupported.availability().opted_in);
    assert_eq!(
        unsupported.begin(handoff()),
        Err(BeginRejection::Unsupported)
    );

    let not_opted_in = WebviewRecreateCoordinator::new(true);
    assert_eq!(
        not_opted_in.begin(handoff()),
        Err(BeginRejection::NotOptedIn)
    );
    not_opted_in.set_opt_in(true);
    not_opted_in.set_opt_in(false);
    assert_eq!(
        not_opted_in.begin(handoff()),
        Err(BeginRejection::NotOptedIn)
    );
}

#[test]
fn re_entry_is_rejected_in_every_non_idle_phase() {
    let coordinator = opted_in();
    let host = FakeHost::with_one_webview();
    let attempt = coordinator.begin(handoff()).unwrap();
    assert_eq!(
        coordinator.begin(handoff()),
        Err(BeginRejection::AlreadyRunning)
    );
    coordinator.run_swap(attempt, &host);
    assert_eq!(
        coordinator.begin(handoff()),
        Err(BeginRejection::AlreadyRunning)
    );
    // A second swap for the same attempt is stale and creates nothing.
    assert_eq!(coordinator.run_swap(attempt, &host), SwapOutcome::Stale);
    assert_eq!(host.created.get(), 1);
    coordinator.take_handoff();
    assert_eq!(
        coordinator.begin(handoff()),
        Err(BeginRejection::AlreadyRunning)
    );
    coordinator.complete(completion());
    assert!(coordinator.begin(handoff()).is_ok());
}

#[test]
fn completion_requires_the_handoff_to_have_been_taken() {
    let coordinator = opted_in();
    let host = FakeHost::with_one_webview();
    let attempt = coordinator.begin(handoff()).unwrap();
    assert!(!coordinator.complete(completion()), "not created yet");
    coordinator.run_swap(attempt, &host);
    assert!(
        !coordinator.complete(completion()),
        "renderer has not started"
    );
    coordinator.take_handoff();
    assert!(coordinator.complete(completion()));
    assert!(!coordinator.complete(completion()), "completes once");
}

#[test]
fn failure_before_teardown_keeps_the_old_webview_and_frees_the_action() {
    let coordinator = opted_in();
    let host = FakeHost::with_one_webview();
    host.retire_results
        .borrow_mut()
        .push_back(Err("close_failed"));
    let attempt = coordinator.begin(handoff()).unwrap();
    assert_eq!(
        coordinator.run_swap(attempt, &host),
        SwapOutcome::FailedBeforeTeardown
    );
    assert_eq!(host.live_webviews.get(), 1, "old UI is still in place");
    assert_eq!(host.created.get(), 0);
    assert_eq!(coordinator.phase(), RecreatePhase::Idle);
    assert_eq!(coordinator.take_handoff(), None, "the handoff is discarded");
    assert!(
        coordinator.begin(handoff()).is_ok(),
        "the user may try again"
    );
}

#[test]
fn a_transient_create_failure_is_retried_once_immediately() {
    let coordinator = opted_in();
    let host = FakeHost::with_one_webview();
    host.create_results
        .borrow_mut()
        .push_back(Err("create_failed"));
    let attempt = coordinator.begin(handoff()).unwrap();
    assert_eq!(
        coordinator.run_swap(attempt, &host),
        SwapOutcome::Created { attempt }
    );
    assert_eq!(host.live_webviews.get(), 1);
}

#[test]
fn failure_after_teardown_blocks_new_attempts_until_retry_succeeds() {
    let coordinator = opted_in();
    let host = FakeHost::with_one_webview();
    host.create_results.borrow_mut().extend([
        Err("create_failed"),
        Err("create_failed"),
        Err("create_failed"),
    ]);
    let attempt = coordinator.begin(handoff()).unwrap();
    assert_eq!(
        coordinator.run_swap(attempt, &host),
        SwapOutcome::FailedAfterTeardown
    );
    assert_eq!(host.live_webviews.get(), 0);
    assert_eq!(coordinator.phase(), RecreatePhase::FailedAfterTeardown);
    assert_eq!(
        coordinator.begin(handoff()),
        Err(BeginRejection::AlreadyRunning)
    );
    assert_eq!(
        coordinator.take_handoff(),
        None,
        "no renderer exists to take it"
    );

    // First user retry fails again; the state stays recoverable.
    assert_eq!(
        coordinator.retry_after_teardown(&host),
        SwapOutcome::FailedAfterTeardown
    );
    // Second retry succeeds; the saved handoff is still delivered.
    assert_eq!(
        coordinator.retry_after_teardown(&host),
        SwapOutcome::Created { attempt }
    );
    assert_eq!(coordinator.take_handoff(), Some(handoff()));
    assert!(coordinator.complete(completion()));
    assert_eq!(coordinator.retry_after_teardown(&host), SwapOutcome::Stale);
}

#[test]
fn a_renderer_that_never_reports_is_expired() {
    let coordinator = opted_in();
    let host = FakeHost::with_one_webview();
    let attempt = coordinator.begin(handoff()).unwrap();
    coordinator.run_swap(attempt, &host);
    assert!(
        !coordinator.expire_renderer(attempt + 1),
        "other attempts are ignored"
    );
    assert!(coordinator.expire_renderer(attempt));
    assert_eq!(coordinator.phase(), RecreatePhase::Idle);
    assert_eq!(coordinator.take_handoff(), None);
    // A stale timer from an old attempt does not cut a later one short.
    let next = coordinator.begin(handoff()).unwrap();
    coordinator.run_swap(next, &host);
    assert!(!coordinator.expire_renderer(attempt));
    assert_eq!(coordinator.phase(), RecreatePhase::AwaitingRenderer);
}

#[test]
fn repeated_resets_never_duplicate_webviews_or_handoffs() {
    let coordinator = opted_in();
    let host = FakeHost::with_one_webview();
    for round in 1..=5 {
        let attempt = coordinator.begin(handoff()).unwrap();
        assert_eq!(attempt, round);
        assert_eq!(
            coordinator.run_swap(attempt, &host),
            SwapOutcome::Created { attempt }
        );
        assert!(coordinator.take_handoff().is_some());
        assert!(coordinator.take_handoff().is_none());
        assert!(coordinator.complete(completion()));
        assert_eq!(host.live_webviews.get(), 1);
    }
    assert_eq!(host.created.get(), 5);
    assert_eq!(host.retired.get(), 5);
    assert_eq!(coordinator.availability().completed_attempts, 5);
}

#[test]
fn an_oversized_handoff_is_rejected_before_teardown() {
    let coordinator = opted_in();
    let mut large = handoff();
    large.viewport = serde_json::Value::String("x".repeat(MAX_HANDOFF_BYTES + 1));
    assert_eq!(
        coordinator.begin(large),
        Err(BeginRejection::HandoffTooLarge)
    );
    assert_eq!(coordinator.phase(), RecreatePhase::Idle);
}

#[test]
fn handoff_debug_output_is_redacted() {
    let rendered = format!("{:?}", handoff());
    assert!(!rendered.contains("synthetic"));
    assert!(!rendered.contains("tab-1"));
}

#[test]
fn the_default_build_does_not_offer_the_action() {
    if !cfg!(feature = "webview-recreate") {
        assert!(!platform_supported());
    }
}
