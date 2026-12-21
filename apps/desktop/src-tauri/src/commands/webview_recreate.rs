//! #2626: commands for the experimental Recreate WebView diagnostic. See
//! `crate::webview_recreate` for the lifecycle and its failure contract.

use std::sync::Arc;

use tauri::{AppHandle, State};

use crate::webview_recreate::{
    BeginRejection, DeferReason, RecreateAvailability, RendererCompletion, RendererHandoff,
    WebviewRecreateCoordinator,
};

pub(crate) type WebviewRecreateState = Arc<WebviewRecreateCoordinator>;

#[tauri::command]
pub fn get_webview_recreate_availability(
    state: State<'_, WebviewRecreateState>,
) -> RecreateAvailability {
    state.availability()
}

#[tauri::command]
pub fn set_webview_recreate_opt_in(
    state: State<'_, WebviewRecreateState>,
    opted_in: bool,
) -> RecreateAvailability {
    state.set_opt_in(opted_in)
}

#[tauri::command]
pub fn record_webview_recreate_deferred(
    state: State<'_, WebviewRecreateState>,
    reason: DeferReason,
) {
    state.record_deferred(reason);
}

/// Admit one attempt and schedule the swap. The reply reaches the old renderer
/// before teardown; on rejection the old renderer simply continues.
#[tauri::command]
pub fn request_webview_recreate(
    app: AppHandle,
    state: State<'_, WebviewRecreateState>,
    handoff: RendererHandoff,
) -> Result<u64, BeginRejection> {
    let attempt = state.begin(handoff)?;
    #[cfg(feature = "webview-recreate")]
    crate::webview_recreate::spawn_swap(app, Arc::clone(state.inner()), attempt);
    #[cfg(not(feature = "webview-recreate"))]
    let _ = app;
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
    state: State<'_, WebviewRecreateState>,
    completion: RendererCompletion,
) -> bool {
    state.complete(completion)
}
