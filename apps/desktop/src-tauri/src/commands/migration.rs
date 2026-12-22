//! Local-app decryption key import (#1871): detection and staging commands.
//!
//! Locating another application's local data and extracting its keys is
//! platform work and lives in [`koushi_migration`]. The import itself is a Core
//! command, so what Koushi keeps from the staged keys stays in Core.

use super::*;
use crate::commands::e2ee::build_import_migrated_room_keys_command;
use koushi_migration::ElementImport;
use koushi_migration::MigrationSources;

/// Detected local sources with counts. Read-only: nothing is imported. Element X
/// reports only how much it found and why it cannot be imported.
#[tauri::command]
pub async fn migration_detect_sources() -> Result<MigrationSources, String> {
    tokio::task::spawn_blocking(|| koushi_migration::detect_sources(ElementImport::OptIn))
        .await
        .map_err(|_| "migration detection failed".to_owned())
}

#[tauri::command]
pub async fn migration_import_element_desktop(
    account_tab_id: Option<String>,
    app: AppHandle,
    state: State<'_, CoreRuntimeState>,
) -> Result<MigrationImportAdmission, String> {
    // Resolve the tab's request id and Ready session user id first: a signed-out
    // window must not relaunch the user's Element just to discover it cannot
    // import, and Element's active account must match this session before any
    // room keys are exported (#1879 P0-3).
    let (tab_id, request_id, expected_user_id) =
        request_id_and_ready_user_id(state.inner(), account_tab_id.as_deref()).await?;
    let staged = koushi_migration::stage_element_desktop(&expected_user_id, ElementImport::OptIn)
        .await
        .map_err(|error| error.to_string())?;
    // Re-check the tab's session after the export completes so an account switch
    // or sign-out while Element was exporting cannot import into another session.
    let current_user_id = ready_user_id_for_tab(state.inner(), &tab_id)
        .await
        .inspect_err(|_| discard_staging(&staged))?;
    if current_user_id != expected_user_id {
        discard_staging(&staged);
        return Err(koushi_migration::MigrationError::Rejected.to_string());
    }
    let admission = import_staged_keys(state.inner(), request_id, &staged).await?;
    update_qa_window_title_from_state(&app, state.inner()).await;
    Ok(admission)
}

pub(super) fn ready_session_user_id(
    snapshot: &koushi_state::AppState,
) -> Result<String, koushi_migration::MigrationError> {
    match &snapshot.session {
        koushi_state::SessionState::Ready(info) if !info.user_id.trim().is_empty() => {
            Ok(info.user_id.clone())
        }
        _ => Err(koushi_migration::MigrationError::Rejected),
    }
}

pub(super) async fn request_id_and_ready_user_id(
    state: &CoreRuntimeState,
    account_tab_id: Option<&str>,
) -> Result<(String, koushi_protocol::RequestId, String), String> {
    let (tab_id, connection) = match account_tab_id {
        Some(id) => {
            state
                .connection
                .lock_for_tab_id(
                    &koushi_core::account_runtime_manager::AccountTabId::from_string(id.to_owned()),
                )
                .await?
        }
        None => state.connection.lock_with_tab_id().await,
    };
    let user_id = ready_session_user_id(&connection.snapshot()).map_err(|err| err.to_string())?;
    let request_id = connection.next_request_id();
    Ok((tab_id, request_id, user_id))
}

async fn ready_user_id_for_tab(state: &CoreRuntimeState, tab_id: &str) -> Result<String, String> {
    let (_, connection) = state
        .connection
        .lock_for_tab_id(
            &koushi_core::account_runtime_manager::AccountTabId::from_string(tab_id.to_owned()),
        )
        .await?;
    ready_session_user_id(&connection.snapshot()).map_err(|err| err.to_string())
}

/// Keys staged for Core, plus the admission the import command returned.
/// Imported counts arrive with the room-key import events.
#[derive(Debug, Serialize)]
pub struct MigrationImportAdmission {
    pub(crate) admission: FrontendCommandAdmission,
    pub(crate) staged_keys: u64,
    pub(crate) staged_rooms: u64,
}

pub(super) async fn import_staged_keys(
    state: &CoreRuntimeState,
    request_id: koushi_protocol::RequestId,
    staged: &koushi_migration::StagedRoomKeys,
) -> Result<MigrationImportAdmission, String> {
    let command_handle = command_handle_for_request(state, request_id)
        .await
        .inspect_err(|_| {
            // Core never saw the command, so it will not delete the file either.
            discard_staging(staged);
        })?;
    let submitted = tokio::time::timeout(
        CORE_COMMAND_SUBMIT_TIMEOUT,
        command_handle.command_with_native_artifact_and_admission(
            build_import_migrated_room_keys_command(request_id),
            NativeArtifactKind::MigratedRoomKeysStaging,
            staged.path.clone(),
        ),
    )
    .await;
    // #1879: Core hands the artifact back when it rejects the command before a
    // handler can take it — a session that is not ready rejects at admission.
    // The import never started and the staging file is already deleted, so the
    // rejected command must fail instead of returning an admission.
    let rejected = command_handle
        .take_native_artifact_rejection(request_id, NativeArtifactKind::MigratedRoomKeysStaging);
    let admission = match submitted {
        Ok(Ok(admission)) => admission,
        Ok(Err(error)) => {
            discard_staging(staged);
            return Err(format!("command submit failed: {error}"));
        }
        Err(_) => {
            // #1879: Core may still reject the command after this timeout; its
            // rejection record would then wait until the account runtime ends.
            // Abandoning releases the registration (deleting the staging file)
            // and clears the record, so a late rejection finds nothing.
            command_handle
                .abandon_native_artifact(request_id, NativeArtifactKind::MigratedRoomKeysStaging);
            discard_staging(staged);
            return Err("command submit timed out".to_owned());
        }
    };
    if rejected {
        return Err(koushi_migration::MigrationError::Rejected.to_string());
    }
    Ok(MigrationImportAdmission {
        admission: FrontendCommandAdmission::from_core(admission),
        staged_keys: staged.keys,
        staged_rooms: staged.rooms,
    })
}

/// Core deletes the staging file after the import, and when it rejects the
/// command before a handler takes it; this runs only when the command never
/// reached Core at all.
fn discard_staging(staged: &koushi_migration::StagedRoomKeys) {
    let _ = std::fs::remove_file(&staged.path);
}
