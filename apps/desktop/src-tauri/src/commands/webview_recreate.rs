//! #2626: commands for the experimental Recreate WebView action. See
//! `crate::webview_recreate` for the lifecycle and its failure contract. The
//! action starts only from the macOS app-menu item; these commands let the
//! renderer that received the pick prepare (or defer) it, and let the
//! replacement renderer restore and report.

use std::sync::Arc;

use tauri::{AppHandle, State};

use crate::webview_recreate::{
    BeginRejection, DeferReason, RecoveryLabels, RecreateMenuSink, RendererCompletion,
    RendererHandoff, WebviewRecreateCoordinator, request_handoff, sync_menu_state,
};

pub(crate) type WebviewRecreateState = Arc<WebviewRecreateCoordinator>;

#[cfg(target_os = "macos")]
fn menu_sink(app: &AppHandle) -> &dyn RecreateMenuSink {
    app
}

#[cfg(not(target_os = "macos"))]
static NOOP_MENU_SINK: crate::webview_recreate::NoopMenuSink =
    crate::webview_recreate::NoopMenuSink;

#[cfg(not(target_os = "macos"))]
fn menu_sink(_app: &AppHandle) -> &'static dyn RecreateMenuSink {
    &NOOP_MENU_SINK
}

/// The renderer that received the menu pick cannot hand over safely now.
/// `notice` is the localized explanation shown natively. Stale attempts are
/// ignored without touching the active claim or showing a notice.
#[tauri::command]
pub fn record_webview_recreate_deferred(
    app: AppHandle,
    state: State<'_, WebviewRecreateState>,
    attempt: u64,
    reason: DeferReason,
    notice: String,
) -> bool {
    let released = state.record_deferred(menu_sink(&app), attempt, reason);
    if released {
        sync_menu_state(menu_sink(&app), state.inner());
        #[cfg(target_os = "macos")]
        crate::webview_recreate::show_notice(&app, notice);
    }
    #[cfg(not(target_os = "macos"))]
    let _ = notice;
    released
}

/// Hand over the prepared state and schedule the swap. The reply reaches the
/// old renderer before teardown; on rejection the old renderer simply continues.
#[tauri::command]
pub fn request_webview_recreate(
    app: AppHandle,
    state: State<'_, WebviewRecreateState>,
    attempt: u64,
    handoff: RendererHandoff,
    recovery: RecoveryLabels,
) -> Result<u64, BeginRejection> {
    let attempt = request_handoff(menu_sink(&app), state.inner(), attempt, handoff, recovery)?;
    #[cfg(target_os = "macos")]
    crate::webview_recreate::spawn_swap(app, Arc::clone(state.inner()), attempt);
    Ok(attempt)
}

/// One-shot: only the first renderer after a successful swap gets the handoff.
#[tauri::command]
pub fn take_webview_recreate_handoff(
    state: State<'_, WebviewRecreateState>,
) -> Option<RendererHandoff> {
    state.take_handoff()
}

#[tauri::command]
pub fn complete_webview_recreate(
    app: AppHandle,
    state: State<'_, WebviewRecreateState>,
    completion: RendererCompletion,
) -> bool {
    let completed = state.complete(completion);
    sync_menu_state(menu_sink(&app), state.inner());
    completed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::webview_recreate::{MAX_HANDOFF_BYTES, NoopMenuSink};

    fn labels(tag: &str) -> RecoveryLabels {
        RecoveryLabels {
            title: format!("title-{tag}"),
            message: format!("message-{tag}"),
            retry: format!("retry-{tag}"),
            quit: format!("quit-{tag}"),
        }
    }

    #[test]
    fn rejected_begin_never_overwrites_recovery_labels() {
        let coordinator = WebviewRecreateCoordinator::new(true);
        let original = labels("original");
        coordinator.set_recovery_labels(original.clone());

        let sink = NoopMenuSink;

        // NotRequested leaves recovery labels untouched.
        assert_eq!(
            request_handoff(
                &sink,
                &coordinator,
                1,
                RendererHandoff::default(),
                labels("unrequested")
            ),
            Err(BeginRejection::NotRequested)
        );
        assert_eq!(coordinator.recovery_labels(), Some(original.clone()));

        // StaleAttempt leaves recovery labels untouched.
        let first = coordinator.claim().unwrap();
        assert!(coordinator.expire_prepare(&sink, first));
        let second = coordinator.claim().unwrap();
        assert_eq!(
            request_handoff(
                &sink,
                &coordinator,
                first,
                RendererHandoff::default(),
                labels("stale")
            ),
            Err(BeginRejection::StaleAttempt)
        );
        assert_eq!(coordinator.recovery_labels(), Some(original.clone()));

        // HandoffTooLarge leaves recovery labels untouched.
        let oversized = RendererHandoff {
            viewport: serde_json::Value::String("x".repeat(MAX_HANDOFF_BYTES + 1)),
            ..RendererHandoff::default()
        };
        assert_eq!(
            request_handoff(&sink, &coordinator, second, oversized, labels("oversized")),
            Err(BeginRejection::HandoffTooLarge)
        );
        assert_eq!(coordinator.recovery_labels(), Some(original));

        // An admitted attempt updates recovery labels.
        let third = coordinator.claim().unwrap();
        let accepted = labels("accepted");
        assert_eq!(
            request_handoff(
                &sink,
                &coordinator,
                third,
                RendererHandoff::default(),
                accepted.clone()
            ),
            Ok(third)
        );
        assert_eq!(coordinator.recovery_labels(), Some(accepted.clone()));

        // AlreadyRunning leaves the active attempt's recovery labels untouched.
        assert_eq!(
            request_handoff(
                &sink,
                &coordinator,
                third,
                RendererHandoff::default(),
                labels("running")
            ),
            Err(BeginRejection::AlreadyRunning)
        );
        assert_eq!(coordinator.recovery_labels(), Some(accepted));
    }
}
