use super::*;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::task::{Context, Poll, Waker};

use koushi_state::ThemePreference;
use objc2_web_kit::{
    WKWebsiteDataTypeCookies, WKWebsiteDataTypeDiskCache, WKWebsiteDataTypeFetchCache,
    WKWebsiteDataTypeIndexedDBDatabases, WKWebsiteDataTypeLocalStorage,
    WKWebsiteDataTypeSessionStorage,
};
use tokio::sync::oneshot;

struct Waiter {
    id: u64,
    deadline_ms: u64,
    fired: bool,
    waker: Option<Waker>,
}

struct FakeClockState {
    now_ms: u64,
    waiters: Vec<Waiter>,
}

struct FakeClock {
    state: Mutex<FakeClockState>,
    next_id: AtomicU64,
}

impl FakeClock {
    fn new(initial_epoch_ms: u64) -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(FakeClockState {
                now_ms: initial_epoch_ms,
                waiters: Vec::new(),
            }),
            next_id: AtomicU64::new(1),
        })
    }

    fn advance(&self, delta: Duration) {
        let mut state = self.state.lock().expect("fake clock mutex");
        state.now_ms = state.now_ms.saturating_add(delta.as_millis() as u64);
        let now = state.now_ms;
        for waiter in &mut state.waiters {
            if !waiter.fired && waiter.deadline_ms <= now {
                waiter.fired = true;
                if let Some(waker) = waiter.waker.take() {
                    waker.wake();
                }
            }
        }
    }

    fn active_timer_count(&self) -> usize {
        self.state.lock().expect("fake clock mutex").waiters.len()
    }
}

struct FakeSleep {
    clock: Arc<FakeClock>,
    id: u64,
}

impl Future for FakeSleep {
    type Output = ();

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let mut state = self.clock.state.lock().expect("fake clock mutex");
        if let Some(waiter) = state.waiters.iter_mut().find(|w| w.id == self.id) {
            if waiter.fired {
                return Poll::Ready(());
            }
            waiter.waker = Some(cx.waker().clone());
            Poll::Pending
        } else {
            Poll::Ready(())
        }
    }
}

impl Drop for FakeSleep {
    fn drop(&mut self) {
        if let Ok(mut state) = self.clock.state.lock() {
            state.waiters.retain(|w| w.id != self.id);
        }
    }
}

/// Wrapper so `FakeClock` can clone its `Arc` inside `sleep`.
struct SharedFakeClock(Arc<FakeClock>);

impl SharedFakeClock {
    fn new(initial_epoch_ms: u64) -> Arc<Self> {
        Arc::new(Self(FakeClock::new(initial_epoch_ms)))
    }

    fn advance(&self, delta: Duration) {
        self.0.advance(delta);
    }

    fn active_timer_count(&self) -> usize {
        self.0.active_timer_count()
    }
}

impl CacheClearClock for SharedFakeClock {
    fn now_epoch_ms(&self) -> u64 {
        self.0.state.lock().expect("fake clock mutex").now_ms
    }

    fn sleep(&self, duration: Duration) -> Pin<Box<dyn Future<Output = ()> + Send>> {
        let id = self.0.next_id.fetch_add(1, Ordering::Relaxed);
        let mut state = self.0.state.lock().expect("fake clock mutex");
        let deadline_ms = state.now_ms.saturating_add(duration.as_millis() as u64);
        let fired = deadline_ms <= state.now_ms;
        state.waiters.push(Waiter {
            id,
            deadline_ms,
            fired,
            waker: None,
        });
        drop(state);
        Box::pin(FakeSleep {
            clock: Arc::clone(&self.0),
            id,
        })
    }
}

#[derive(Debug, Clone, Eq, PartialEq)]
struct RecordedClearCall {
    data_types: Vec<String>,
    started_at_ms: u64,
}

struct RecordingClearer {
    clock: Arc<SharedFakeClock>,
    calls: Mutex<Vec<RecordedClearCall>>,
    in_flight_now: Arc<AtomicUsize>,
    max_concurrent: Arc<AtomicUsize>,
    gates: Mutex<VecDeque<oneshot::Receiver<ClearOutcome>>>,
}

impl RecordingClearer {
    fn new(clock: Arc<SharedFakeClock>) -> Arc<Self> {
        Arc::new(Self {
            clock,
            calls: Mutex::new(Vec::new()),
            in_flight_now: Arc::new(AtomicUsize::new(0)),
            max_concurrent: Arc::new(AtomicUsize::new(0)),
            gates: Mutex::new(VecDeque::new()),
        })
    }

    fn push_manual_gate(&self) -> oneshot::Sender<ClearOutcome> {
        let (tx, rx) = oneshot::channel();
        self.gates.lock().expect("gates mutex").push_back(rx);
        tx
    }

    fn calls(&self) -> Vec<RecordedClearCall> {
        self.calls.lock().expect("calls mutex").clone()
    }

    fn max_concurrent(&self) -> usize {
        self.max_concurrent.load(Ordering::SeqCst)
    }
}

impl WebKitMemoryCacheClearer for RecordingClearer {
    fn clear(
        &self,
        data_types: &'static [&'static str],
    ) -> Pin<Box<dyn Future<Output = ClearOutcome> + Send>> {
        let started_at_ms = self.clock.now_epoch_ms();
        self.calls
            .lock()
            .expect("calls mutex")
            .push(RecordedClearCall {
                data_types: data_types.iter().map(|s| (*s).to_owned()).collect(),
                started_at_ms,
            });
        let in_flight = Arc::clone(&self.in_flight_now);
        let active = in_flight.fetch_add(1, Ordering::SeqCst) + 1;
        self.max_concurrent.fetch_max(active, Ordering::SeqCst);
        let gate = self.gates.lock().expect("gates mutex").pop_front();
        Box::pin(async move {
            let outcome = match gate {
                Some(rx) => rx.await.unwrap_or(ClearOutcome::Completed),
                None => ClearOutcome::Completed,
            };
            in_flight.fetch_sub(1, Ordering::SeqCst);
            outcome
        })
    }
}

async fn settle_scheduler() {
    for _ in 0..8 {
        tokio::task::yield_now().await;
    }
}

fn default_enabled_settings(enabled: bool) -> AppSettingsValues {
    let mut values = AppSettingsValues::default();
    values.webview.clear_memory_cache_hourly = enabled;
    values
}

#[tokio::test(flavor = "current_thread")]
async fn fires_at_exact_3600_seconds_and_not_at_3599_seconds() {
    let t0 = 1_700_000_000_000_u64;
    let clock = SharedFakeClock::new(t0);
    let clearer = RecordingClearer::new(Arc::clone(&clock));
    let diagnostics = Arc::new(Mutex::new(Vec::<DiagnosticEvent>::new()));
    let diag_sink = Arc::clone(&diagnostics);

    let (settings_tx, settings_rx) = watch::channel(default_enabled_settings(true));
    let (shutdown_tx, shutdown_rx) = watch::channel(false);

    let task = tokio::spawn(run_scheduler(
        settings_rx,
        shutdown_rx,
        CLEAR_INTERVAL,
        Arc::clone(&clock),
        Arc::clone(&clearer),
        move |event| diag_sink.lock().expect("diag mutex").push(event),
    ));

    settle_scheduler().await;
    assert_eq!(clock.active_timer_count(), 1);

    clock.advance(Duration::from_secs(3599));
    settle_scheduler().await;
    assert!(clearer.calls().is_empty(), "must not fire at 3599s");
    assert!(diagnostics.lock().unwrap().is_empty());

    clock.advance(Duration::from_secs(1));
    settle_scheduler().await;
    let calls = clearer.calls();
    assert_eq!(calls.len(), 1, "must fire at exactly 3600s");
    assert_eq!(calls[0].started_at_ms, t0 + 3_600_000);
    assert_eq!(calls[0].data_types, vec![WK_WEBSITE_DATA_TYPE_MEMORY_CACHE]);

    let events = diagnostics.lock().unwrap().clone();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].source, "desktop.webkit_memory_cache");
    assert_eq!(events[0].stage, "clear_completed");
    assert!(events[0].fields.contains(&DiagnosticField::milliseconds(
        "completed_at_ms",
        u128::from(t0 + 3_600_000),
    )));

    let _ = settings_tx;
    let _ = shutdown_tx.send(true);
    task.await.unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn repeats_hourly_ticks_and_records_completion_timestamps() {
    let t0 = 1_700_000_000_000_u64;
    let clock = SharedFakeClock::new(t0);
    let clearer = RecordingClearer::new(Arc::clone(&clock));
    let diagnostics = Arc::new(Mutex::new(Vec::<DiagnosticEvent>::new()));
    let diag_sink = Arc::clone(&diagnostics);

    let (_settings_tx, settings_rx) = watch::channel(default_enabled_settings(true));
    let (shutdown_tx, shutdown_rx) = watch::channel(false);

    let task = tokio::spawn(run_scheduler(
        settings_rx,
        shutdown_rx,
        CLEAR_INTERVAL,
        Arc::clone(&clock),
        Arc::clone(&clearer),
        move |event| diag_sink.lock().expect("diag mutex").push(event),
    ));

    settle_scheduler().await;
    for hour in 1..=3_u64 {
        clock.advance(Duration::from_secs(3599));
        settle_scheduler().await;
        assert_eq!(clearer.calls().len(), (hour - 1) as usize);

        clock.advance(Duration::from_secs(1));
        settle_scheduler().await;
        assert_eq!(clearer.calls().len(), hour as usize);
        assert_eq!(clock.active_timer_count(), 1);
    }

    let started_times: Vec<u64> = clearer.calls().iter().map(|c| c.started_at_ms).collect();
    assert_eq!(
        started_times,
        vec![t0 + 3_600_000, t0 + 7_200_000, t0 + 10_800_000]
    );
    assert_eq!(diagnostics.lock().unwrap().len(), 3);

    let _ = shutdown_tx.send(true);
    task.await.unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn disabling_cancels_pending_timer_and_reenabling_starts_fresh_interval() {
    let t0 = 1_700_000_000_000_u64;
    let clock = SharedFakeClock::new(t0);
    let clearer = RecordingClearer::new(Arc::clone(&clock));

    let (settings_tx, settings_rx) = watch::channel(default_enabled_settings(true));
    let (shutdown_tx, shutdown_rx) = watch::channel(false);

    let task = tokio::spawn(run_scheduler(
        settings_rx,
        shutdown_rx,
        CLEAR_INTERVAL,
        Arc::clone(&clock),
        Arc::clone(&clearer),
        |_| {},
    ));

    settle_scheduler().await;
    assert_eq!(clock.active_timer_count(), 1);

    // Advance halfway through the first hour, then disable.
    clock.advance(Duration::from_secs(1800));
    settle_scheduler().await;
    settings_tx.send_replace(default_enabled_settings(false));
    settle_scheduler().await;
    assert_eq!(clock.active_timer_count(), 0, "disable must cancel timer");

    // Advance well past the original 3600s deadline while disabled.
    clock.advance(Duration::from_secs(5400));
    settle_scheduler().await;
    assert!(clearer.calls().is_empty(), "disabled timer must never fire");

    // Re-enable at t = 7200s; fresh 3600s interval must fire at t = 10800s.
    settings_tx.send_replace(default_enabled_settings(true));
    settle_scheduler().await;
    assert_eq!(clock.active_timer_count(), 1);

    clock.advance(Duration::from_secs(3599));
    settle_scheduler().await;
    assert!(
        clearer.calls().is_empty(),
        "re-enabled interval must not fire at 3599s"
    );

    clock.advance(Duration::from_secs(1));
    settle_scheduler().await;
    let calls = clearer.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].started_at_ms, t0 + 10_800_000);

    let _ = shutdown_tx.send(true);
    task.await.unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn unrelated_settings_changes_do_not_reset_or_duplicate_timer() {
    let t0 = 1_700_000_000_000_u64;
    let clock = SharedFakeClock::new(t0);
    let clearer = RecordingClearer::new(Arc::clone(&clock));

    let (settings_tx, settings_rx) = watch::channel(default_enabled_settings(true));
    let (shutdown_tx, shutdown_rx) = watch::channel(false);

    let task = tokio::spawn(run_scheduler(
        settings_rx,
        shutdown_rx,
        CLEAR_INTERVAL,
        Arc::clone(&clock),
        Arc::clone(&clearer),
        |_| {},
    ));

    settle_scheduler().await;
    clock.advance(Duration::from_secs(1800));
    settle_scheduler().await;

    let mut updated = default_enabled_settings(true);
    updated.appearance.theme = ThemePreference::Dark;
    settings_tx.send_replace(updated);
    settle_scheduler().await;
    assert_eq!(
        clock.active_timer_count(),
        1,
        "unrelated update must not duplicate timer"
    );

    // Original 3600s deadline still applies (1800s remaining).
    clock.advance(Duration::from_secs(1800));
    settle_scheduler().await;
    assert_eq!(clearer.calls().len(), 1);
    assert_eq!(clearer.calls()[0].started_at_ms, t0 + 3_600_000);

    let _ = shutdown_tx.send(true);
    task.await.unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn overlapping_tick_while_clear_is_in_flight_is_skipped_not_queued() {
    let t0 = 1_700_000_000_000_u64;
    let clock = SharedFakeClock::new(t0);
    let clearer = RecordingClearer::new(Arc::clone(&clock));
    let first_clear_gate = clearer.push_manual_gate();
    let diagnostics = Arc::new(Mutex::new(Vec::<DiagnosticEvent>::new()));
    let diag_sink = Arc::clone(&diagnostics);

    let (_settings_tx, settings_rx) = watch::channel(default_enabled_settings(true));
    let (shutdown_tx, shutdown_rx) = watch::channel(false);

    let task = tokio::spawn(run_scheduler(
        settings_rx,
        shutdown_rx,
        CLEAR_INTERVAL,
        Arc::clone(&clock),
        Arc::clone(&clearer),
        move |event| diag_sink.lock().expect("diag mutex").push(event),
    ));

    settle_scheduler().await;

    // Tick 1 at 3600s starts clear #1, which stays in flight.
    clock.advance(Duration::from_secs(3600));
    settle_scheduler().await;
    assert_eq!(clearer.calls().len(), 1);
    assert!(diagnostics.lock().unwrap().is_empty());

    // Tick 2 at 7200s arrives while clear #1 is still running -> skipped!
    clock.advance(Duration::from_secs(3600));
    settle_scheduler().await;
    assert_eq!(
        clearer.calls().len(),
        1,
        "overlapping tick must not start a second clear"
    );

    // Clear #1 completes at t = 7300s -> no queued catch-up clear starts.
    clock.advance(Duration::from_secs(100));
    let _ = first_clear_gate.send(ClearOutcome::Completed);
    settle_scheduler().await;
    assert_eq!(
        clearer.calls().len(),
        1,
        "skipped tick must not be queued after in-flight clear completes"
    );
    let events = diagnostics.lock().unwrap().clone();
    assert_eq!(events.len(), 1);
    assert!(events[0].fields.contains(&DiagnosticField::milliseconds(
        "completed_at_ms",
        u128::from(t0 + 7_300_000),
    )));

    // Next clear runs on the next hourly tick at t = 10800s (3500s later).
    clock.advance(Duration::from_secs(3499));
    settle_scheduler().await;
    assert_eq!(clearer.calls().len(), 1);

    clock.advance(Duration::from_secs(1));
    settle_scheduler().await;
    assert_eq!(clearer.calls().len(), 2);
    assert_eq!(clearer.calls()[1].started_at_ms, t0 + 10_800_000);
    assert_eq!(clearer.max_concurrent(), 1);

    let _ = shutdown_tx.send(true);
    task.await.unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn starts_disabled_waits_for_enable_then_clears_after_3600_seconds() {
    let t0 = 1_700_000_000_000_u64;
    let clock = SharedFakeClock::new(t0);
    let clearer = RecordingClearer::new(Arc::clone(&clock));

    let (settings_tx, settings_rx) = watch::channel(default_enabled_settings(false));
    let (shutdown_tx, shutdown_rx) = watch::channel(false);

    let task = tokio::spawn(run_scheduler(
        settings_rx,
        shutdown_rx,
        CLEAR_INTERVAL,
        Arc::clone(&clock),
        Arc::clone(&clearer),
        |_| {},
    ));

    settle_scheduler().await;
    assert_eq!(clock.active_timer_count(), 0);
    clock.advance(Duration::from_secs(7200));
    settle_scheduler().await;
    assert!(clearer.calls().is_empty());

    settings_tx.send_replace(default_enabled_settings(true));
    settle_scheduler().await;
    assert_eq!(clock.active_timer_count(), 1);

    clock.advance(Duration::from_secs(3599));
    settle_scheduler().await;
    assert!(clearer.calls().is_empty());

    clock.advance(Duration::from_secs(1));
    settle_scheduler().await;
    assert_eq!(clearer.calls().len(), 1);
    assert_eq!(clearer.calls()[0].started_at_ms, t0 + 10_800_000);

    let _ = shutdown_tx.send(true);
    task.await.unwrap();
}

#[test]
fn native_cache_type_selection_matches_only_wk_website_data_type_memory_cache() {
    let memory_cache = unsafe { WKWebsiteDataTypeMemoryCache };
    assert_eq!(memory_cache.to_string(), WK_WEBSITE_DATA_TYPE_MEMORY_CACHE);

    let selected = native_memory_cache_data_types(SELECTED_DATA_TYPES)
        .expect("WKWebsiteDataTypeMemoryCache should resolve to a native NSSet");
    assert_eq!(selected.count(), 1);
    assert!(selected.containsObject(memory_cache));

    // Cookies, disk caches, website storage, and fetch caches must never be included.
    assert!(!selected.containsObject(unsafe { WKWebsiteDataTypeCookies }));
    assert!(!selected.containsObject(unsafe { WKWebsiteDataTypeDiskCache }));
    assert!(!selected.containsObject(unsafe { WKWebsiteDataTypeLocalStorage }));
    assert!(!selected.containsObject(unsafe { WKWebsiteDataTypeIndexedDBDatabases }));
    assert!(!selected.containsObject(unsafe { WKWebsiteDataTypeSessionStorage }));
    assert!(!selected.containsObject(unsafe { WKWebsiteDataTypeFetchCache }));

    // Any other request fails closed.
    assert!(native_memory_cache_data_types(&[]).is_none());
    assert!(native_memory_cache_data_types(&["WKWebsiteDataTypeDiskCache"]).is_none());
    assert!(
        native_memory_cache_data_types(&[
            WK_WEBSITE_DATA_TYPE_MEMORY_CACHE,
            "WKWebsiteDataTypeCookies"
        ])
        .is_none()
    );
}

#[test]
fn completion_diagnostic_log_line_is_content_free_and_carries_timestamp() {
    let event = completion_diagnostic_event(ClearOutcome::Completed, 1_700_003_600_000);
    let formatted = koushi_diagnostics::format_event(&event);
    assert_eq!(
        formatted,
        "stage=clear_completed outcome=completed completed_at_ms=1700003600000"
    );
}

#[test]
fn qa_interval_override_parses_positive_seconds_only() {
    assert_eq!(
        qa_interval_override_from_value(Some("10")),
        Some(Duration::from_secs(10))
    );
    assert_eq!(qa_interval_override_from_value(Some("0")), None);
    assert_eq!(qa_interval_override_from_value(Some("-5")), None);
    assert_eq!(qa_interval_override_from_value(Some("abc")), None);
    assert_eq!(qa_interval_override_from_value(None), None);
}

#[test]
fn dropped_dispatch_closure_resolves_to_webview_unavailable_instead_of_hanging() {
    let waker = Waker::noop();
    let mut cx = Context::from_waker(waker);

    // Case 1: dispatch accepts the closure (Ok) and immediately drops it without
    // running it (e.g. run_on_main_thread or with_webview drops its closure).
    let mut dropped_immediately = Box::pin(dispatch_clear_with_channel(|_slot| Ok::<(), ()>(())));
    assert_eq!(
        dropped_immediately.as_mut().poll(&mut cx),
        Poll::Ready(ClearOutcome::WebviewUnavailable),
        "dropping the dispatch slot without completing must resolve immediately to WebviewUnavailable"
    );

    // Case 2: dispatch retains the slot (simulating a WebKit completion handler)
    // and later releases it without invoking it.
    let retained_slot: Arc<Mutex<Option<ClearOutcomeSlot>>> = Arc::new(Mutex::new(None));
    let retained_for_dispatch = Arc::clone(&retained_slot);
    let mut dropped_later = Box::pin(dispatch_clear_with_channel(move |slot| {
        *retained_for_dispatch.lock().expect("retained slot mutex") = Some(slot);
        Ok::<(), ()>(())
    }));
    assert_eq!(
        dropped_later.as_mut().poll(&mut cx),
        Poll::Pending,
        "future stays pending while completion handler still holds the slot"
    );
    retained_slot.lock().expect("retained slot mutex").take();
    assert_eq!(
        dropped_later.as_mut().poll(&mut cx),
        Poll::Ready(ClearOutcome::WebviewUnavailable),
        "releasing the completion handler without calling it must resolve to WebviewUnavailable"
    );

    // Case 3: dispatch returns Err -> DispatchFailed.
    let mut failed_dispatch = Box::pin(dispatch_clear_with_channel(|_slot| Err::<(), ()>(())));
    assert_eq!(
        failed_dispatch.as_mut().poll(&mut cx),
        Poll::Ready(ClearOutcome::DispatchFailed)
    );

    // Case 4: completion handler completes normally -> Completed.
    let mut completed = Box::pin(dispatch_clear_with_channel(|slot| {
        complete_clear(&slot, ClearOutcome::Completed);
        Ok::<(), ()>(())
    }));
    assert_eq!(
        completed.as_mut().poll(&mut cx),
        Poll::Ready(ClearOutcome::Completed)
    );
}

#[tokio::test(flavor = "current_thread")]
async fn shutdown_ends_scheduler_promptly_while_clear_is_in_flight() {
    let t0 = 1_700_000_000_000_u64;
    let clock = SharedFakeClock::new(t0);
    let clearer = RecordingClearer::new(Arc::clone(&clock));
    let in_flight_gate = clearer.push_manual_gate();
    let diagnostics = Arc::new(Mutex::new(Vec::<DiagnosticEvent>::new()));
    let diag_sink = Arc::clone(&diagnostics);

    let (_settings_tx, settings_rx) = watch::channel(default_enabled_settings(true));
    let (shutdown_tx, shutdown_rx) = watch::channel(false);

    let task = tokio::spawn(run_scheduler(
        settings_rx,
        shutdown_rx,
        CLEAR_INTERVAL,
        Arc::clone(&clock),
        Arc::clone(&clearer),
        move |event| diag_sink.lock().expect("diag mutex").push(event),
    ));

    settle_scheduler().await;

    // Trigger a clear that remains blocked on `in_flight_gate`.
    clock.advance(Duration::from_secs(3600));
    settle_scheduler().await;
    assert_eq!(clearer.calls().len(), 1);
    assert_eq!(clearer.in_flight_now.load(Ordering::SeqCst), 1);
    assert!(!in_flight_gate.is_closed());
    assert!(diagnostics.lock().unwrap().is_empty());

    // Signal shutdown without releasing `in_flight_gate`: scheduler must exit
    // promptly and drop the in-flight clear future and pending timer.
    let _ = shutdown_tx.send(true);
    settle_scheduler().await;
    assert!(
        task.is_finished(),
        "shutdown must end run_scheduler promptly while a clear is in flight"
    );
    task.await.unwrap();
    assert!(
        in_flight_gate.is_closed(),
        "in-flight clear future must be dropped when run_scheduler exits on shutdown"
    );
    assert_eq!(clock.active_timer_count(), 0);
    assert!(diagnostics.lock().unwrap().is_empty());
}
