//! #2545 stage 4: the typed display demand operations. Tauri transports
//! them to the account runtime's display demand service and makes no
//! admission or retry decision of its own.

use koushi_protocol::display_demand::{
    CloseDisplayView, CloseMediaHandle, DisplayDemandReply, DisplayRendererConnectionId,
    DisplayViewId, OpenDisplayView, OpenMediaHandle, OpenMediaHandleOutcome, RenewDisplayView,
    ReplaceAck, ReplaceDisplayDemand,
};

use super::*;

const UNAVAILABLE: &str = "display demand is unavailable";

/// A WebView load begins a renderer connection; it retires every view of
/// the previous connection on this account.
#[tauri::command]
pub async fn begin_display_renderer_connection(
    account_tab_id: Option<String>,
    state: State<'_, CoreRuntimeState>,
) -> Result<DisplayRendererConnectionId, String> {
    account_connection(state.inner(), account_tab_id.as_deref())
        .await?
        .display_demand()
        .begin_renderer_connection()
        .await
        .map_err(|_| UNAVAILABLE.to_owned())
}

#[tauri::command]
pub async fn open_display_view(
    account_tab_id: Option<String>,
    request: OpenDisplayView,
    state: State<'_, CoreRuntimeState>,
) -> Result<DisplayDemandReply<DisplayViewId>, String> {
    account_connection(state.inner(), account_tab_id.as_deref())
        .await?
        .display_demand()
        .open_view(request)
        .await
        .map(DisplayDemandReply::from)
        .map_err(|_| UNAVAILABLE.to_owned())
}

#[tauri::command]
pub async fn replace_display_demand(
    account_tab_id: Option<String>,
    request: ReplaceDisplayDemand,
    state: State<'_, CoreRuntimeState>,
) -> Result<DisplayDemandReply<ReplaceAck>, String> {
    account_connection(state.inner(), account_tab_id.as_deref())
        .await?
        .display_demand()
        .replace_demand(request)
        .await
        .map(DisplayDemandReply::from)
        .map_err(|_| UNAVAILABLE.to_owned())
}

#[tauri::command]
pub async fn renew_display_view(
    account_tab_id: Option<String>,
    request: RenewDisplayView,
    state: State<'_, CoreRuntimeState>,
) -> Result<DisplayDemandReply<()>, String> {
    account_connection(state.inner(), account_tab_id.as_deref())
        .await?
        .display_demand()
        .renew_view(request)
        .await
        .map(DisplayDemandReply::from)
        .map_err(|_| UNAVAILABLE.to_owned())
}

/// A late or repeated close is a no-op (`false`).
#[tauri::command]
pub async fn close_display_view(
    account_tab_id: Option<String>,
    request: CloseDisplayView,
    state: State<'_, CoreRuntimeState>,
) -> Result<bool, String> {
    account_connection(state.inner(), account_tab_id.as_deref())
        .await?
        .display_demand()
        .close_view(request)
        .await
        .map_err(|_| UNAVAILABLE.to_owned())
}

#[tauri::command]
pub async fn open_media_handle(
    account_tab_id: Option<String>,
    request: OpenMediaHandle,
    state: State<'_, CoreRuntimeState>,
) -> Result<OpenMediaHandleOutcome, String> {
    account_connection(state.inner(), account_tab_id.as_deref())
        .await?
        .display_demand()
        .open_media_handle(request)
        .await
        .map_err(|_| UNAVAILABLE.to_owned())
}

#[tauri::command]
pub async fn close_media_handle(
    account_tab_id: Option<String>,
    request: CloseMediaHandle,
    state: State<'_, CoreRuntimeState>,
) -> Result<bool, String> {
    account_connection(state.inner(), account_tab_id.as_deref())
        .await?
        .display_demand()
        .close_media_handle(request)
        .await
        .map_err(|_| UNAVAILABLE.to_owned())
}

#[cfg(test)]
#[path = "display_demand_wire_tests.rs"]
mod wire_tests;
