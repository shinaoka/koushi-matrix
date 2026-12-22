//! The MCP bridge in this client. `koushi_mcp_host::desktop` owns the bridge,
//! its switch, the launcher and the registration; this module forwards the
//! broker's state to the WebView and asks for attention when an approval is
//! waiting.

use std::path::PathBuf;
use std::sync::Arc;

use koushi_core::account_runtime_manager::AccountRuntimeManager;
use koushi_mcp_host::consent::{ConsentBroker, McpAssistantsState};
use koushi_mcp_host::desktop::AssistantHost;
use tauri::{AppHandle, Emitter, Manager};

pub const MCP_EVENT_NAME: &str = "koushi-desktop://mcp";

/// Tauri-managed owner of the broker and the running bridge.
pub(crate) type McpController = Arc<AssistantHost>;

/// Creates the broker and starts following the `mcp.enabled` setting.
pub(crate) fn install(app: &AppHandle, runtime: Arc<AccountRuntimeManager>, data_dir: PathBuf) {
    let executable = tauri::utils::platform::current_exe().ok();
    let host = AssistantHost::new(data_dir, executable.as_deref());
    app.manage::<McpController>(Arc::clone(&host));
    spawn_forwarder(app.clone(), Arc::clone(&host.broker));
    tauri::async_runtime::spawn(host.follow_setting(runtime));
}

/// Forwards every state change to the WebView and draws attention to a newly
/// waiting approval. Attention never forces focus: an assistant must not be
/// able to pull keyboard input into the dialog.
fn spawn_forwarder(app: AppHandle, broker: Arc<ConsentBroker>) {
    let mut state = broker.subscribe();
    tauri::async_runtime::spawn(async move {
        let mut newest_request = 0;
        loop {
            let current: McpAssistantsState = state.borrow_and_update().clone();
            let newest = current
                .pending
                .iter()
                .map(|pending| pending.request_id)
                .max()
                .unwrap_or(0);
            if newest > newest_request {
                newest_request = newest;
                request_attention(&app);
            }
            let _ = app.emit(MCP_EVENT_NAME, &current);
            if state.changed().await.is_err() {
                return;
            }
        }
    });
}

fn request_attention(app: &AppHandle) {
    let Some(window) = app.get_webview_window("main") else {
        return;
    };
    if !window.is_visible().unwrap_or(true) {
        let _ = window.show();
    }
    if window.is_minimized().unwrap_or(false) {
        let _ = window.unminimize();
    }
    let _ = window.request_user_attention(Some(tauri::UserAttentionType::Informational));
}
