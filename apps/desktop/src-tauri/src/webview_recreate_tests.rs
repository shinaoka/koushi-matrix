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

fn coordinator() -> WebviewRecreateCoordinator {
    WebviewRecreateCoordinator::new(true)
}

/// One menu pick followed by a prepared handoff.
fn pick_and_hand_over(coordinator: &WebviewRecreateCoordinator) -> u64 {
    let claimed = coordinator.claim().expect("menu pick claims");
    let attempt = coordinator
        .begin(&NoopMenuSink, claimed, handoff())
        .expect("handoff admitted");
    assert_eq!(claimed, attempt);
    attempt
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
    let coordinator = coordinator();
    let host = FakeHost::with_one_webview();
    assert!(coordinator.menu_enabled());
    let attempt = pick_and_hand_over(&coordinator);
    assert!(!coordinator.menu_enabled());
    assert_eq!(
        coordinator.run_swap(&NoopMenuSink, attempt, &host),
        SwapOutcome::Created { attempt }
    );
    assert_eq!(coordinator.phase(), RecreatePhase::AwaitingRenderer);
    assert!(!coordinator.menu_enabled());
    assert_eq!(coordinator.take_handoff(), Some(handoff()));
    // A reload of the new renderer must not see the handoff again.
    assert_eq!(coordinator.take_handoff(), None);
    assert!(coordinator.complete(completion()));
    assert_eq!(coordinator.phase(), RecreatePhase::Idle);
    assert!(coordinator.menu_enabled());
    assert_eq!(coordinator.availability().completed_attempts, 1);
    assert_eq!(host.live_webviews.get(), 1);
}

#[test]
fn unsupported_platforms_never_claim_and_keep_the_item_off() {
    let unsupported = WebviewRecreateCoordinator::new(false);
    assert!(!unsupported.menu_enabled());
    assert_eq!(unsupported.claim(), Err(BeginRejection::Unsupported));
    assert_eq!(
        unsupported.begin(&NoopMenuSink, 1, handoff()),
        Err(BeginRejection::Unsupported)
    );
}

#[test]
fn a_handoff_without_a_menu_pick_is_refused() {
    let coordinator = coordinator();
    assert_eq!(
        coordinator.begin(&NoopMenuSink, 1, handoff()),
        Err(BeginRejection::NotRequested)
    );
    assert_eq!(coordinator.phase(), RecreatePhase::Idle);
}

#[test]
fn repeated_menu_picks_start_exactly_one_attempt() {
    let coordinator = coordinator();
    let host = FakeHost::with_one_webview();
    let attempt = coordinator.claim().unwrap();
    // Rapid re-picks while preparing are refused and the item stays disabled.
    for _ in 0..3 {
        assert_eq!(coordinator.claim(), Err(BeginRejection::AlreadyRunning));
        assert!(!coordinator.menu_enabled());
    }
    assert_eq!(
        coordinator.begin(&NoopMenuSink, attempt, handoff()),
        Ok(attempt)
    );
    assert_eq!(
        coordinator.begin(&NoopMenuSink, attempt, handoff()),
        Err(BeginRejection::AlreadyRunning)
    );
    assert_eq!(coordinator.claim(), Err(BeginRejection::AlreadyRunning));
    coordinator.run_swap(&NoopMenuSink, attempt, &host);
    assert_eq!(coordinator.claim(), Err(BeginRejection::AlreadyRunning));
    // A second swap for the same attempt is stale and creates nothing.
    assert_eq!(
        coordinator.run_swap(&NoopMenuSink, attempt, &host),
        SwapOutcome::Stale
    );
    assert_eq!(host.created.get(), 1);
    coordinator.take_handoff();
    assert_eq!(coordinator.claim(), Err(BeginRejection::AlreadyRunning));
    coordinator.complete(completion());
    assert!(coordinator.menu_enabled());
    assert!(coordinator.claim().is_ok());
}

#[test]
fn a_deferral_or_silent_renderer_releases_the_pick_without_teardown() {
    let coordinator = coordinator();
    let first = coordinator.claim().unwrap();
    assert!(coordinator.record_deferred(
        &NoopMenuSink,
        first,
        DeferReason::DraftPersistencePending
    ));
    assert!(coordinator.menu_enabled());
    assert!(
        !coordinator.record_deferred(&NoopMenuSink, first, DeferReason::SendInFlight),
        "nothing to defer"
    );

    let second = coordinator.claim().unwrap();
    assert!(
        !coordinator.record_deferred(&NoopMenuSink, first, DeferReason::DraftPersistencePending),
        "a stale deferral is ignored"
    );
    assert!(!coordinator.menu_enabled());
    assert!(
        !coordinator.expire_prepare(&NoopMenuSink, first),
        "a stale timer is ignored"
    );
    assert!(!coordinator.menu_enabled());
    assert!(coordinator.expire_prepare(&NoopMenuSink, second));
    assert!(coordinator.menu_enabled());
    assert_eq!(
        coordinator.begin(&NoopMenuSink, second, handoff()),
        Err(BeginRejection::NotRequested)
    );
}

#[test]
fn stale_attempt_handoff_is_rejected_without_disturbing_active_claim() {
    let coordinator = coordinator();
    let first = coordinator.claim().unwrap();
    assert!(coordinator.expire_prepare(&NoopMenuSink, first));
    let second = coordinator.claim().unwrap();
    assert_ne!(first, second);

    // Late handoff (even oversized) for the expired attempt cannot hijack or
    // release the newly claimed attempt.
    assert_eq!(
        coordinator.begin(&NoopMenuSink, first, handoff()),
        Err(BeginRejection::StaleAttempt)
    );
    let mut large = handoff();
    large.viewport = serde_json::Value::String("x".repeat(MAX_HANDOFF_BYTES + 1));
    assert_eq!(
        coordinator.begin(&NoopMenuSink, first, large),
        Err(BeginRejection::StaleAttempt)
    );
    assert_eq!(coordinator.phase(), RecreatePhase::Preparing);
    assert!(!coordinator.menu_enabled());

    assert_eq!(
        coordinator.begin(&NoopMenuSink, second, handoff()),
        Ok(second)
    );
    assert_eq!(coordinator.phase(), RecreatePhase::TearingDown);
}

#[test]
fn menu_action_payload_encodes_the_claimed_attempt() {
    assert_eq!(menu_action_payload(1), "recreateWebview:1");
    assert_eq!(menu_action_payload(42), "recreateWebview:42");
    assert_eq!(attempt_ended_payload(1), "recreateWebviewEnded:1");
    assert_eq!(attempt_ended_payload(42), "recreateWebviewEnded:42");
}

#[test]
fn the_prepare_timeout_does_not_cut_a_started_swap_short() {
    let coordinator = coordinator();
    let attempt = pick_and_hand_over(&coordinator);
    assert!(!coordinator.expire_prepare(&NoopMenuSink, attempt));
    assert_eq!(coordinator.phase(), RecreatePhase::TearingDown);
}

#[test]
fn completion_requires_the_handoff_to_have_been_taken() {
    let coordinator = coordinator();
    let host = FakeHost::with_one_webview();
    let attempt = pick_and_hand_over(&coordinator);
    assert!(!coordinator.complete(completion()), "not created yet");
    coordinator.run_swap(&NoopMenuSink, attempt, &host);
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
    let coordinator = coordinator();
    let host = FakeHost::with_one_webview();
    host.retire_results
        .borrow_mut()
        .push_back(Err("close_failed"));
    let attempt = pick_and_hand_over(&coordinator);
    assert_eq!(
        coordinator.run_swap(&NoopMenuSink, attempt, &host),
        SwapOutcome::FailedBeforeTeardown { attempt }
    );
    assert_eq!(host.live_webviews.get(), 1, "old UI is still in place");
    assert_eq!(host.created.get(), 0);
    assert_eq!(coordinator.phase(), RecreatePhase::Idle);
    assert!(coordinator.menu_enabled());
    assert_eq!(coordinator.take_handoff(), None, "the handoff is discarded");
    // The next attempt claims, hands over, and succeeds after the failure.
    let next = coordinator.claim().expect("the user may try again");
    assert_eq!(next, attempt + 1);
    assert_eq!(coordinator.begin(&NoopMenuSink, next, handoff()), Ok(next));
    assert_eq!(
        coordinator.run_swap(&NoopMenuSink, next, &host),
        SwapOutcome::Created { attempt: next }
    );
    assert_eq!(coordinator.take_handoff(), Some(handoff()));
    assert!(coordinator.complete(completion()));
}

#[test]
fn a_transient_create_failure_is_retried_once_immediately() {
    let coordinator = coordinator();
    let host = FakeHost::with_one_webview();
    host.create_results
        .borrow_mut()
        .push_back(Err("create_failed"));
    let attempt = pick_and_hand_over(&coordinator);
    assert_eq!(
        coordinator.run_swap(&NoopMenuSink, attempt, &host),
        SwapOutcome::Created { attempt }
    );
    assert_eq!(host.live_webviews.get(), 1);
}

#[test]
fn failure_after_teardown_blocks_new_attempts_until_retry_succeeds() {
    let coordinator = coordinator();
    let host = FakeHost::with_one_webview();
    host.create_results.borrow_mut().extend([
        Err("create_failed"),
        Err("create_failed"),
        Err("create_failed"),
    ]);
    let attempt = pick_and_hand_over(&coordinator);
    assert_eq!(
        coordinator.run_swap(&NoopMenuSink, attempt, &host),
        SwapOutcome::FailedAfterTeardown
    );
    assert_eq!(host.live_webviews.get(), 0);
    assert_eq!(coordinator.phase(), RecreatePhase::FailedAfterTeardown);
    assert!(!coordinator.menu_enabled());
    assert_eq!(coordinator.claim(), Err(BeginRejection::AlreadyRunning));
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
    let coordinator = coordinator();
    let host = FakeHost::with_one_webview();
    let attempt = pick_and_hand_over(&coordinator);
    coordinator.run_swap(&NoopMenuSink, attempt, &host);
    assert!(
        !coordinator.expire_renderer(attempt + 1),
        "other attempts are ignored"
    );
    assert!(coordinator.expire_renderer(attempt));
    assert_eq!(coordinator.phase(), RecreatePhase::Idle);
    assert_eq!(coordinator.take_handoff(), None);
    // A stale timer from an old attempt does not cut a later one short.
    let next = pick_and_hand_over(&coordinator);
    coordinator.run_swap(&NoopMenuSink, next, &host);
    assert!(!coordinator.expire_renderer(attempt));
    assert_eq!(coordinator.phase(), RecreatePhase::AwaitingRenderer);
}

#[test]
fn repeated_resets_never_duplicate_webviews_or_handoffs() {
    let coordinator = coordinator();
    let host = FakeHost::with_one_webview();
    for round in 1..=5 {
        let attempt = pick_and_hand_over(&coordinator);
        assert_eq!(attempt, round);
        assert_eq!(
            coordinator.run_swap(&NoopMenuSink, attempt, &host),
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
    let coordinator = coordinator();
    let attempt = coordinator.claim().unwrap();
    let mut large = handoff();
    large.viewport = serde_json::Value::String("x".repeat(MAX_HANDOFF_BYTES + 1));
    assert_eq!(
        coordinator.begin(&NoopMenuSink, attempt, large),
        Err(BeginRejection::HandoffTooLarge)
    );
    assert_eq!(coordinator.phase(), RecreatePhase::Idle);
    assert!(coordinator.menu_enabled());
}

#[test]
fn the_handoff_cannot_carry_a_send_into_the_new_renderer() {
    let smuggled = serde_json::json!({
        "accountTabId": "tab-1",
        "roomId": null,
        "threadRootEventId": null,
        "viewport": [],
        "pendingSend": { "body": "synthetic" }
    });
    assert!(serde_json::from_value::<RendererHandoff>(smuggled).is_err());
}

#[test]
fn handoff_debug_output_is_redacted() {
    let rendered = format!("{:?}", handoff());
    assert!(!rendered.contains("synthetic"));
    assert!(!rendered.contains("tab-1"));
}

#[test]
fn only_macos_offers_the_action() {
    assert_eq!(platform_supported(), cfg!(target_os = "macos"));
}
