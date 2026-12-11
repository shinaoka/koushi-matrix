//! Hourly clearing of WebKit's in-memory website cache on macOS (#2394).
//!
//! When enabled (`SettingsValues.webview.clear_memory_cache_hourly`, default on),
//! runs the first clear one hour after startup (or one hour after re-enabling)
//! and repeats every hour. Clears only `WKWebsiteDataTypeMemoryCache` on the
//! `WKWebsiteDataStore` owned by the main `WKWebView`, leaving cookies, disk
//! caches, website storage, credentials, and Matrix media untouched.
//!
//! Completion emits one content-free diagnostic log line carrying the completion
//! timestamp so memory observations can be correlated with actual clears.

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

/// Production clearing interval: one hour.
pub(crate) const CLEAR_INTERVAL: Duration = Duration::from_secs(3600);

/// Exact WebKit website data type identifier selected for clearing.
pub(crate) const WK_WEBSITE_DATA_TYPE_MEMORY_CACHE: &str = "WKWebsiteDataTypeMemoryCache";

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
}

/// Time source for the hourly scheduler so tests can substitute a controllable clock.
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

/// Clear operation invoked on each eligible hourly tick.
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

/// Content-free diagnostic event emitted whenever a clear settles.
pub(crate) fn completion_diagnostic_event(
    outcome: ClearOutcome,
    completed_at_ms: u64,
) -> DiagnosticEvent {
    DiagnosticEvent::new(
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
}

/// Runs the single-timer, non-overlapping hourly cache-clear scheduler until
/// shutdown or settings channel closure.
pub(crate) async fn run_scheduler<C, K, D>(
    mut settings_updates: watch::Receiver<AppSettingsValues>,
    mut shutdown: watch::Receiver<bool>,
    interval: Duration,
    clock: Arc<C>,
    clearer: Arc<K>,
    on_diagnostic: D,
) where
    C: CacheClearClock,
    K: WebKitMemoryCacheClearer,
    D: Fn(DiagnosticEvent) + Send + 'static,
{
    let mut enabled = settings_updates
        .borrow_and_update()
        .webview
        .clear_memory_cache_hourly;
    let mut timer: Option<Pin<Box<dyn Future<Output = ()> + Send>>> =
        enabled.then(|| clock.sleep(interval));
    let mut in_flight: Option<Pin<Box<dyn Future<Output = ClearOutcome> + Send>>> = None;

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
                    .await
            }, if in_flight.is_some() => {
                in_flight = None;
                let completed_at_ms = clock.now_epoch_ms();
                on_diagnostic(completion_diagnostic_event(outcome, completed_at_ms));
            }
            () = async {
                timer
                    .as_mut()
                    .expect("timer branch gated on is_some")
                    .await
            }, if timer.is_some() => {
                timer = enabled.then(|| clock.sleep(interval));
                if in_flight.is_none() {
                    in_flight = Some(clearer.clear(SELECTED_DATA_TYPES));
                }
            }
        }
    }
}

struct SchedulerHandle {
    shutdown: watch::Sender<bool>,
    task: tauri::async_runtime::JoinHandle<()>,
}

/// Tauri-managed owner for the single macOS WebKit memory-cache scheduler task.
pub(crate) struct WebKitMemoryCacheManager {
    handle: Mutex<Option<SchedulerHandle>>,
}

impl WebKitMemoryCacheManager {
    pub(crate) fn new() -> Self {
        Self {
            handle: Mutex::new(None),
        }
    }
}

/// Starts the single macOS hourly memory-cache clear loop. Calling it more than
/// once is a no-op so duplicate timers cannot be created.
pub(crate) fn spawn_hourly_clear_loop(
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
    let task = tauri::async_runtime::spawn(run_scheduler(
        settings_updates,
        shutdown_rx,
        interval,
        clock,
        clearer,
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
