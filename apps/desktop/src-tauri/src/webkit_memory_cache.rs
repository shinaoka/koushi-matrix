//! Periodic clearing of WebKit's in-memory website cache on macOS (#2394, #2466).
//!
//! When enabled (`SettingsValues.webview.clear_memory_cache_hourly`, default on;
//! persisted key name kept for compatibility with existing installs), runs the
//! first clear 15 minutes after startup (or 15 minutes after re-enabling) and
//! repeats every 15 minutes without overlapping in-flight runs. Clears only
//! `WKWebsiteDataTypeMemoryCache` on the `WKWebsiteDataStore` owned by the main
//! `WKWebView`, leaving cookies, disk caches, website storage, credentials, and
//! Matrix media untouched.
//!
//! Each settled clear captures comparable memory samples immediately before
//! starting the clear and immediately after the completion callback resolves,
//! updates eviction-independent cumulative counters (`since_app_launch`), and
//! emits a content-free diagnostic event carrying timestamp, outcome, and
//! observed before/after memory changes.
//!
//! Process-scope note:
//! - Native desktop process memory is sampled with `proc_pid_rusage`
//!   (`ri_phys_footprint`, in bytes) and covers the host app process only.
//! - WebKit WebContent/GPU XPC helper processes (`com.apple.WebKit.WebContent`,
//!   `com.apple.WebKit.GPU`) are `launchd`-parented on macOS and `WKWebView` /
//!   `WKWebsiteDataStore` expose no public API for their PIDs or footprints.
//!   Without private Apple SPI (`_webProcessIdentifier`,
//!   `responsibility_get_pid_responsible_for_pid`), those helper processes
//!   cannot be safely attributed to this app, so production reports WebKit
//!   WebContent/GPU measurements as `unavailable` rather than guessing.

use std::{
    future::Future,
    pin::Pin,
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use koushi_diagnostics::{DiagnosticEvent, DiagnosticField, DiagnosticLevel};
use koushi_state::AppSettingsValues;
use objc2::rc::Retained;
use objc2_foundation::{NSDate, NSSet, NSString};
use objc2_web_kit::{WKWebView, WKWebsiteDataTypeMemoryCache};
use tauri::{AppHandle, Manager};
use tokio::sync::watch;

/// Production clearing interval: 15 minutes (900 seconds).
pub(crate) const CLEAR_INTERVAL: Duration = Duration::from_secs(15 * 60);

/// Exact WebKit website data type identifier selected for clearing.
pub(crate) const WK_WEBSITE_DATA_TYPE_MEMORY_CACHE: &str = "WKWebsiteDataTypeMemoryCache";

/// Counting period token for cumulative clear counters.
pub(crate) const COUNTING_PERIOD_SINCE_APP_LAUNCH: &str = "since_app_launch";

/// Closed token naming the native host app process memory scope.
pub(crate) const NATIVE_PROCESS_SCOPE: &str = "native_app_process_only";

/// Closed token naming the WebKit WebContent/GPU XPC helper process scope.
pub(crate) const WEBKIT_PROCESS_SCOPE: &str = "webkit_webcontent_gpu_processes";

/// Closed token describing when before/after memory samples are captured.
pub(crate) const SAMPLE_TIMING_BEFORE_AND_AFTER_CALLBACK: &str =
    "before_clear_and_after_completion_callback";

/// Closed token clarifying that reported deltas are observed before-minus-after
/// changes that concurrent activity can move, not exact cache bytes freed.
pub(crate) const DELTA_DEFINITION_OBSERVED_BEFORE_MINUS_AFTER: &str =
    "observed_before_minus_after_not_exact_cache_bytes";

pub(crate) const UNITS_BYTES: &str = "bytes";
pub(crate) const METRIC_PHYS_FOOTPRINT: &str = "phys_footprint";
pub(crate) const TOKEN_AVAILABLE: &str = "available";
pub(crate) const TOKEN_UNAVAILABLE: &str = "unavailable";
pub(crate) const TOKEN_FAILED: &str = "failed";
pub(crate) const TOKEN_INCOMPARABLE: &str = "incomparable";
pub(crate) const TOKEN_NONE: &str = "none";

const SELECTED_DATA_TYPES: &[&str] = &[WK_WEBSITE_DATA_TYPE_MEMORY_CACHE];

#[cfg(debug_assertions)]
const QA_INTERVAL_SECS_ENV: &str = "KOUSHI_QA_WEBKIT_MEMORY_CACHE_INTERVAL_SECS";

#[cfg(debug_assertions)]
fn effective_clear_interval() -> Duration {
    qa_interval_override_from_value(std::env::var(QA_INTERVAL_SECS_ENV).ok().as_deref())
        .unwrap_or(CLEAR_INTERVAL)
}

#[cfg(not(debug_assertions))]
fn effective_clear_interval() -> Duration {
    CLEAR_INTERVAL
}

#[cfg(any(debug_assertions, test))]
fn qa_interval_override_from_value(value: Option<&str>) -> Option<Duration> {
    let secs = value?.trim().parse::<u64>().ok()?;
    (secs > 0).then(|| Duration::from_secs(secs))
}

/// Result of one attempt to clear `WKWebsiteDataTypeMemoryCache`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ClearOutcome {
    Completed,
    WebviewUnavailable,
    DispatchFailed,
    InvalidDataTypes,
}

impl ClearOutcome {
    pub(crate) const fn token(self) -> &'static str {
        match self {
            Self::Completed => "completed",
            Self::WebviewUnavailable => "webview_unavailable",
            Self::DispatchFailed => "dispatch_failed",
            Self::InvalidDataTypes => "invalid_data_types",
        }
    }

    pub(crate) const fn is_success(self) -> bool {
        matches!(self, Self::Completed)
    }
}

/// Availability state of a single before/after memory reading.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum MemorySampleStatus {
    Available,
    Unavailable,
    Failed,
}

impl MemorySampleStatus {
    pub(crate) const fn token(self) -> &'static str {
        match self {
            Self::Available => TOKEN_AVAILABLE,
            Self::Unavailable => TOKEN_UNAVAILABLE,
            Self::Failed => TOKEN_FAILED,
        }
    }
}

/// Comparability and availability status of an observed before-minus-after delta.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum MemoryDeltaStatus {
    Available,
    Unavailable,
    Incomparable,
}

impl MemoryDeltaStatus {
    pub(crate) const fn token(self) -> &'static str {
        match self {
            Self::Available => TOKEN_AVAILABLE,
            Self::Unavailable => TOKEN_UNAVAILABLE,
            Self::Incomparable => TOKEN_INCOMPARABLE,
        }
    }
}

/// One memory reading for a single process scope, tagged with its provider,
/// metric name, units, and scope so before/after pairs can be checked for
/// comparability before computing an observed delta.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ScopedMemoryReading {
    pub process_scope: &'static str,
    pub source: &'static str,
    pub metric: &'static str,
    pub units: &'static str,
    pub status: MemorySampleStatus,
    pub value_bytes: Option<u64>,
}

impl ScopedMemoryReading {
    pub(crate) const fn available(
        process_scope: &'static str,
        source: &'static str,
        metric: &'static str,
        units: &'static str,
        value_bytes: u64,
    ) -> Self {
        Self {
            process_scope,
            source,
            metric,
            units,
            status: MemorySampleStatus::Available,
            value_bytes: Some(value_bytes),
        }
    }

    pub(crate) const fn unavailable(process_scope: &'static str) -> Self {
        Self {
            process_scope,
            source: TOKEN_UNAVAILABLE,
            metric: TOKEN_UNAVAILABLE,
            units: UNITS_BYTES,
            status: MemorySampleStatus::Unavailable,
            value_bytes: None,
        }
    }

    pub(crate) const fn failed(
        process_scope: &'static str,
        source: &'static str,
        metric: &'static str,
        units: &'static str,
    ) -> Self {
        Self {
            process_scope,
            source,
            metric,
            units,
            status: MemorySampleStatus::Failed,
            value_bytes: None,
        }
    }
}

/// Paired readings captured at one instant across monitored process scopes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ClearMemorySnapshot {
    /// Native desktop host process only (never includes WebContent/GPU helpers).
    pub native_app_process: ScopedMemoryReading,
    /// WebKit WebContent/GPU XPC helper processes (reported separately;
    /// unavailable in production macOS because no safe public API exists).
    pub webkit_webcontent_gpu: ScopedMemoryReading,
}

impl ClearMemorySnapshot {
    #[cfg(test)]
    pub(crate) const fn unavailable() -> Self {
        Self {
            native_app_process: ScopedMemoryReading::unavailable(NATIVE_PROCESS_SCOPE),
            webkit_webcontent_gpu: ScopedMemoryReading::unavailable(WEBKIT_PROCESS_SCOPE),
        }
    }
}

/// Comparable before/after observation for one process scope.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ScopedMemoryComparison {
    pub process_scope: &'static str,
    pub source: &'static str,
    pub metric: &'static str,
    pub units: &'static str,
    pub before_status: MemorySampleStatus,
    pub after_status: MemorySampleStatus,
    pub before_bytes: Option<u64>,
    pub after_bytes: Option<u64>,
    pub delta_status: MemoryDeltaStatus,
    /// Signed observed decrease (`before - after`): positive when memory
    /// decreased, `0` when unchanged, negative when memory grew. `None` when
    /// either sample is unavailable/failed or when the two samples are not
    /// comparable (mismatched scope, source, metric, or units).
    pub observed_released_bytes: Option<i64>,
}

impl ScopedMemoryComparison {
    pub(crate) fn from_pair(before: ScopedMemoryReading, after: ScopedMemoryReading) -> Self {
        let before_bytes = (before.status == MemorySampleStatus::Available)
            .then_some(before.value_bytes)
            .flatten();
        let after_bytes = (after.status == MemorySampleStatus::Available)
            .then_some(after.value_bytes)
            .flatten();

        let metadata_comparable = before.process_scope == after.process_scope
            && before.source == after.source
            && before.metric == after.metric
            && before.units == after.units
            && before.source != TOKEN_UNAVAILABLE
            && before.metric != TOKEN_UNAVAILABLE;

        let (delta_status, observed_released_bytes) = match (before_bytes, after_bytes) {
            (Some(b), Some(a)) if metadata_comparable => {
                let diff = i128::from(b) - i128::from(a);
                match i64::try_from(diff) {
                    Ok(delta) => (MemoryDeltaStatus::Available, Some(delta)),
                    Err(_) => (MemoryDeltaStatus::Incomparable, None),
                }
            }
            (Some(_), Some(_)) => (MemoryDeltaStatus::Incomparable, None),
            _ => (MemoryDeltaStatus::Unavailable, None),
        };

        Self {
            process_scope: combined_token(before.process_scope, after.process_scope),
            source: combined_token(before.source, after.source),
            metric: combined_token(before.metric, after.metric),
            units: combined_token(before.units, after.units),
            before_status: before.status,
            after_status: after.status,
            before_bytes,
            after_bytes,
            delta_status,
            observed_released_bytes,
        }
    }

    pub(crate) const fn unavailable(process_scope: &'static str) -> Self {
        Self {
            process_scope,
            source: TOKEN_UNAVAILABLE,
            metric: TOKEN_UNAVAILABLE,
            units: UNITS_BYTES,
            before_status: MemorySampleStatus::Unavailable,
            after_status: MemorySampleStatus::Unavailable,
            before_bytes: None,
            after_bytes: None,
            delta_status: MemoryDeltaStatus::Unavailable,
            observed_released_bytes: None,
        }
    }
}

const fn combined_token(before: &'static str, after: &'static str) -> &'static str {
    if str_eq(before, after) {
        before
    } else if str_eq(before, TOKEN_UNAVAILABLE) {
        after
    } else if str_eq(after, TOKEN_UNAVAILABLE) {
        before
    } else {
        TOKEN_INCOMPARABLE
    }
}

const fn str_eq(left: &str, right: &str) -> bool {
    let left_bytes = left.as_bytes();
    let right_bytes = right.as_bytes();
    if left_bytes.len() != right_bytes.len() {
        return false;
    }
    let mut index = 0;
    while index < left_bytes.len() {
        if left_bytes[index] != right_bytes[index] {
            return false;
        }
        index += 1;
    }
    true
}

/// Before/after comparison across both process scopes for a single clear run.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct MemoryClearComparison {
    pub native_app_process: ScopedMemoryComparison,
    pub webkit_webcontent_gpu: ScopedMemoryComparison,
}

impl MemoryClearComparison {
    pub(crate) fn from_samples(before: ClearMemorySnapshot, after: ClearMemorySnapshot) -> Self {
        Self {
            native_app_process: ScopedMemoryComparison::from_pair(
                before.native_app_process,
                after.native_app_process,
            ),
            webkit_webcontent_gpu: ScopedMemoryComparison::from_pair(
                before.webkit_webcontent_gpu,
                after.webkit_webcontent_gpu,
            ),
        }
    }

    pub(crate) const fn unavailable() -> Self {
        Self {
            native_app_process: ScopedMemoryComparison::unavailable(NATIVE_PROCESS_SCOPE),
            webkit_webcontent_gpu: ScopedMemoryComparison::unavailable(WEBKIT_PROCESS_SCOPE),
        }
    }
}

/// Memory sampler invoked immediately before a clear starts and immediately
/// after its completion callback resolves.
pub(crate) trait MemoryCacheSampler: Send + Sync + 'static {
    fn sample(&self) -> ClearMemorySnapshot;
}

/// Production macOS sampler: reads the native host process physical footprint
/// via `proc_pid_rusage` and marks WebKit WebContent/GPU explicitly unavailable.
pub(crate) struct SystemMemoryCacheSampler;

impl MemoryCacheSampler for SystemMemoryCacheSampler {
    fn sample(&self) -> ClearMemorySnapshot {
        let native = crate::process_memory::sample_native_process_memory();
        let native_reading = match (native.status, native.footprint_bytes) {
            (TOKEN_AVAILABLE, Some(bytes)) => ScopedMemoryReading::available(
                NATIVE_PROCESS_SCOPE,
                native.source,
                METRIC_PHYS_FOOTPRINT,
                UNITS_BYTES,
                bytes,
            ),
            (TOKEN_FAILED, _) => ScopedMemoryReading::failed(
                NATIVE_PROCESS_SCOPE,
                native.source,
                METRIC_PHYS_FOOTPRINT,
                UNITS_BYTES,
            ),
            _ => ScopedMemoryReading::unavailable(NATIVE_PROCESS_SCOPE),
        };
        ClearMemorySnapshot {
            native_app_process: native_reading,
            webkit_webcontent_gpu: ScopedMemoryReading::unavailable(WEBKIT_PROCESS_SCOPE),
        }
    }
}

/// Details of the most recently settled clear run.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ClearRunRecord {
    pub outcome: ClearOutcome,
    pub completed_at_ms: u64,
    pub memory: MemoryClearComparison,
}

/// Eviction-independent cumulative counters and latest clear observation since
/// app launch.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct WebKitMemoryCacheStatsSnapshot {
    pub counting_period: &'static str,
    pub interval_secs: u64,
    pub attempts: u64,
    pub successes: u64,
    pub failures: u64,
    pub last_run: Option<ClearRunRecord>,
}

struct TrackerState {
    interval_secs: u64,
    attempts: u64,
    successes: u64,
    failures: u64,
    last_run: Option<ClearRunRecord>,
}

/// Cumulative tracker stored outside the bounded diagnostic ring buffer so
/// export counts remain accurate regardless of log eviction.
pub(crate) struct WebKitMemoryCacheTracker {
    state: Mutex<TrackerState>,
}

impl WebKitMemoryCacheTracker {
    pub(crate) fn new(interval: Duration) -> Self {
        Self {
            state: Mutex::new(TrackerState {
                interval_secs: interval.as_secs(),
                attempts: 0,
                successes: 0,
                failures: 0,
                last_run: None,
            }),
        }
    }

    pub(crate) fn set_interval(&self, interval: Duration) {
        let mut guard = match self.state.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        guard.interval_secs = interval.as_secs();
    }

    pub(crate) fn record_run(
        &self,
        outcome: ClearOutcome,
        completed_at_ms: u64,
        memory: MemoryClearComparison,
    ) -> WebKitMemoryCacheStatsSnapshot {
        let mut guard = match self.state.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        guard.attempts = guard.attempts.saturating_add(1);
        if outcome.is_success() {
            guard.successes = guard.successes.saturating_add(1);
        } else {
            guard.failures = guard.failures.saturating_add(1);
        }
        guard.last_run = Some(ClearRunRecord {
            outcome,
            completed_at_ms,
            memory,
        });
        Self::snapshot_locked(&guard)
    }

    pub(crate) fn snapshot(&self) -> WebKitMemoryCacheStatsSnapshot {
        let guard = match self.state.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        Self::snapshot_locked(&guard)
    }

    fn snapshot_locked(state: &TrackerState) -> WebKitMemoryCacheStatsSnapshot {
        WebKitMemoryCacheStatsSnapshot {
            counting_period: COUNTING_PERIOD_SINCE_APP_LAUNCH,
            interval_secs: state.interval_secs,
            attempts: state.attempts,
            successes: state.successes,
            failures: state.failures,
            last_run: state.last_run,
        }
    }
}

/// Time source for the periodic scheduler so tests can substitute a controllable clock.
pub(crate) trait CacheClearClock: Send + Sync + 'static {
    fn now_epoch_ms(&self) -> u64;
    fn sleep(&self, duration: Duration) -> Pin<Box<dyn Future<Output = ()> + Send>>;
}

/// Real wall-clock / Tokio-timer implementation used in production.
struct SystemCacheClearClock;

impl CacheClearClock for SystemCacheClearClock {
    fn now_epoch_ms(&self) -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_millis().min(u64::MAX as u128) as u64)
            .unwrap_or(0)
    }

    fn sleep(&self, duration: Duration) -> Pin<Box<dyn Future<Output = ()> + Send>> {
        Box::pin(tokio::time::sleep(duration))
    }
}

/// Clear operation invoked on each eligible 15-minute tick.
pub(crate) trait WebKitMemoryCacheClearer: Send + Sync + 'static {
    fn clear(
        &self,
        data_types: &'static [&'static str],
    ) -> Pin<Box<dyn Future<Output = ClearOutcome> + Send>>;
}

/// Builds the native `NSSet<NSString>` containing only `WKWebsiteDataTypeMemoryCache`.
/// Fails closed (`None`) if any other identifier or count is requested.
fn native_memory_cache_data_types(requested: &[&str]) -> Option<Retained<NSSet<NSString>>> {
    let memory_cache = unsafe { WKWebsiteDataTypeMemoryCache };
    let expected = memory_cache.to_string();
    if requested != [expected.as_str()] {
        return None;
    }
    Some(NSSet::setWithObject(memory_cache))
}

type ClearOutcomeSlot = Arc<Mutex<Option<tokio::sync::oneshot::Sender<ClearOutcome>>>>;

fn complete_clear(slot: &ClearOutcomeSlot, outcome: ClearOutcome) {
    if let Some(tx) = slot.lock().ok().and_then(|mut guard| guard.take()) {
        let _ = tx.send(outcome);
    }
}

async fn dispatch_clear_with_channel<D, E>(dispatch: D) -> ClearOutcome
where
    D: FnOnce(ClearOutcomeSlot) -> Result<(), E>,
{
    let (sender, receiver) = tokio::sync::oneshot::channel::<ClearOutcome>();
    let sender: ClearOutcomeSlot = Arc::new(Mutex::new(Some(sender)));
    if dispatch(sender).is_err() {
        return ClearOutcome::DispatchFailed;
    }
    receiver.await.unwrap_or(ClearOutcome::WebviewUnavailable)
}

/// Tauri/macOS adapter clearer that targets the main `WKWebView`'s `WKWebsiteDataStore`.
struct TauriWebKitMemoryCacheClearer {
    app: AppHandle,
}

impl WebKitMemoryCacheClearer for TauriWebKitMemoryCacheClearer {
    fn clear(
        &self,
        data_types: &'static [&'static str],
    ) -> Pin<Box<dyn Future<Output = ClearOutcome> + Send>> {
        let app = self.app.clone();
        Box::pin(async move {
            let Some(window) = app.get_webview_window("main") else {
                return ClearOutcome::WebviewUnavailable;
            };
            let window_on_main_thread = window.clone();
            dispatch_clear_with_channel(move |dispatch_sender| {
                window.run_on_main_thread(move || {
                    let webview_sender = Arc::clone(&dispatch_sender);
                    let result = window_on_main_thread.with_webview(move |platform_webview| {
                        let Some(native_types) = native_memory_cache_data_types(data_types) else {
                            complete_clear(&webview_sender, ClearOutcome::InvalidDataTypes);
                            return;
                        };
                        // SAFETY: Tauri's macOS `PlatformWebview::inner()` returns the
                        // `WKWebView` pointer on the main thread inside `with_webview`.
                        // `as_ref()` checks for null before dereferencing; reading
                        // `configuration().websiteDataStore()` targets the exact store
                        // backing the app's `WKWebView`.
                        unsafe {
                            let Some(webview) =
                                platform_webview.inner().cast::<WKWebView>().as_ref()
                            else {
                                complete_clear(&webview_sender, ClearOutcome::WebviewUnavailable);
                                return;
                            };
                            let handler = block2::RcBlock::new(move || {
                                complete_clear(&webview_sender, ClearOutcome::Completed);
                            });
                            let since = NSDate::distantPast();
                            let config = webview.configuration();
                            let store = config.websiteDataStore();
                            store.removeDataOfTypes_modifiedSince_completionHandler(
                                &native_types,
                                &since,
                                &handler,
                            );
                        }
                    });
                    if result.is_err() {
                        complete_clear(&dispatch_sender, ClearOutcome::WebviewUnavailable);
                    }
                })
            })
            .await
        })
    }
}

fn optional_bytes(key: &'static str, value: Option<u64>) -> DiagnosticField {
    match value {
        Some(bytes) => DiagnosticField::count(key, bytes),
        None => DiagnosticField::token(key, TOKEN_UNAVAILABLE),
    }
}

fn optional_signed_bytes(key: &'static str, value: Option<i64>) -> DiagnosticField {
    match value {
        Some(bytes) => DiagnosticField::signed_count(key, bytes),
        None => DiagnosticField::token(key, TOKEN_UNAVAILABLE),
    }
}

fn append_memory_comparison_fields(
    event: DiagnosticEvent,
    comparison: &MemoryClearComparison,
) -> DiagnosticEvent {
    let native = &comparison.native_app_process;
    let webkit = &comparison.webkit_webcontent_gpu;
    event
        .field(DiagnosticField::token(
            "sample_timing",
            SAMPLE_TIMING_BEFORE_AND_AFTER_CALLBACK,
        ))
        .field(DiagnosticField::token(
            "delta_definition",
            DELTA_DEFINITION_OBSERVED_BEFORE_MINUS_AFTER,
        ))
        .field(DiagnosticField::token(
            "native_process_scope",
            native.process_scope,
        ))
        .field(DiagnosticField::token("native_source", native.source))
        .field(DiagnosticField::token("native_metric", native.metric))
        .field(DiagnosticField::token("native_units", native.units))
        .field(DiagnosticField::token(
            "native_before_status",
            native.before_status.token(),
        ))
        .field(DiagnosticField::token(
            "native_after_status",
            native.after_status.token(),
        ))
        .field(optional_bytes("native_before_bytes", native.before_bytes))
        .field(optional_bytes("native_after_bytes", native.after_bytes))
        .field(DiagnosticField::token(
            "native_delta_status",
            native.delta_status.token(),
        ))
        .field(optional_signed_bytes(
            "native_observed_memory_released_bytes",
            native.observed_released_bytes,
        ))
        .field(DiagnosticField::token(
            "webkit_process_scope",
            webkit.process_scope,
        ))
        .field(DiagnosticField::token("webkit_source", webkit.source))
        .field(DiagnosticField::token("webkit_metric", webkit.metric))
        .field(DiagnosticField::token("webkit_units", webkit.units))
        .field(DiagnosticField::token(
            "webkit_before_status",
            webkit.before_status.token(),
        ))
        .field(DiagnosticField::token(
            "webkit_after_status",
            webkit.after_status.token(),
        ))
        .field(optional_bytes("webkit_before_bytes", webkit.before_bytes))
        .field(optional_bytes("webkit_after_bytes", webkit.after_bytes))
        .field(DiagnosticField::token(
            "webkit_delta_status",
            webkit.delta_status.token(),
        ))
        .field(optional_signed_bytes(
            "webkit_observed_memory_released_bytes",
            webkit.observed_released_bytes,
        ))
}

/// Content-free diagnostic event emitted whenever a clear settles.
pub(crate) fn completion_diagnostic_event(
    outcome: ClearOutcome,
    completed_at_ms: u64,
    memory: &MemoryClearComparison,
    stats: &WebKitMemoryCacheStatsSnapshot,
) -> DiagnosticEvent {
    let event = DiagnosticEvent::new(
        match outcome {
            ClearOutcome::Completed => DiagnosticLevel::Info,
            ClearOutcome::WebviewUnavailable
            | ClearOutcome::DispatchFailed
            | ClearOutcome::InvalidDataTypes => DiagnosticLevel::Warn,
        },
        "desktop.webkit_memory_cache",
        "clear_completed",
    )
    .field(DiagnosticField::token("outcome", outcome.token()))
    .field(DiagnosticField::milliseconds(
        "completed_at_ms",
        u128::from(completed_at_ms),
    ))
    .field(DiagnosticField::token(
        "counting_period",
        stats.counting_period,
    ))
    .field(DiagnosticField::count("attempts", stats.attempts))
    .field(DiagnosticField::count("successes", stats.successes))
    .field(DiagnosticField::count("failures", stats.failures));
    append_memory_comparison_fields(event, memory)
}

/// Export-time summary built from eviction-independent cumulative counters and
/// the latest clear run observation.
pub(crate) fn summary_diagnostic_event(stats: &WebKitMemoryCacheStatsSnapshot) -> DiagnosticEvent {
    let (last_outcome, last_completed_at_ms, memory) = match stats.last_run {
        Some(run) => (
            run.outcome.token(),
            DiagnosticField::milliseconds("last_completed_at_ms", u128::from(run.completed_at_ms)),
            run.memory,
        ),
        None => (
            TOKEN_NONE,
            DiagnosticField::token("last_completed_at_ms", TOKEN_UNAVAILABLE),
            MemoryClearComparison::unavailable(),
        ),
    };
    let event = DiagnosticEvent::new(
        DiagnosticLevel::Info,
        "desktop.webkit_memory_cache",
        "summary",
    )
    .field(DiagnosticField::token(
        "counting_period",
        stats.counting_period,
    ))
    .field(DiagnosticField::count("interval_secs", stats.interval_secs))
    .field(DiagnosticField::count("attempts", stats.attempts))
    .field(DiagnosticField::count("successes", stats.successes))
    .field(DiagnosticField::count("failures", stats.failures))
    .field(DiagnosticField::token("last_outcome", last_outcome))
    .field(last_completed_at_ms);
    append_memory_comparison_fields(event, &memory)
}

struct InFlightClear {
    before: ClearMemorySnapshot,
    future: Pin<Box<dyn Future<Output = ClearOutcome> + Send>>,
}

/// Runs the single-timer, non-overlapping 15-minute cache-clear scheduler until
/// shutdown or settings channel closure.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn run_scheduler<C, K, S, D>(
    mut settings_updates: watch::Receiver<AppSettingsValues>,
    mut shutdown: watch::Receiver<bool>,
    interval: Duration,
    clock: Arc<C>,
    clearer: Arc<K>,
    sampler: Arc<S>,
    tracker: Arc<WebKitMemoryCacheTracker>,
    on_diagnostic: D,
) where
    C: CacheClearClock,
    K: WebKitMemoryCacheClearer,
    S: MemoryCacheSampler,
    D: Fn(DiagnosticEvent) + Send + 'static,
{
    tracker.set_interval(interval);
    let mut enabled = settings_updates
        .borrow_and_update()
        .webview
        .clear_memory_cache_hourly;
    let mut timer: Option<Pin<Box<dyn Future<Output = ()> + Send>>> =
        enabled.then(|| clock.sleep(interval));
    let mut in_flight: Option<InFlightClear> = None;

    loop {
        if *shutdown.borrow() {
            break;
        }
        tokio::select! {
            biased;
            res = shutdown.changed() => {
                if res.is_err() || *shutdown.borrow() {
                    break;
                }
            }
            changed = settings_updates.changed() => {
                if changed.is_err() {
                    break;
                }
                let next_enabled = settings_updates
                    .borrow_and_update()
                    .webview
                    .clear_memory_cache_hourly;
                if next_enabled != enabled {
                    enabled = next_enabled;
                    timer = enabled.then(|| clock.sleep(interval));
                }
            }
            outcome = async {
                in_flight
                    .as_mut()
                    .expect("in_flight branch gated on is_some")
                    .future
                    .as_mut()
                    .await
            }, if in_flight.is_some() => {
                let completed = in_flight.take().expect("in_flight present");
                let after = sampler.sample();
                let completed_at_ms = clock.now_epoch_ms();
                let comparison = MemoryClearComparison::from_samples(completed.before, after);
                let stats = tracker.record_run(outcome, completed_at_ms, comparison);
                on_diagnostic(completion_diagnostic_event(
                    outcome,
                    completed_at_ms,
                    &comparison,
                    &stats,
                ));
            }
            () = async {
                timer
                    .as_mut()
                    .expect("timer branch gated on is_some")
                    .await
            }, if timer.is_some() => {
                timer = enabled.then(|| clock.sleep(interval));
                if in_flight.is_none() {
                    let before = sampler.sample();
                    let future = clearer.clear(SELECTED_DATA_TYPES);
                    in_flight = Some(InFlightClear { before, future });
                }
            }
        }
    }
}

struct SchedulerHandle {
    shutdown: watch::Sender<bool>,
    task: tauri::async_runtime::JoinHandle<()>,
}

/// Tauri-managed owner for the single macOS WebKit memory-cache scheduler task
/// and its eviction-independent cumulative diagnostics tracker.
pub(crate) struct WebKitMemoryCacheManager {
    handle: Mutex<Option<SchedulerHandle>>,
    tracker: Arc<WebKitMemoryCacheTracker>,
}

impl WebKitMemoryCacheManager {
    pub(crate) fn new() -> Self {
        Self {
            handle: Mutex::new(None),
            tracker: Arc::new(WebKitMemoryCacheTracker::new(effective_clear_interval())),
        }
    }

    pub(crate) fn diagnostics_snapshot(&self) -> WebKitMemoryCacheStatsSnapshot {
        self.tracker.snapshot()
    }
}

/// Starts the single macOS 15-minute memory-cache clear loop. Calling it more
/// than once is a no-op so duplicate timers cannot be created.
pub(crate) fn spawn_periodic_clear_loop(
    app: AppHandle,
    settings_updates: watch::Receiver<AppSettingsValues>,
) {
    let manager = app.state::<WebKitMemoryCacheManager>();
    let mut slot = manager
        .handle
        .lock()
        .expect("webkit memory cache manager mutex");
    if slot.is_some() {
        return;
    }
    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let interval = effective_clear_interval();
    let clock = Arc::new(SystemCacheClearClock);
    let clearer = Arc::new(TauriWebKitMemoryCacheClearer { app: app.clone() });
    let sampler = Arc::new(SystemMemoryCacheSampler);
    let tracker = Arc::clone(&manager.tracker);
    let task = tauri::async_runtime::spawn(run_scheduler(
        settings_updates,
        shutdown_rx,
        interval,
        clock,
        clearer,
        sampler,
        tracker,
        koushi_diagnostics::record_and_stderr,
    ));
    *slot = Some(SchedulerHandle {
        shutdown: shutdown_tx,
        task,
    });
}

/// Cancels the scheduler and awaits its exit during graceful application shutdown.
pub(crate) async fn shutdown(app: &AppHandle) {
    let Some(manager) = app.try_state::<WebKitMemoryCacheManager>() else {
        return;
    };
    let handle = manager
        .handle
        .lock()
        .expect("webkit memory cache manager mutex")
        .take();
    if let Some(handle) = handle {
        let _ = handle.shutdown.send(true);
        let _ = handle.task.await;
    }
}

#[cfg(test)]
mod tests;
