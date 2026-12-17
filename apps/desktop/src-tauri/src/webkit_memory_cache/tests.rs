use super::*;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::task::{Context, Poll, Waker};

use koushi_diagnostics::{DiagnosticBuffer, DiagnosticValue};
use koushi_state::{SettingsValues, ThemePreference};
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
    immediate_outcomes: Mutex<VecDeque<ClearOutcome>>,
    trace: Option<Arc<Mutex<Vec<&'static str>>>>,
}

impl RecordingClearer {
    fn new(clock: Arc<SharedFakeClock>) -> Arc<Self> {
        Arc::new(Self {
            clock,
            calls: Mutex::new(Vec::new()),
            in_flight_now: Arc::new(AtomicUsize::new(0)),
            max_concurrent: Arc::new(AtomicUsize::new(0)),
            gates: Mutex::new(VecDeque::new()),
            immediate_outcomes: Mutex::new(VecDeque::new()),
            trace: None,
        })
    }

    fn with_trace(clock: Arc<SharedFakeClock>, trace: Arc<Mutex<Vec<&'static str>>>) -> Arc<Self> {
        Arc::new(Self {
            clock,
            calls: Mutex::new(Vec::new()),
            in_flight_now: Arc::new(AtomicUsize::new(0)),
            max_concurrent: Arc::new(AtomicUsize::new(0)),
            gates: Mutex::new(VecDeque::new()),
            immediate_outcomes: Mutex::new(VecDeque::new()),
            trace: Some(trace),
        })
    }

    fn push_manual_gate(&self) -> oneshot::Sender<ClearOutcome> {
        let (tx, rx) = oneshot::channel();
        self.gates.lock().expect("gates mutex").push_back(rx);
        tx
    }

    fn push_outcome(&self, outcome: ClearOutcome) {
        self.immediate_outcomes
            .lock()
            .expect("outcomes mutex")
            .push_back(outcome);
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
        if let Some(trace) = &self.trace {
            trace.lock().expect("trace mutex").push("clear_started");
        }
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
        let immediate = self
            .immediate_outcomes
            .lock()
            .expect("outcomes mutex")
            .pop_front();
        let trace = self.trace.clone();
        Box::pin(async move {
            let outcome = match gate {
                Some(rx) => rx.await.unwrap_or(ClearOutcome::Completed),
                None => immediate.unwrap_or(ClearOutcome::Completed),
            };
            if let Some(trace) = &trace {
                trace.lock().expect("trace mutex").push("clear_completed");
            }
            in_flight.fetch_sub(1, Ordering::SeqCst);
            outcome
        })
    }
}

struct FakeSampler {
    samples: Mutex<VecDeque<ClearMemorySnapshot>>,
    fallback: ClearMemorySnapshot,
    sample_count: AtomicUsize,
    trace: Option<Arc<Mutex<Vec<&'static str>>>>,
}

impl FakeSampler {
    fn new(samples: impl IntoIterator<Item = ClearMemorySnapshot>) -> Arc<Self> {
        Arc::new(Self {
            samples: Mutex::new(samples.into_iter().collect()),
            fallback: ClearMemorySnapshot::unavailable(),
            sample_count: AtomicUsize::new(0),
            trace: None,
        })
    }

    fn with_trace(
        samples: impl IntoIterator<Item = ClearMemorySnapshot>,
        trace: Arc<Mutex<Vec<&'static str>>>,
    ) -> Arc<Self> {
        Arc::new(Self {
            samples: Mutex::new(samples.into_iter().collect()),
            fallback: ClearMemorySnapshot::unavailable(),
            sample_count: AtomicUsize::new(0),
            trace: Some(trace),
        })
    }

    fn unavailable() -> Arc<Self> {
        Self::new([])
    }

    fn sample_count(&self) -> usize {
        self.sample_count.load(Ordering::SeqCst)
    }
}

impl MemoryCacheSampler for FakeSampler {
    fn sample(&self) -> ClearMemorySnapshot {
        let index = self.sample_count.fetch_add(1, Ordering::SeqCst);
        if let Some(trace) = &self.trace {
            trace
                .lock()
                .expect("trace mutex")
                .push(if index.is_multiple_of(2) {
                    "sample_before"
                } else {
                    "sample_after"
                });
        }
        self.samples
            .lock()
            .expect("fake sampler mutex")
            .pop_front()
            .unwrap_or(self.fallback)
    }
}

fn native_footprint_snapshot(native_bytes: u64) -> ClearMemorySnapshot {
    ClearMemorySnapshot {
        native_app_process: ScopedMemoryReading::available(
            NATIVE_PROCESS_SCOPE,
            "proc_pid_rusage",
            METRIC_PHYS_FOOTPRINT,
            UNITS_BYTES,
            native_bytes,
        ),
        webkit_webcontent_gpu: ScopedMemoryReading::unavailable(WEBKIT_PROCESS_SCOPE),
    }
}

fn field<'a>(event: &'a DiagnosticEvent, key: &str) -> &'a DiagnosticValue {
    event
        .fields
        .iter()
        .find(|field| field.key == key)
        .map(|field| &field.value)
        .unwrap_or_else(|| panic!("missing field {key} in {:?}", event.fields))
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
async fn fires_at_exact_900_seconds_and_not_at_899_seconds() {
    let t0 = 1_700_000_000_000_u64;
    let clock = SharedFakeClock::new(t0);
    let clearer = RecordingClearer::new(Arc::clone(&clock));
    let sampler = FakeSampler::new([
        native_footprint_snapshot(200_000_000),
        native_footprint_snapshot(185_000_000),
    ]);
    let tracker = Arc::new(WebKitMemoryCacheTracker::new(CLEAR_INTERVAL));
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
        Arc::clone(&sampler),
        Arc::clone(&tracker),
        move |event| diag_sink.lock().expect("diag mutex").push(event),
    ));

    settle_scheduler().await;
    assert_eq!(clock.active_timer_count(), 1);

    clock.advance(Duration::from_secs(899));
    settle_scheduler().await;
    assert!(clearer.calls().is_empty(), "must not fire at 899s");
    assert!(diagnostics.lock().unwrap().is_empty());
    assert_eq!(sampler.sample_count(), 0);

    clock.advance(Duration::from_secs(1));
    settle_scheduler().await;
    let calls = clearer.calls();
    assert_eq!(calls.len(), 1, "must fire at exactly 900s (15 minutes)");
    assert_eq!(calls[0].started_at_ms, t0 + 900_000);
    assert_eq!(calls[0].data_types, vec![WK_WEBSITE_DATA_TYPE_MEMORY_CACHE]);
    assert_eq!(sampler.sample_count(), 2);

    let events = diagnostics.lock().unwrap().clone();
    assert_eq!(events.len(), 1);
    let event = &events[0];
    assert_eq!(event.source, "desktop.webkit_memory_cache");
    assert_eq!(event.stage, "clear_completed");
    assert_eq!(
        field(event, "outcome"),
        &DiagnosticValue::Token("completed")
    );
    assert_eq!(
        field(event, "completed_at_ms"),
        &DiagnosticValue::Milliseconds(t0 + 900_000)
    );
    assert_eq!(
        field(event, "counting_period"),
        &DiagnosticValue::Token(COUNTING_PERIOD_SINCE_APP_LAUNCH)
    );
    assert_eq!(field(event, "attempts"), &DiagnosticValue::Count(1));
    assert_eq!(field(event, "successes"), &DiagnosticValue::Count(1));
    assert_eq!(field(event, "failures"), &DiagnosticValue::Count(0));
    assert_eq!(
        field(event, "native_before_bytes"),
        &DiagnosticValue::Count(200_000_000)
    );
    assert_eq!(
        field(event, "native_after_bytes"),
        &DiagnosticValue::Count(185_000_000)
    );
    assert_eq!(
        field(event, "native_observed_memory_released_bytes"),
        &DiagnosticValue::SignedCount(15_000_000)
    );
    assert_eq!(
        field(event, "webkit_observed_memory_released_bytes"),
        &DiagnosticValue::Token("unavailable")
    );

    let _ = settings_tx;
    let _ = shutdown_tx.send(true);
    task.await.unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn repeats_every_15_minutes_and_records_completion_timestamps() {
    let t0 = 1_700_000_000_000_u64;
    let clock = SharedFakeClock::new(t0);
    let clearer = RecordingClearer::new(Arc::clone(&clock));
    let sampler = FakeSampler::unavailable();
    let tracker = Arc::new(WebKitMemoryCacheTracker::new(CLEAR_INTERVAL));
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
        Arc::clone(&sampler),
        Arc::clone(&tracker),
        move |event| diag_sink.lock().expect("diag mutex").push(event),
    ));

    settle_scheduler().await;
    for tick in 1..=3_u64 {
        clock.advance(Duration::from_secs(899));
        settle_scheduler().await;
        assert_eq!(clearer.calls().len(), (tick - 1) as usize);

        clock.advance(Duration::from_secs(1));
        settle_scheduler().await;
        assert_eq!(clearer.calls().len(), tick as usize);
        assert_eq!(clock.active_timer_count(), 1);
    }

    let started_times: Vec<u64> = clearer.calls().iter().map(|c| c.started_at_ms).collect();
    assert_eq!(
        started_times,
        vec![t0 + 900_000, t0 + 1_800_000, t0 + 2_700_000]
    );
    assert_eq!(diagnostics.lock().unwrap().len(), 3);
    let stats = tracker.snapshot();
    assert_eq!(stats.attempts, 3);
    assert_eq!(stats.successes, 3);
    assert_eq!(stats.failures, 0);

    let _ = shutdown_tx.send(true);
    task.await.unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn disabling_cancels_pending_timer_and_reenabling_starts_fresh_15_minute_interval() {
    let t0 = 1_700_000_000_000_u64;
    let clock = SharedFakeClock::new(t0);
    let clearer = RecordingClearer::new(Arc::clone(&clock));
    let sampler = FakeSampler::unavailable();
    let tracker = Arc::new(WebKitMemoryCacheTracker::new(CLEAR_INTERVAL));

    let (settings_tx, settings_rx) = watch::channel(default_enabled_settings(true));
    let (shutdown_tx, shutdown_rx) = watch::channel(false);

    let task = tokio::spawn(run_scheduler(
        settings_rx,
        shutdown_rx,
        CLEAR_INTERVAL,
        Arc::clone(&clock),
        Arc::clone(&clearer),
        sampler,
        tracker,
        |_| {},
    ));

    settle_scheduler().await;
    assert_eq!(clock.active_timer_count(), 1);

    // Advance halfway through the first 15-minute window, then disable.
    clock.advance(Duration::from_secs(450));
    settle_scheduler().await;
    settings_tx.send_replace(default_enabled_settings(false));
    settle_scheduler().await;
    assert_eq!(clock.active_timer_count(), 0, "disable must cancel timer");

    // Advance well past the original 900s deadline while disabled.
    clock.advance(Duration::from_secs(1800));
    settle_scheduler().await;
    assert!(clearer.calls().is_empty(), "disabled timer must never fire");

    // Re-enable at t = 2250s; fresh 900s interval must fire at t = 3150s.
    settings_tx.send_replace(default_enabled_settings(true));
    settle_scheduler().await;
    assert_eq!(clock.active_timer_count(), 1);

    clock.advance(Duration::from_secs(899));
    settle_scheduler().await;
    assert!(
        clearer.calls().is_empty(),
        "re-enabled interval must not fire at 899s"
    );

    clock.advance(Duration::from_secs(1));
    settle_scheduler().await;
    let calls = clearer.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].started_at_ms, t0 + 3_150_000);

    let _ = shutdown_tx.send(true);
    task.await.unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn unrelated_settings_changes_do_not_reset_or_duplicate_timer() {
    let t0 = 1_700_000_000_000_u64;
    let clock = SharedFakeClock::new(t0);
    let clearer = RecordingClearer::new(Arc::clone(&clock));
    let sampler = FakeSampler::unavailable();
    let tracker = Arc::new(WebKitMemoryCacheTracker::new(CLEAR_INTERVAL));

    let (settings_tx, settings_rx) = watch::channel(default_enabled_settings(true));
    let (shutdown_tx, shutdown_rx) = watch::channel(false);

    let task = tokio::spawn(run_scheduler(
        settings_rx,
        shutdown_rx,
        CLEAR_INTERVAL,
        Arc::clone(&clock),
        Arc::clone(&clearer),
        sampler,
        tracker,
        |_| {},
    ));

    settle_scheduler().await;
    clock.advance(Duration::from_secs(450));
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

    // Original 900s deadline still applies (450s remaining).
    clock.advance(Duration::from_secs(450));
    settle_scheduler().await;
    assert_eq!(clearer.calls().len(), 1);
    assert_eq!(clearer.calls()[0].started_at_ms, t0 + 900_000);

    let _ = shutdown_tx.send(true);
    task.await.unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn overlapping_tick_while_clear_is_in_flight_is_skipped_not_queued() {
    let t0 = 1_700_000_000_000_u64;
    let clock = SharedFakeClock::new(t0);
    let trace = Arc::new(Mutex::new(Vec::<&'static str>::new()));
    let clearer = RecordingClearer::with_trace(Arc::clone(&clock), Arc::clone(&trace));
    let first_clear_gate = clearer.push_manual_gate();
    let sampler = FakeSampler::with_trace(
        [
            native_footprint_snapshot(120_000),
            native_footprint_snapshot(90_000),
            native_footprint_snapshot(95_000),
            native_footprint_snapshot(95_000),
        ],
        Arc::clone(&trace),
    );
    let tracker = Arc::new(WebKitMemoryCacheTracker::new(CLEAR_INTERVAL));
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
        Arc::clone(&sampler),
        Arc::clone(&tracker),
        move |event| diag_sink.lock().expect("diag mutex").push(event),
    ));

    settle_scheduler().await;

    // Tick 1 at 900s starts clear #1, which stays in flight.
    clock.advance(Duration::from_secs(900));
    settle_scheduler().await;
    assert_eq!(clearer.calls().len(), 1);
    assert!(diagnostics.lock().unwrap().is_empty());
    assert_eq!(
        trace.lock().unwrap().as_slice(),
        ["sample_before", "clear_started"],
        "before sample must precede clear start, and after sample must wait for completion callback"
    );

    // Tick 2 at 1800s arrives while clear #1 is still running -> skipped!
    clock.advance(Duration::from_secs(900));
    settle_scheduler().await;
    assert_eq!(
        clearer.calls().len(),
        1,
        "overlapping tick must not start a second clear"
    );
    assert_eq!(
        sampler.sample_count(),
        1,
        "skipped overlapping tick must not sample again"
    );

    // Clear #1 completes at t = 1900s -> no queued catch-up clear starts.
    clock.advance(Duration::from_secs(100));
    let _ = first_clear_gate.send(ClearOutcome::Completed);
    settle_scheduler().await;
    assert_eq!(
        clearer.calls().len(),
        1,
        "skipped tick must not be queued after in-flight clear completes"
    );
    assert_eq!(
        trace.lock().unwrap().as_slice(),
        [
            "sample_before",
            "clear_started",
            "clear_completed",
            "sample_after"
        ]
    );
    let events = diagnostics.lock().unwrap().clone();
    assert_eq!(events.len(), 1);
    assert_eq!(
        field(&events[0], "completed_at_ms"),
        &DiagnosticValue::Milliseconds(t0 + 1_900_000)
    );
    assert_eq!(tracker.snapshot().attempts, 1);

    // Next clear runs on the next 15-minute tick at t = 2700s (800s later).
    clock.advance(Duration::from_secs(799));
    settle_scheduler().await;
    assert_eq!(clearer.calls().len(), 1);

    clock.advance(Duration::from_secs(1));
    settle_scheduler().await;
    assert_eq!(clearer.calls().len(), 2);
    assert_eq!(clearer.calls()[1].started_at_ms, t0 + 2_700_000);
    assert_eq!(clearer.max_concurrent(), 1);
    assert_eq!(tracker.snapshot().attempts, 2);
    assert_eq!(tracker.snapshot().successes, 2);

    let _ = shutdown_tx.send(true);
    task.await.unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn saved_disabled_clear_memory_cache_hourly_preference_stays_disabled_until_reenabled() {
    let t0 = 1_700_000_000_000_u64;
    let clock = SharedFakeClock::new(t0);
    let clearer = RecordingClearer::new(Arc::clone(&clock));
    let sampler = FakeSampler::unavailable();
    let tracker = Arc::new(WebKitMemoryCacheTracker::new(CLEAR_INTERVAL));

    // Deserialize an existing install's persisted settings carrying the legacy
    // `clear_memory_cache_hourly: false` opt-out.
    let saved_values: SettingsValues = serde_json::from_str(
        r#"{
            "locale": {"language_tag": null, "text_direction": "auto"},
            "appearance": {"theme": "system"},
            "typography": {"font": "system", "emoji": "system", "density": "comfortable"},
            "keyboard": {"composer_send_shortcut": "enter"},
            "webview": {"clear_memory_cache_hourly": false}
        }"#,
    )
    .expect("saved settings with clear_memory_cache_hourly=false should deserialize");
    assert!(!saved_values.webview.clear_memory_cache_hourly);

    let initial = AppSettingsValues {
        webview: saved_values.webview,
        ..Default::default()
    };

    let (settings_tx, settings_rx) = watch::channel(initial);
    let (shutdown_tx, shutdown_rx) = watch::channel(false);

    let task = tokio::spawn(run_scheduler(
        settings_rx,
        shutdown_rx,
        CLEAR_INTERVAL,
        Arc::clone(&clock),
        Arc::clone(&clearer),
        sampler,
        Arc::clone(&tracker),
        |_| {},
    ));

    settle_scheduler().await;
    assert_eq!(clock.active_timer_count(), 0);
    clock.advance(Duration::from_secs(3600));
    settle_scheduler().await;
    assert!(
        clearer.calls().is_empty(),
        "saved disabled preference must stay disabled across multiple 15-minute intervals"
    );
    assert_eq!(tracker.snapshot().attempts, 0);

    settings_tx.send_replace(default_enabled_settings(true));
    settle_scheduler().await;
    assert_eq!(clock.active_timer_count(), 1);

    clock.advance(Duration::from_secs(899));
    settle_scheduler().await;
    assert!(clearer.calls().is_empty());

    clock.advance(Duration::from_secs(1));
    settle_scheduler().await;
    assert_eq!(clearer.calls().len(), 1);
    assert_eq!(clearer.calls()[0].started_at_ms, t0 + 4_500_000);

    let _ = shutdown_tx.send(true);
    task.await.unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn cumulative_counters_stay_accurate_across_failures_and_event_buffer_eviction() {
    let t0 = 1_700_000_000_000_u64;
    let clock = SharedFakeClock::new(t0);
    let clearer = RecordingClearer::new(Arc::clone(&clock));
    clearer.push_outcome(ClearOutcome::Completed);
    clearer.push_outcome(ClearOutcome::WebviewUnavailable);
    clearer.push_outcome(ClearOutcome::DispatchFailed);
    clearer.push_outcome(ClearOutcome::InvalidDataTypes);
    clearer.push_outcome(ClearOutcome::Completed);

    let sampler = FakeSampler::new([
        // Run 1: decrease
        native_footprint_snapshot(500_000),
        native_footprint_snapshot(400_000),
        // Run 2: WebviewUnavailable
        native_footprint_snapshot(410_000),
        native_footprint_snapshot(410_000),
        // Run 3: DispatchFailed
        native_footprint_snapshot(420_000),
        native_footprint_snapshot(430_000),
        // Run 4: InvalidDataTypes
        native_footprint_snapshot(430_000),
        native_footprint_snapshot(430_000),
        // Run 5: growth (before < after -> negative observed released bytes)
        native_footprint_snapshot(440_000),
        native_footprint_snapshot(495_000),
    ]);
    let tracker = Arc::new(WebKitMemoryCacheTracker::new(CLEAR_INTERVAL));
    // Intentionally tiny ring buffer (capacity 2) so earlier clears are evicted.
    let small_buffer = Arc::new(DiagnosticBuffer::new(2));
    let buffer_for_sink = Arc::clone(&small_buffer);
    let clock_for_sink = Arc::clone(&clock);

    let (_settings_tx, settings_rx) = watch::channel(default_enabled_settings(true));
    let (shutdown_tx, shutdown_rx) = watch::channel(false);

    let task = tokio::spawn(run_scheduler(
        settings_rx,
        shutdown_rx,
        CLEAR_INTERVAL,
        Arc::clone(&clock),
        Arc::clone(&clearer),
        sampler,
        Arc::clone(&tracker),
        move |event| buffer_for_sink.record_at(clock_for_sink.now_epoch_ms(), event),
    ));

    settle_scheduler().await;
    for _ in 0..5 {
        clock.advance(CLEAR_INTERVAL);
        settle_scheduler().await;
    }

    // Flood the bounded diagnostic ring with unrelated events so EVERY
    // `clear_completed` event is evicted from the ring.
    for index in 0..10_u64 {
        small_buffer.record_at(
            t0 + 10_000_000 + index,
            DiagnosticEvent::new(DiagnosticLevel::Info, "test.noise", "evict"),
        );
    }

    let ring_snapshot = small_buffer.snapshot();
    assert!(ring_snapshot.dropped_records >= 13);
    assert!(
        ring_snapshot
            .records
            .iter()
            .all(|record| record.event.source != "desktop.webkit_memory_cache"),
        "all per-run clear events should have been evicted from the bounded ring"
    );

    // Export-time summary built from `tracker` retains exact cumulative counts
    // and the latest observation independently of ring eviction.
    let stats = tracker.snapshot();
    assert_eq!(stats.counting_period, COUNTING_PERIOD_SINCE_APP_LAUNCH);
    assert_eq!(stats.interval_secs, 900);
    assert_eq!(stats.attempts, 5);
    assert_eq!(stats.successes, 2);
    assert_eq!(stats.failures, 3);

    let summary = summary_diagnostic_event(&stats);
    assert_eq!(summary.source, "desktop.webkit_memory_cache");
    assert_eq!(summary.stage, "summary");
    assert_eq!(
        field(&summary, "counting_period"),
        &DiagnosticValue::Token("since_app_launch")
    );
    assert_eq!(
        field(&summary, "interval_secs"),
        &DiagnosticValue::Count(900)
    );
    assert_eq!(field(&summary, "attempts"), &DiagnosticValue::Count(5));
    assert_eq!(field(&summary, "successes"), &DiagnosticValue::Count(2));
    assert_eq!(field(&summary, "failures"), &DiagnosticValue::Count(3));
    assert_eq!(
        field(&summary, "last_outcome"),
        &DiagnosticValue::Token("completed")
    );
    assert_eq!(
        field(&summary, "last_completed_at_ms"),
        &DiagnosticValue::Milliseconds(t0 + 5 * 900_000)
    );
    assert_eq!(
        field(&summary, "native_before_bytes"),
        &DiagnosticValue::Count(440_000)
    );
    assert_eq!(
        field(&summary, "native_after_bytes"),
        &DiagnosticValue::Count(495_000)
    );
    assert_eq!(
        field(&summary, "native_observed_memory_released_bytes"),
        &DiagnosticValue::SignedCount(-55_000)
    );

    let _ = shutdown_tx.send(true);
    task.await.unwrap();
}

#[test]
fn memory_comparison_handles_decrease_zero_growth_unavailable_and_incomparable_samples() {
    // 1. Decrease (positive observed memory released) and separate WebKit growth.
    let decrease_and_growth = MemoryClearComparison::from_samples(
        ClearMemorySnapshot {
            native_app_process: ScopedMemoryReading::available(
                NATIVE_PROCESS_SCOPE,
                "proc_pid_rusage",
                METRIC_PHYS_FOOTPRINT,
                UNITS_BYTES,
                100_000,
            ),
            webkit_webcontent_gpu: ScopedMemoryReading::available(
                WEBKIT_PROCESS_SCOPE,
                "fake_webkit_sampler",
                METRIC_PHYS_FOOTPRINT,
                UNITS_BYTES,
                300_000,
            ),
        },
        ClearMemorySnapshot {
            native_app_process: ScopedMemoryReading::available(
                NATIVE_PROCESS_SCOPE,
                "proc_pid_rusage",
                METRIC_PHYS_FOOTPRINT,
                UNITS_BYTES,
                80_000,
            ),
            webkit_webcontent_gpu: ScopedMemoryReading::available(
                WEBKIT_PROCESS_SCOPE,
                "fake_webkit_sampler",
                METRIC_PHYS_FOOTPRINT,
                UNITS_BYTES,
                350_000,
            ),
        },
    );
    assert_eq!(
        decrease_and_growth.native_app_process.delta_status,
        MemoryDeltaStatus::Available
    );
    assert_eq!(
        decrease_and_growth
            .native_app_process
            .observed_released_bytes,
        Some(20_000)
    );
    assert_eq!(
        decrease_and_growth.webkit_webcontent_gpu.delta_status,
        MemoryDeltaStatus::Available
    );
    assert_eq!(
        decrease_and_growth
            .webkit_webcontent_gpu
            .observed_released_bytes,
        Some(-50_000)
    );

    // 2. Zero change preserved as measured 0, never unavailable.
    let zero_change = ScopedMemoryComparison::from_pair(
        ScopedMemoryReading::available(
            NATIVE_PROCESS_SCOPE,
            "proc_pid_rusage",
            METRIC_PHYS_FOOTPRINT,
            UNITS_BYTES,
            64_000,
        ),
        ScopedMemoryReading::available(
            NATIVE_PROCESS_SCOPE,
            "proc_pid_rusage",
            METRIC_PHYS_FOOTPRINT,
            UNITS_BYTES,
            64_000,
        ),
    );
    assert_eq!(zero_change.delta_status, MemoryDeltaStatus::Available);
    assert_eq!(zero_change.observed_released_bytes, Some(0));

    // 3. One side unavailable/failed -> delta unavailable, never fabricated zero.
    let missing_after = ScopedMemoryComparison::from_pair(
        ScopedMemoryReading::available(
            NATIVE_PROCESS_SCOPE,
            "proc_pid_rusage",
            METRIC_PHYS_FOOTPRINT,
            UNITS_BYTES,
            64_000,
        ),
        ScopedMemoryReading::failed(
            NATIVE_PROCESS_SCOPE,
            "proc_pid_rusage",
            METRIC_PHYS_FOOTPRINT,
            UNITS_BYTES,
        ),
    );
    assert_eq!(missing_after.before_bytes, Some(64_000));
    assert_eq!(missing_after.after_bytes, None);
    assert_eq!(missing_after.delta_status, MemoryDeltaStatus::Unavailable);
    assert_eq!(missing_after.observed_released_bytes, None);

    // 4. Mismatched metric between before and after -> incomparable, delta unavailable.
    let mismatched_metric = ScopedMemoryComparison::from_pair(
        ScopedMemoryReading::available(
            NATIVE_PROCESS_SCOPE,
            "proc_pid_rusage",
            METRIC_PHYS_FOOTPRINT,
            UNITS_BYTES,
            100_000,
        ),
        ScopedMemoryReading::available(
            NATIVE_PROCESS_SCOPE,
            "proc_pid_rusage",
            "resident_size",
            UNITS_BYTES,
            90_000,
        ),
    );
    assert_eq!(mismatched_metric.metric, TOKEN_INCOMPARABLE);
    assert_eq!(
        mismatched_metric.delta_status,
        MemoryDeltaStatus::Incomparable
    );
    assert_eq!(mismatched_metric.observed_released_bytes, None);

    // Verify formatting of incomparable/unavailable deltas.
    let stats = WebKitMemoryCacheStatsSnapshot {
        counting_period: COUNTING_PERIOD_SINCE_APP_LAUNCH,
        interval_secs: 900,
        attempts: 1,
        successes: 1,
        failures: 0,
        last_run: None,
    };
    let event = completion_diagnostic_event(
        ClearOutcome::Completed,
        1_700_000_900_000,
        &MemoryClearComparison {
            native_app_process: mismatched_metric,
            webkit_webcontent_gpu: ScopedMemoryComparison::unavailable(WEBKIT_PROCESS_SCOPE),
        },
        &stats,
    );
    let formatted = koushi_diagnostics::format_event(&event);
    assert!(formatted.contains("native_delta_status=incomparable"));
    assert!(formatted.contains("native_observed_memory_released_bytes=unavailable"));
    assert!(formatted.contains("webkit_process_scope=webkit_webcontent_gpu_processes"));
    assert!(formatted.contains("webkit_delta_status=unavailable"));
    assert!(formatted.contains("webkit_observed_memory_released_bytes=unavailable"));
}

#[test]
fn system_sampler_measures_native_app_process_and_marks_webkit_unavailable() {
    let sample = SystemMemoryCacheSampler.sample();
    assert_eq!(
        sample.native_app_process.process_scope,
        NATIVE_PROCESS_SCOPE
    );
    assert_eq!(sample.native_app_process.source, "proc_pid_rusage");
    assert_eq!(sample.native_app_process.metric, METRIC_PHYS_FOOTPRINT);
    assert_eq!(sample.native_app_process.units, UNITS_BYTES);
    assert_eq!(
        sample.native_app_process.status,
        MemorySampleStatus::Available
    );
    assert!(
        sample
            .native_app_process
            .value_bytes
            .is_some_and(|bytes| bytes > 0)
    );

    // WebKit WebContent/GPU XPC helpers are not safely attributable without
    // private SPI and must be reported explicitly unavailable.
    assert_eq!(
        sample.webkit_webcontent_gpu.process_scope,
        WEBKIT_PROCESS_SCOPE
    );
    assert_eq!(sample.webkit_webcontent_gpu.source, TOKEN_UNAVAILABLE);
    assert_eq!(sample.webkit_webcontent_gpu.metric, TOKEN_UNAVAILABLE);
    assert_eq!(sample.webkit_webcontent_gpu.units, UNITS_BYTES);
    assert_eq!(
        sample.webkit_webcontent_gpu.status,
        MemorySampleStatus::Unavailable
    );
    assert_eq!(sample.webkit_webcontent_gpu.value_bytes, None);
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
fn completion_and_summary_diagnostic_events_are_content_free_and_label_scope_units_and_timing() {
    let comparison = MemoryClearComparison::from_samples(
        native_footprint_snapshot(120_000),
        native_footprint_snapshot(100_000),
    );
    let stats = WebKitMemoryCacheStatsSnapshot {
        counting_period: COUNTING_PERIOD_SINCE_APP_LAUNCH,
        interval_secs: 900,
        attempts: 3,
        successes: 2,
        failures: 1,
        last_run: Some(ClearRunRecord {
            outcome: ClearOutcome::Completed,
            completed_at_ms: 1_700_000_900_000,
            memory: comparison,
        }),
    };
    let completion = completion_diagnostic_event(
        ClearOutcome::Completed,
        1_700_000_900_000,
        &comparison,
        &stats,
    );
    let completion_line = koushi_diagnostics::format_event(&completion);
    for expected in [
        "stage=clear_completed",
        "outcome=completed",
        "completed_at_ms=1700000900000",
        "counting_period=since_app_launch",
        "attempts=3",
        "successes=2",
        "failures=1",
        "sample_timing=before_clear_and_after_completion_callback",
        "delta_definition=observed_before_minus_after_not_exact_cache_bytes",
        "native_process_scope=native_app_process_only",
        "native_source=proc_pid_rusage",
        "native_metric=phys_footprint",
        "native_units=bytes",
        "native_before_bytes=120000",
        "native_after_bytes=100000",
        "native_delta_status=available",
        "native_observed_memory_released_bytes=20000",
        "webkit_process_scope=webkit_webcontent_gpu_processes",
        "webkit_source=unavailable",
        "webkit_metric=unavailable",
        "webkit_units=bytes",
        "webkit_before_bytes=unavailable",
        "webkit_after_bytes=unavailable",
        "webkit_delta_status=unavailable",
        "webkit_observed_memory_released_bytes=unavailable",
    ] {
        assert!(
            completion_line.contains(expected),
            "missing `{expected}` in `{completion_line}`"
        );
    }

    let summary = summary_diagnostic_event(&stats);
    let summary_line = koushi_diagnostics::format_event(&summary);
    assert!(summary_line.contains("stage=summary"));
    assert!(summary_line.contains("counting_period=since_app_launch"));
    assert!(summary_line.contains("interval_secs=900"));
    assert!(summary_line.contains("last_outcome=completed"));
    assert!(summary_line.contains("last_completed_at_ms=1700000900000"));
    assert!(summary_line.contains("native_observed_memory_released_bytes=20000"));

    // Privacy check: only typed, closed fields exist.
    for event in [&completion, &summary] {
        let serialized = serde_json::to_string(event).unwrap();
        for forbidden in [
            "!room:synthetic.invalid",
            "@user:synthetic.invalid",
            "$event:synthetic.invalid",
            "/Users/alice/private",
            "secret message",
        ] {
            assert!(!serialized.contains(forbidden));
        }
    }
}

#[test]
fn summary_before_any_run_labels_period_zero_counts_and_unavailable_samples() {
    let tracker = WebKitMemoryCacheTracker::new(CLEAR_INTERVAL);
    let summary = summary_diagnostic_event(&tracker.snapshot());
    assert_eq!(
        field(&summary, "counting_period"),
        &DiagnosticValue::Token("since_app_launch")
    );
    assert_eq!(field(&summary, "attempts"), &DiagnosticValue::Count(0));
    assert_eq!(field(&summary, "successes"), &DiagnosticValue::Count(0));
    assert_eq!(field(&summary, "failures"), &DiagnosticValue::Count(0));
    assert_eq!(
        field(&summary, "last_outcome"),
        &DiagnosticValue::Token("none")
    );
    assert_eq!(
        field(&summary, "last_completed_at_ms"),
        &DiagnosticValue::Token("unavailable")
    );
    assert_eq!(
        field(&summary, "native_before_bytes"),
        &DiagnosticValue::Token("unavailable")
    );
    assert_eq!(
        field(&summary, "native_observed_memory_released_bytes"),
        &DiagnosticValue::Token("unavailable")
    );
    assert_eq!(
        field(&summary, "webkit_observed_memory_released_bytes"),
        &DiagnosticValue::Token("unavailable")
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

    let mut dropped_immediately = Box::pin(dispatch_clear_with_channel(|_slot| Ok::<(), ()>(())));
    assert_eq!(
        dropped_immediately.as_mut().poll(&mut cx),
        Poll::Ready(ClearOutcome::WebviewUnavailable),
        "dropping the dispatch slot without completing must resolve immediately to WebviewUnavailable"
    );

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

    let mut failed_dispatch = Box::pin(dispatch_clear_with_channel(|_slot| Err::<(), ()>(())));
    assert_eq!(
        failed_dispatch.as_mut().poll(&mut cx),
        Poll::Ready(ClearOutcome::DispatchFailed)
    );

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
    let sampler = FakeSampler::unavailable();
    let tracker = Arc::new(WebKitMemoryCacheTracker::new(CLEAR_INTERVAL));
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
        sampler,
        Arc::clone(&tracker),
        move |event| diag_sink.lock().expect("diag mutex").push(event),
    ));

    settle_scheduler().await;

    // Trigger a clear that remains blocked on `in_flight_gate`.
    clock.advance(CLEAR_INTERVAL);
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
    assert_eq!(tracker.snapshot().attempts, 0);
}
