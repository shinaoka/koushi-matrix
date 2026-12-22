//! Commands for the AI assistants settings page and approval dialog (#1536).
//! The consent broker owns every decision; these only forward the user's
//! answers and return closed outcome codes.

use koushi_mcp_host::Need;
use koushi_mcp_host::consent::{AnswerOutcome, McpAssistantsState};
use koushi_mcp_host::desktop::extension::ExtensionOutcome;
use koushi_mcp_host::desktop::register::RegisterOutcome;
use koushi_mcp_host::registration::RegistrationClient;
use tauri::{AppHandle, Manager, State};
use tauri_plugin_opener::OpenerExt;

use crate::mcp::McpController;

/// The icon the extension shows in Claude Desktop.
const ICON: &[u8] = include_bytes!("../../icons/icon.png");

/// The current state, after re-reading the grant store so a hand edit shows.
#[tauri::command]
pub fn get_mcp_assistants_state(state: State<'_, McpController>) -> McpAssistantsState {
    state.broker.refresh()
}

/// Answers one approval. Returns `applied`, `stale` (already answered or
/// expired), or `store_failed` (the grant could not be saved).
#[tauri::command]
pub async fn answer_mcp_approval(
    state: State<'_, McpController>,
    request_id: u64,
    allow: bool,
) -> Result<&'static str, ()> {
    Ok(match state.broker.answer(request_id, allow).await {
        AnswerOutcome::Applied => "applied",
        AnswerOutcome::Stale => "stale",
        AnswerOutcome::StoreFailed => "store_failed",
    })
}

/// Turns one permission on or off for one assistant and account. A failure
/// is reported through the state's `store` status.
#[tauri::command]
pub async fn set_mcp_permission(
    state: State<'_, McpController>,
    client_name: String,
    account_id: String,
    need: Need,
    allowed: bool,
) -> Result<(), ()> {
    state
        .broker
        .set_permission(&client_name, &account_id, need, allowed)
        .await
        .map_err(|_| ())
}

/// Removes an assistant's grants, open approvals, and remembered denials.
#[tauri::command]
pub async fn remove_mcp_assistant(
    state: State<'_, McpController>,
    client_name: String,
) -> Result<(), ()> {
    state
        .broker
        .remove_client(&client_name)
        .await
        .map_err(|_| ())
}

/// Runs `client`'s own registration CLI with the bundled launcher. The webview
/// names only the client; the command is rebuilt here. One at a time.
#[tauri::command]
pub async fn register_mcp_client(
    state: State<'_, McpController>,
    client: RegistrationClient,
) -> Result<RegisterOutcome, ()> {
    Ok(state.register(client).await)
}

/// Writes the Claude Desktop extension to the Downloads folder (or Koushi's
/// data folder) and opens it.
#[tauri::command]
pub async fn create_claude_desktop_extension(
    app: AppHandle,
    state: State<'_, McpController>,
) -> Result<ExtensionOutcome, ()> {
    let downloads = app.path().download_dir().ok();
    let open = |path: &str| app.opener().open_path(path, None::<&str>).is_ok();
    Ok(state
        .create_extension(env!("CARGO_PKG_VERSION"), ICON, downloads, open)
        .await)
}
