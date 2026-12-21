//! #2626: commands for the experimental Recreate WebView action. See
//! `crate::webview_recreate` for the lifecycle and its failure contract. The
//! action starts only from the macOS app-menu item; these commands let the
//! renderer that received the pick prepare (or defer) it, and let the
//! replacement renderer restore and report.

use std::sync::Arc;

use tauri::{AppHandle, State};

use crate::webview_recreate::{
    BeginRejection, DeferReason, RecoveryLabels, RecreateAvailability, RendererCompletion,
    RendererHandoff, WebviewRecreateCoordinator,
};

pub(crate) type WebviewRecreateState = Arc<WebviewRecreateCoordinator>;

#[cfg(target_os = "macos")]
fn sync_menu(app: &AppHandle, state: &WebviewRecreateState) {
    crate::webview_recreate::sync_menu(app, state);
}

#[cfg(not(target_os = "macos"))]
fn sync_menu(_app: &AppHandle, _state: &WebviewRecreateState) {}

#[tauri::command]
pub fn get_webview_recreate_availability(
    state: State<'_, WebviewRecreateState>,
) -> RecreateAvailability {
    state.availability()
}

/// The renderer that received the menu pick cannot hand over safely now.
/// `notice` is the localized explanation shown natively.
#[tauri::command]
pub fn record_webview_recreate_deferred(
    app: AppHandle,
    state: State<'_, WebviewRecreateState>,
    reason: DeferReason,
    notice: String,
) -> bool {
    let released = state.record_deferred(reason);
    sync_menu(&app, state.inner());
    #[cfg(target_os = "macos")]
    if released {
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
    handoff: RendererHandoff,
    recovery: RecoveryLabels,
) -> Result<u64, BeginRejection> {
    state.set_recovery_labels(recovery);
    let admitted = state.begin(handoff);
    sync_menu(&app, state.inner());
    let attempt = admitted?;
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
    sync_menu(&app, state.inner());
    completed
}
