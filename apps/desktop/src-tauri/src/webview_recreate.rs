//! #2626: experimental "Recreate WebView" action (macOS).
//!
//! Replaces the main window's WKWebView while the native window, its geometry
//! and the Rust Core runtime (account sessions, sync, outbox) stay alive. It is
//! a measurement aid for #2625, not a memory remedy.
//!
//! On macOS it is always available and only ever runs when the user picks
//! "Recreate WebView (Experimental)" in the app ("Koushi") menu: one pick, one
//! attempt. The item is disabled from the pick until the attempt ends, so
//! repeated picks cannot start a second one. Creating a webview in an existing
//! window needs Tauri's multiwebview API (`Window::add_child`), which the macOS
//! build enables with `tauri/unstable`.
//!
//! The lifecycle below is platform-free so it is tested headlessly with a fake
//! [`SwapHost`]. Only the macOS `TauriSwapHost` touches Tauri.
//!
//! Stages and their failure contract:
//!
//! 0. *claim* (menu): `Idle -> Preparing`; the menu item is disabled and the
//!    renderer is asked to prepare. A renderer that does not answer in time
//!    releases the claim (`prepare_timeout`).
//! 1. *prepare* (renderer): the old renderer checks that drafts are persisted
//!    and no send or attachment staging is in flight, then hands over its
//!    UI-only state. A deferral returns to `Idle` as an aggregate `deferred`
//!    outcome and the old UI stays as it was.
//! 2. *teardown*: the old webview is closed. If closing fails the old webview
//!    is still there, so the attempt ends as `failed_before_teardown`.
//! 3. *create*: a new webview with the same label (`main`, so the capability
//!    mapping and every `get_webview_window("main")` caller keep working) is
//!    added to the window. One immediate retry is made; after that the
//!    attempt is `failed_after_teardown` and the user is offered Retry or the
//!    normal Quit path (Core state and drafts are already persisted by Core).
//! 4. *restore* (renderer): the new renderer takes the handoff exactly once,
//!    catches up through the snapshot/replay path, restores the viewport and
//!    reports completion. A renderer that never reports is timed out so the
//!    action can be used again.
//!
//! Diagnostics are aggregate-only: stage tokens, counts and durations. The
//! handoff (room/thread ids, event-relative scroll anchors) lives only in
//! process memory and is never logged.

// Off macOS only the (unsupported) command surface is reachable; the swap path
// is still compiled and tested headlessly on every platform.
#![cfg_attr(not(target_os = "macos"), allow(dead_code))]

use std::sync::Mutex;
use std::time::Instant;

use koushi_diagnostics::{DiagnosticEvent, DiagnosticField, DiagnosticLevel};
use serde::{Deserialize, Serialize};

const DIAGNOSTIC_SOURCE: &str = "desktop.webview_recreate";
/// Upper bound for the renderer's UI-only handoff, in serialized bytes.
pub(crate) const MAX_HANDOFF_BYTES: usize = 256 * 1024;
/// Immediate create attempts after teardown before the user is asked.
const CREATE_ATTEMPTS_BEFORE_PROMPT: u32 = 2;

/// UI-only state carried from the retiring renderer to its replacement.
///
/// Core already owns the account, the selected room/thread, composer drafts,
/// staged uploads and the outbox; the renderer captures the selection only to
/// verify it after restoration. `viewport` is the renderer's in-memory
/// viewport memory (live edge or an event-relative anchor per timeline), which
/// otherwise lives only in JavaScript. Rust never interprets it.
///
/// Unknown fields are rejected: nothing else (a composer payload, a pending
/// send) can ride along into the new renderer.
#[derive(Clone, Default, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RendererHandoff {
    pub account_tab_id: Option<String>,
    pub room_id: Option<String>,
    pub thread_root_event_id: Option<String>,
    #[serde(default)]
    pub viewport: serde_json::Value,
}

/// Redacted: room ids and event-relative anchors never reach logs.
impl std::fmt::Debug for RendererHandoff {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RendererHandoff")
            .field("account_tab_id", &self.account_tab_id.is_some())
            .field("room_id", &self.room_id.is_some())
            .field("thread_root_event_id", &self.thread_root_event_id.is_some())
            .field("viewport", &!self.viewport.is_null())
            .finish()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RecreatePhase {
    Idle,
    Preparing,
    TearingDown,
    Creating,
    AwaitingRenderer,
    FailedAfterTeardown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BeginRejection {
    Unsupported,
    NotRequested,
    AlreadyRunning,
    StaleAttempt,
    HandoffTooLarge,
}

impl BeginRejection {
    fn token(self) -> &'static str {
        match self {
            Self::Unsupported => "unsupported",
            Self::NotRequested => "not_requested",
            Self::AlreadyRunning => "already_running",
            Self::StaleAttempt => "stale_attempt",
            Self::HandoffTooLarge => "handoff_too_large",
        }
    }
}

/// Why the old renderer deferred the action before asking for a swap.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DeferReason {
    DraftPersistencePending,
    SendInFlight,
    AttachmentStaging,
    NotReady,
}

impl DeferReason {
    fn token(self) -> &'static str {
        match self {
            Self::DraftPersistencePending => "draft_persistence_pending",
            Self::SendInFlight => "send_in_flight",
            Self::AttachmentStaging => "attachment_staging",
            Self::NotReady => "not_ready",
        }
    }
}

/// Aggregate restoration result the new renderer reports.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RendererCompletion {
    /// Room/thread selection after catch-up equals the handoff's.
    pub selection_matched: bool,
    /// The viewport restore path the timeline took.
    pub viewport_restore: ViewportRestore,
    /// Viewport-memory entries carried into the new renderer.
    pub viewport_entries: u32,
    /// Milliseconds from renderer start until the timeline was revealed.
    pub reveal_ms: u64,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ViewportRestore {
    Anchor,
    LiveEdge,
    NoTimeline,
    TimedOut,
}

impl ViewportRestore {
    fn token(self) -> &'static str {
        match self {
            Self::Anchor => "anchor",
            Self::LiveEdge => "live_edge",
            Self::NoTimeline => "no_timeline",
            Self::TimedOut => "timed_out",
        }
    }
}

/// Localized text for the native recovery dialog shown after a failed
/// teardown, supplied by the renderer before it is retired.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RecoveryLabels {
    pub title: String,
    pub message: String,
    pub retry: String,
    pub quit: String,
}

/// Test-only view of the coordinator state; the menu item's enabled flag is the
/// only production reader of the phase.
#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RecreateAvailability {
    pub supported: bool,
    pub phase: RecreatePhase,
    pub completed_attempts: u64,
}

/// Outcome of [`WebviewRecreateCoordinator::run_swap`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SwapOutcome {
    /// The replacement exists; the attempt waits for the renderer.
    Created { attempt: u64 },
    /// The old webview could not be closed and is still in use.
    FailedBeforeTeardown { attempt: u64 },
    /// The old webview is gone and no replacement could be created.
    FailedAfterTeardown,
    /// The attempt this swap belonged to is no longer current.
    Stale,
}

/// The platform operations a swap needs. Implemented by Tauri in the app and by
/// a fake in tests.
pub trait SwapHost {
    fn retire_main_webview(&self) -> Result<(), &'static str>;
    fn create_main_webview(&self) -> Result<(), &'static str>;
}

/// Platform-free UI bridge for the swap coordinator: toggles the menu item and
/// notifies a surviving renderer when its attempt ends.
pub(crate) trait RecreateMenuSink {
    fn set_recreate_webview_enabled(&self, enabled: bool);
    fn notify_attempt_ended(&self, _attempt: u64) {}
}

/// Sink for builds and tests that have no native menu item to update.
#[cfg(any(not(target_os = "macos"), test))]
pub(crate) struct NoopMenuSink;

#[cfg(any(not(target_os = "macos"), test))]
impl RecreateMenuSink for NoopMenuSink {
    fn set_recreate_webview_enabled(&self, _enabled: bool) {}
}

/// Apply the coordinator's current menu enabled/disabled state to `sink`.
pub(crate) fn sync_menu_state(
    sink: &dyn RecreateMenuSink,
    coordinator: &WebviewRecreateCoordinator,
) {
    sink.set_recreate_webview_enabled(coordinator.menu_enabled());
}

/// Apply the coordinator's current menu enabled/disabled state after a swap.
/// Attempt-end notifications are emitted by the coordinator's release path
/// before it returns to `Idle`, so this sync cannot re-enable the item early.
pub(crate) fn apply_swap_outcome(
    sink: &dyn RecreateMenuSink,
    coordinator: &WebviewRecreateCoordinator,
) {
    sync_menu_state(sink, coordinator);
}

/// Admit a prepared handoff for `attempt`, record the recovery labels on
/// success, and apply the coordinator's menu state. On rejection before
/// teardown the coordinator notifies the surviving renderer before returning
/// to `Idle`, so the sync cannot re-enable the item before that notification.
pub(crate) fn request_handoff(
    sink: &dyn RecreateMenuSink,
    coordinator: &WebviewRecreateCoordinator,
    attempt: u64,
    handoff: RendererHandoff,
    recovery: RecoveryLabels,
) -> Result<u64, BeginRejection> {
    let admitted = coordinator.begin(sink, attempt, handoff);
    if admitted.is_ok() {
        coordinator.set_recovery_labels(recovery);
    }
    sync_menu_state(sink, coordinator);
    admitted
}

/// Menu action payload sent to the renderer for a claimed attempt.
pub(crate) fn menu_action_payload(attempt: u64) -> String {
    format!("recreateWebview:{attempt}")
}

/// Menu action payload sent to a surviving renderer after an unsuccessful attempt.
pub(crate) fn attempt_ended_payload(attempt: u64) -> String {
    format!("recreateWebviewEnded:{attempt}")
}

struct Inner {
    phase: RecreatePhase,
    attempt: u64,
    completed_attempts: u64,
    handoff: Option<RendererHandoff>,
    handoff_taken: bool,
    started_at: Option<Instant>,
    stage_started_at: Option<Instant>,
    teardown_ms: u64,
    create_ms: u64,
    create_attempts: u32,
    recovery_labels: Option<RecoveryLabels>,
}

impl Inner {
    /// Release the active claim back to `Idle` and notify the surviving
    /// renderer before the new state becomes observable. Holding the
    /// coordinator lock across the notification keeps any concurrent menu sync
    /// (e.g. from a late request) from re-enabling the item before the renderer
    /// clears its latch.
    fn release_to_idle(
        &mut self,
        sink: &dyn RecreateMenuSink,
        attempt: u64,
        expected_phase: RecreatePhase,
    ) -> Option<(u64, u64)> {
        if self.phase != expected_phase || self.attempt != attempt {
            return None;
        }
        let total_ms = elapsed_ms(self.started_at);
        let stage_ms = elapsed_ms(self.stage_started_at);
        sink.notify_attempt_ended(attempt);
        self.phase = RecreatePhase::Idle;
        self.handoff = None;
        self.started_at = None;
        self.stage_started_at = None;
        Some((total_ms, stage_ms))
    }
}

pub struct WebviewRecreateCoordinator {
    supported: bool,
    inner: Mutex<Inner>,
}

/// Whether this platform can recreate the main webview at all.
pub(crate) const fn platform_supported() -> bool {
    cfg!(target_os = "macos")
}

fn elapsed_ms(since: Option<Instant>) -> u64 {
    since
        .map(|start| start.elapsed().as_millis().min(u128::from(u64::MAX)) as u64)
        .unwrap_or(0)
}

impl WebviewRecreateCoordinator {
    pub fn new(supported: bool) -> Self {
        Self {
            supported,
            inner: Mutex::new(Inner {
                phase: RecreatePhase::Idle,
                attempt: 0,
                completed_attempts: 0,
                handoff: None,
                handoff_taken: false,
                started_at: None,
                stage_started_at: None,
                teardown_ms: 0,
                create_ms: 0,
                create_attempts: 0,
                recovery_labels: None,
            }),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    #[cfg(test)]
    pub fn availability(&self) -> RecreateAvailability {
        let inner = self.lock();
        RecreateAvailability {
            supported: self.supported,
            phase: inner.phase,
            completed_attempts: inner.completed_attempts,
        }
    }

    pub fn set_recovery_labels(&self, labels: RecoveryLabels) {
        self.lock().recovery_labels = Some(labels);
    }

    pub fn recovery_labels(&self) -> Option<RecoveryLabels> {
        self.lock().recovery_labels.clone()
    }

    /// Whether the menu item may be picked now.
    pub fn menu_enabled(&self) -> bool {
        self.supported && self.lock().phase == RecreatePhase::Idle
    }

    /// The user picked the menu item. Exactly one pick wins while `Idle`;
    /// every later pick is rejected until the attempt ends.
    pub fn claim(&self) -> Result<u64, BeginRejection> {
        let claimed = {
            let mut inner = self.lock();
            if !self.supported {
                Err(BeginRejection::Unsupported)
            } else if inner.phase != RecreatePhase::Idle {
                Err(BeginRejection::AlreadyRunning)
            } else {
                inner.attempt += 1;
                inner.phase = RecreatePhase::Preparing;
                inner.handoff = None;
                inner.handoff_taken = false;
                let now = Instant::now();
                inner.started_at = Some(now);
                inner.stage_started_at = Some(now);
                inner.teardown_ms = 0;
                inner.create_ms = 0;
                inner.create_attempts = 0;
                Ok(inner.attempt)
            }
        };
        if let Err(reason) = claimed {
            record_rejected(reason);
        }
        claimed
    }

    /// Back to `Idle` before teardown for `attempt`; the old UI is untouched.
    fn release_claim(
        &self,
        sink: &dyn RecreateMenuSink,
        attempt: u64,
        result: &'static str,
        reason: &'static str,
    ) -> bool {
        let Some((total_ms, _)) =
            self.lock()
                .release_to_idle(sink, attempt, RecreatePhase::Preparing)
        else {
            return false;
        };
        record(
            DiagnosticEvent::new(DiagnosticLevel::Info, DIAGNOSTIC_SOURCE, "outcome")
                .field(DiagnosticField::token("result", result))
                .field(DiagnosticField::token("reason", reason))
                .field(DiagnosticField::milliseconds(
                    "total_ms",
                    u128::from(total_ms),
                )),
        );
        true
    }

    /// The old renderer declined to start (aggregate only). Stale attempts are
    /// ignored so a late reply cannot release a newer claim.
    pub fn record_deferred(
        &self,
        sink: &dyn RecreateMenuSink,
        attempt: u64,
        reason: DeferReason,
    ) -> bool {
        self.release_claim(sink, attempt, "deferred", reason.token())
    }

    /// The old renderer never answered the claim.
    pub fn expire_prepare(&self, sink: &dyn RecreateMenuSink, attempt: u64) -> bool {
        self.release_claim(sink, attempt, "deferred", "prepare_timeout")
    }

    /// The prepared renderer hands over its state; the claimed attempt moves
    /// on to teardown. Stale attempts are rejected without touching the active
    /// claim.
    pub fn begin(
        &self,
        sink: &dyn RecreateMenuSink,
        attempt: u64,
        handoff: RendererHandoff,
    ) -> Result<u64, BeginRejection> {
        let (admitted, released_total_ms) = {
            let mut inner = self.lock();
            if !self.supported {
                (Err(BeginRejection::Unsupported), None)
            } else if inner.phase == RecreatePhase::Idle {
                (Err(BeginRejection::NotRequested), None)
            } else if inner.phase != RecreatePhase::Preparing {
                (Err(BeginRejection::AlreadyRunning), None)
            } else if inner.attempt != attempt {
                (Err(BeginRejection::StaleAttempt), None)
            } else if serde_json::to_vec(&handoff)
                .map(|bytes| bytes.len() > MAX_HANDOFF_BYTES)
                .unwrap_or(true)
            {
                let total_ms = inner
                    .release_to_idle(sink, attempt, RecreatePhase::Preparing)
                    .map(|(total_ms, _)| total_ms);
                (Err(BeginRejection::HandoffTooLarge), total_ms)
            } else {
                inner.phase = RecreatePhase::TearingDown;
                inner.handoff = Some(handoff);
                inner.stage_started_at = Some(Instant::now());
                (Ok(inner.attempt), None)
            }
        };
        match admitted {
            Err(BeginRejection::HandoffTooLarge) => {
                if let Some(total_ms) = released_total_ms {
                    record(
                        DiagnosticEvent::new(DiagnosticLevel::Info, DIAGNOSTIC_SOURCE, "outcome")
                            .field(DiagnosticField::token("result", "failed_before_teardown"))
                            .field(DiagnosticField::token("reason", "handoff_too_large"))
                            .field(DiagnosticField::milliseconds(
                                "total_ms",
                                u128::from(total_ms),
                            )),
                    );
                }
            }
            Err(reason) => record_rejected(reason),
            Ok(_) => {}
        }
        admitted
    }

    /// Run teardown and creation for `attempt`.
    pub fn run_swap(
        &self,
        sink: &dyn RecreateMenuSink,
        attempt: u64,
        host: &dyn SwapHost,
    ) -> SwapOutcome {
        {
            let inner = self.lock();
            if inner.attempt != attempt || inner.phase != RecreatePhase::TearingDown {
                return SwapOutcome::Stale;
            }
        }
        if let Err(cause) = host.retire_main_webview() {
            let Some((total_ms, teardown_ms)) =
                self.lock()
                    .release_to_idle(sink, attempt, RecreatePhase::TearingDown)
            else {
                return SwapOutcome::Stale;
            };
            record(
                DiagnosticEvent::new(DiagnosticLevel::Warn, DIAGNOSTIC_SOURCE, "outcome")
                    .field(DiagnosticField::token("result", "failed_before_teardown"))
                    .field(DiagnosticField::token("cause", cause))
                    .field(DiagnosticField::milliseconds(
                        "teardown_ms",
                        u128::from(teardown_ms),
                    ))
                    .field(DiagnosticField::milliseconds(
                        "total_ms",
                        u128::from(total_ms),
                    )),
            );
            return SwapOutcome::FailedBeforeTeardown { attempt };
        }
        {
            let mut inner = self.lock();
            inner.teardown_ms = elapsed_ms(inner.stage_started_at);
            inner.phase = RecreatePhase::Creating;
            inner.stage_started_at = Some(Instant::now());
        }
        record(
            DiagnosticEvent::new(DiagnosticLevel::Info, DIAGNOSTIC_SOURCE, "stage")
                .field(DiagnosticField::token("stage", "teardown"))
                .field(DiagnosticField::token("result", "ok"))
                .field(DiagnosticField::milliseconds(
                    "elapsed_ms",
                    u128::from(self.lock().teardown_ms),
                )),
        );
        self.create(attempt, host, CREATE_ATTEMPTS_BEFORE_PROMPT)
    }

    /// Retry creation after a failed-after-teardown attempt (the user chose
    /// Retry). Returns `Stale` when there is nothing to retry.
    pub fn retry_after_teardown(&self, host: &dyn SwapHost) -> SwapOutcome {
        let attempt = {
            let mut inner = self.lock();
            if inner.phase != RecreatePhase::FailedAfterTeardown {
                return SwapOutcome::Stale;
            }
            inner.phase = RecreatePhase::Creating;
            inner.stage_started_at = Some(Instant::now());
            inner.attempt
        };
        self.create(attempt, host, 1)
    }

    fn create(&self, attempt: u64, host: &dyn SwapHost, tries: u32) -> SwapOutcome {
        let mut last_cause = "not_attempted";
        for _ in 0..tries {
            {
                let mut inner = self.lock();
                if inner.attempt != attempt || inner.phase != RecreatePhase::Creating {
                    return SwapOutcome::Stale;
                }
                inner.create_attempts += 1;
            }
            match host.create_main_webview() {
                Ok(()) => {
                    let (create_ms, create_attempts) = {
                        let mut inner = self.lock();
                        inner.create_ms = elapsed_ms(inner.stage_started_at);
                        inner.phase = RecreatePhase::AwaitingRenderer;
                        inner.stage_started_at = Some(Instant::now());
                        (inner.create_ms, inner.create_attempts)
                    };
                    record(
                        DiagnosticEvent::new(DiagnosticLevel::Info, DIAGNOSTIC_SOURCE, "stage")
                            .field(DiagnosticField::token("stage", "create"))
                            .field(DiagnosticField::token("result", "ok"))
                            .field(DiagnosticField::count(
                                "attempts",
                                u64::from(create_attempts),
                            ))
                            .field(DiagnosticField::milliseconds(
                                "elapsed_ms",
                                u128::from(create_ms),
                            )),
                    );
                    return SwapOutcome::Created { attempt };
                }
                Err(cause) => last_cause = cause,
            }
        }
        let (create_attempts, total_ms) = {
            let mut inner = self.lock();
            inner.phase = RecreatePhase::FailedAfterTeardown;
            (inner.create_attempts, elapsed_ms(inner.started_at))
        };
        record(
            DiagnosticEvent::new(DiagnosticLevel::Error, DIAGNOSTIC_SOURCE, "outcome")
                .field(DiagnosticField::token("result", "failed_after_teardown"))
                .field(DiagnosticField::token("cause", last_cause))
                .field(DiagnosticField::count(
                    "attempts",
                    u64::from(create_attempts),
                ))
                .field(DiagnosticField::milliseconds(
                    "total_ms",
                    u128::from(total_ms),
                )),
        );
        SwapOutcome::FailedAfterTeardown
    }

    /// Hand the UI-only state to the new renderer. Exactly once per attempt:
    /// a reloaded or second renderer gets `None` and boots normally.
    /// Restricted to `AwaitingRenderer` so the retiring renderer (still alive
    /// during `TearingDown`/`Creating`) or a timed-out attempt cannot consume it.
    pub fn take_handoff(&self) -> Option<RendererHandoff> {
        let mut inner = self.lock();
        if inner.phase != RecreatePhase::AwaitingRenderer || inner.handoff_taken {
            return None;
        }
        inner.handoff_taken = true;
        inner.handoff.take()
    }

    /// The new renderer finished restoring. Closes the attempt.
    pub fn complete(&self, completion: RendererCompletion) -> bool {
        let (teardown_ms, create_ms, renderer_ms, total_ms) = {
            let mut inner = self.lock();
            if inner.phase != RecreatePhase::AwaitingRenderer || !inner.handoff_taken {
                return false;
            }
            let timings = (
                inner.teardown_ms,
                inner.create_ms,
                elapsed_ms(inner.stage_started_at),
                elapsed_ms(inner.started_at),
            );
            inner.phase = RecreatePhase::Idle;
            inner.completed_attempts += 1;
            inner.handoff = None;
            inner.started_at = None;
            inner.stage_started_at = None;
            timings
        };
        record(
            DiagnosticEvent::new(DiagnosticLevel::Info, DIAGNOSTIC_SOURCE, "outcome")
                .field(DiagnosticField::token("result", "succeeded"))
                .field(DiagnosticField::boolean(
                    "selection_matched",
                    completion.selection_matched,
                ))
                .field(DiagnosticField::token(
                    "viewport_restore",
                    completion.viewport_restore.token(),
                ))
                .field(DiagnosticField::count(
                    "viewport_entries",
                    u64::from(completion.viewport_entries),
                ))
                .field(DiagnosticField::milliseconds(
                    "teardown_ms",
                    u128::from(teardown_ms),
                ))
                .field(DiagnosticField::milliseconds(
                    "create_ms",
                    u128::from(create_ms),
                ))
                .field(DiagnosticField::milliseconds(
                    "renderer_ms",
                    u128::from(renderer_ms),
                ))
                .field(DiagnosticField::milliseconds(
                    "reveal_ms",
                    u128::from(completion.reveal_ms),
                ))
                .field(DiagnosticField::milliseconds(
                    "total_ms",
                    u128::from(total_ms),
                )),
        );
        true
    }

    /// Close an attempt whose renderer never reported completion.
    pub fn expire_renderer(&self, attempt: u64) -> bool {
        let total_ms = {
            let mut inner = self.lock();
            if inner.attempt != attempt || inner.phase != RecreatePhase::AwaitingRenderer {
                return false;
            }
            let total_ms = elapsed_ms(inner.started_at);
            inner.phase = RecreatePhase::Idle;
            inner.handoff = None;
            inner.started_at = None;
            inner.stage_started_at = None;
            total_ms
        };
        record(
            DiagnosticEvent::new(DiagnosticLevel::Warn, DIAGNOSTIC_SOURCE, "outcome")
                .field(DiagnosticField::token("result", "renderer_timeout"))
                .field(DiagnosticField::milliseconds(
                    "total_ms",
                    u128::from(total_ms),
                )),
        );
        true
    }

    #[cfg(test)]
    fn phase(&self) -> RecreatePhase {
        self.lock().phase
    }
}

fn record(event: DiagnosticEvent) {
    koushi_diagnostics::record(event);
}

fn record_rejected(reason: BeginRejection) {
    record(
        DiagnosticEvent::new(DiagnosticLevel::Info, DIAGNOSTIC_SOURCE, "rejected")
            .field(DiagnosticField::token("reason", reason.token())),
    );
}

#[cfg(target_os = "macos")]
pub(crate) use tauri_host::{menu_picked, show_notice, spawn_swap, sync_menu};

#[cfg(target_os = "macos")]
mod tauri_host {
    use super::{RecoveryLabels, SwapHost, SwapOutcome, WebviewRecreateCoordinator};
    use std::sync::Arc;
    use std::time::Duration;
    use tauri::{AppHandle, Emitter, LogicalPosition, Manager, Runtime};

    /// The label shared by the main window and its webview.
    const MAIN_WEBVIEW_LABEL: &str = "main";
    /// The renderer's answer to a menu pick (prepare or defer).
    const PREPARE_TIMEOUT: Duration = Duration::from_secs(15);
    /// How long the new renderer may take to report completion before the
    /// attempt is closed as `renderer_timeout` and the action is free again.
    const RENDERER_COMPLETION_TIMEOUT: Duration = Duration::from_secs(60);

    pub(crate) struct TauriSwapHost<R: Runtime> {
        pub(crate) app: AppHandle<R>,
    }

    impl<R: Runtime> SwapHost for TauriSwapHost<R> {
        fn retire_main_webview(&self) -> Result<(), &'static str> {
            let webview = self
                .app
                .get_webview(MAIN_WEBVIEW_LABEL)
                .ok_or("webview_missing")?;
            // Closing removes the label, its JS listeners and its IPC channel
            // entries from the manager; wry removes the WKWebView from the
            // window's view hierarchy and releases it. The native window and
            // its `on_window_event` handler are untouched, so this is not a
            // window destruction and Core shutdown is not entered.
            webview.close().map_err(|_| "close_failed")
        }

        fn create_main_webview(&self) -> Result<(), &'static str> {
            let window = self
                .app
                .get_window(MAIN_WEBVIEW_LABEL)
                .ok_or("window_missing")?;
            let config = self
                .app
                .config()
                .app
                .windows
                .iter()
                .find(|config| config.label == MAIN_WEBVIEW_LABEL)
                .ok_or("config_missing")?
                .clone();
            let scale = window.scale_factor().map_err(|_| "window_unavailable")?;
            let size = window
                .inner_size()
                .map_err(|_| "window_unavailable")?
                .to_logical::<f64>(scale);
            // Same label as before: the `default` capability and every
            // `get_webview_window("main")` caller resolve to the replacement.
            // `on_page_load` runs for it, which releases the old renderer's
            // media leases (#2605) and re-arms viewport sync.
            let builder = tauri::webview::WebviewBuilder::from_config(&config).auto_resize();
            window
                .add_child(builder, LogicalPosition::new(0.0, 0.0), size)
                .map(|webview| {
                    // A child webview is not made first responder on creation;
                    // give it keyboard focus so shortcuts and typing resume.
                    let _ = webview.set_focus();
                })
                .map_err(|_| "create_failed")
        }
    }

    impl<R: Runtime> super::RecreateMenuSink for AppHandle<R> {
        fn set_recreate_webview_enabled(&self, enabled: bool) {
            crate::desktop_menu::set_recreate_webview_enabled(self, enabled);
        }

        fn notify_attempt_ended(&self, attempt: u64) {
            let _ = self.emit(
                crate::desktop_menu::MENU_EVENT_NAME,
                super::attempt_ended_payload(attempt),
            );
        }
    }

    /// Disable the menu item for the whole attempt; enable it when idle.
    pub(crate) fn sync_menu<R: Runtime>(
        app: &AppHandle<R>,
        coordinator: &WebviewRecreateCoordinator,
    ) {
        super::sync_menu_state(app, coordinator);
    }

    /// The user picked "Recreate WebView (Experimental)". One pick claims one
    /// attempt; picks while it runs are ignored (the item is disabled too).
    pub(crate) fn menu_picked<R: Runtime>(
        app: &AppHandle<R>,
        coordinator: Arc<WebviewRecreateCoordinator>,
    ) {
        let Ok(attempt) = coordinator.claim() else {
            return;
        };
        sync_menu(app, &coordinator);
        if app
            .emit(
                crate::desktop_menu::MENU_EVENT_NAME,
                super::menu_action_payload(attempt),
            )
            .is_err()
        {
            coordinator.expire_prepare(app, attempt);
            sync_menu(app, &coordinator);
            return;
        }
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(PREPARE_TIMEOUT).await;
            if coordinator.expire_prepare(&app, attempt) {
                sync_menu(&app, &coordinator);
            }
        });
    }

    /// Run the swap off the main thread (`add_child` blocks on the event loop)
    /// after giving the old renderer time to receive the command reply.
    /// Readiness is intentionally not re-checked after the 150 ms delay: Core
    /// already owns persisted drafts and the outbox, and the old renderer stays
    /// fenced off until teardown succeeds or reports `FailedBeforeTeardown`.
    pub(crate) fn spawn_swap<R: Runtime>(
        app: AppHandle<R>,
        coordinator: Arc<WebviewRecreateCoordinator>,
        attempt: u64,
    ) {
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(Duration::from_millis(150)).await;
            let host_app = app.clone();
            let swap_coordinator = Arc::clone(&coordinator);
            let outcome = tauri::async_runtime::spawn_blocking(move || {
                let host = TauriSwapHost {
                    app: host_app.clone(),
                };
                swap_coordinator.run_swap(&host_app, attempt, &host)
            })
            .await
            .unwrap_or(SwapOutcome::Stale);
            after_swap(app, coordinator, outcome);
        });
    }

    fn after_swap<R: Runtime>(
        app: AppHandle<R>,
        coordinator: Arc<WebviewRecreateCoordinator>,
        outcome: SwapOutcome,
    ) {
        super::apply_swap_outcome(&app, &coordinator);
        match outcome {
            SwapOutcome::Created { attempt } => {
                tauri::async_runtime::spawn(async move {
                    tokio::time::sleep(RENDERER_COMPLETION_TIMEOUT).await;
                    if coordinator.expire_renderer(attempt) {
                        sync_menu(&app, &coordinator);
                    }
                });
            }
            SwapOutcome::FailedAfterTeardown => offer_recovery(app, coordinator),
            SwapOutcome::FailedBeforeTeardown { .. } | SwapOutcome::Stale => {}
        }
    }

    /// A short native notice (deferral) with renderer-localized text.
    pub(crate) fn show_notice<R: Runtime>(app: &AppHandle<R>, message: String) {
        use tauri_plugin_dialog::{DialogExt, MessageDialogKind};
        if message.trim().is_empty() {
            return;
        }
        let mut builder = app.dialog().message(message).kind(MessageDialogKind::Info);
        if let Some(window) = app.get_window(MAIN_WEBVIEW_LABEL) {
            builder = builder.parent(&window);
        }
        builder.show(|_| {});
    }

    /// The window has no webview: ask natively. Retry creates a webview again;
    /// Quit takes the ordinary exit path, which persists geometry and drains
    /// Core like any other quit.
    fn offer_recovery<R: Runtime>(app: AppHandle<R>, coordinator: Arc<WebviewRecreateCoordinator>) {
        use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};
        let labels = coordinator
            .recovery_labels()
            .unwrap_or_else(|| RecoveryLabels {
                title: "Recreate WebView (Experimental) failed".to_owned(),
                message: "Koushi could not create a new view for this window. Your account, \
                      rooms and drafts are saved. Retry, or quit and open Koushi again."
                    .to_owned(),
                retry: "Retry".to_owned(),
                quit: "Quit".to_owned(),
            });
        let dialog_app = app.clone();
        let mut builder = app
            .dialog()
            .message(labels.message)
            .title(labels.title)
            .kind(MessageDialogKind::Error)
            .buttons(MessageDialogButtons::OkCancelCustom(
                labels.retry,
                labels.quit,
            ));
        if let Some(window) = app.get_window(MAIN_WEBVIEW_LABEL) {
            builder = builder.parent(&window);
        }
        builder.show(move |retry| {
            if retry {
                let app = dialog_app.clone();
                tauri::async_runtime::spawn(async move {
                    let host_app = app.clone();
                    let swap_coordinator = Arc::clone(&coordinator);
                    let outcome = tauri::async_runtime::spawn_blocking(move || {
                        swap_coordinator.retry_after_teardown(&TauriSwapHost { app: host_app })
                    })
                    .await
                    .unwrap_or(SwapOutcome::Stale);
                    after_swap(app, coordinator, outcome);
                });
            } else {
                crate::request_application_exit(&dialog_app);
            }
        });
    }
}

#[cfg(test)]
#[path = "webview_recreate_tests.rs"]
mod tests;
