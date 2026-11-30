//! Commands for the AI assistants settings page and approval dialog (#1536).
//! The consent broker owns every decision; these only forward the user's
//! answers and return closed outcome codes.

use std::sync::atomic::Ordering;

use koushi_mcp_host::consent::{AnswerOutcome, GrantSubject, McpAssistantsState, ProfileId};
use koushi_mcp_host::registration::{Platform, RegistrationClient};
use koushi_mcp_host::{Need, ProfileError, ProfileGrants, RoomWakeError};
use tauri::{AppHandle, Manager, State};
use tauri_plugin_opener::OpenerExt;

use crate::mcp::McpController;
use crate::mcp::extension::{self, ExtensionOutcome};
use crate::mcp::register::{self, RegisterOutcome};

/// The current state, after re-reading the grant store and the agent profiles
/// so a hand edit, a role change or a deleted secret file shows.
#[tauri::command]
pub async fn get_mcp_assistants_state(
    state: State<'_, McpController>,
) -> Result<McpAssistantsState, ()> {
    state.broker.refresh_profiles(&*state.accounts).await;
    Ok(state.broker.refresh())
}

/// The permissions a new profile starts with. The webview names them; the
/// host decides whether the account may be bound at all.
#[derive(serde::Deserialize)]
pub struct ProfileGrantsInput {
    read: bool,
    send: bool,
    attachments: bool,
    message_actions: bool,
    draft: bool,
}

/// The outcome of creating a profile. Neither the secret nor the path of its
/// `0600` file is here; the launch snippets in the state carry the path.
#[derive(serde::Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CreateProfileOutcome {
    Created { profile_id: String },
    Failed { reason: &'static str },
}

#[derive(serde::Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RevokeProfileOutcome {
    Revoked,
    NotFound,
    Failed,
}

/// Owner action: creates a profile bound to an agent account. Not reachable
/// from remote content (no capability grants it) and not an IPC method.
#[tauri::command]
pub async fn create_agent_profile(
    state: State<'_, McpController>,
    label: String,
    account_id: String,
    grants: ProfileGrantsInput,
) -> Result<CreateProfileOutcome, ()> {
    let grants = ProfileGrants {
        read: grants.read,
        send: grants.send,
        attachments: grants.attachments,
        message_actions: grants.message_actions,
        draft: grants.draft,
    };
    let outcome = match state
        .broker
        .create_profile(&*state.accounts, &label, &account_id, grants)
        .await
    {
        Ok(created) => CreateProfileOutcome::Created {
            profile_id: created.profile_id.as_str().to_owned(),
        },
        Err(error) => CreateProfileOutcome::Failed {
            reason: match error {
                ProfileError::InvalidLabel => "invalid_label",
                ProfileError::NotAgentAccount => "not_agent_account",
                ProfileError::AccountUnavailable => "account_unavailable",
                ProfileError::StoreUnusable(_) => "store_unusable",
                ProfileError::NotFound
                | ProfileError::AccountMismatch
                | ProfileError::InvalidBudget
                | ProfileError::InvalidAllowedRooms
                // The settings page creates profiles with no socket and no
                // state namespaces; these arise only from the host API (#2156,
                // #2160).
                | ProfileError::InvalidSocketPath
                | ProfileError::SocketPathInUse
                | ProfileError::SocketUnavailable
                | ProfileError::InvalidNamespaces
                // Only the owner surface's dispatcher creates a delegate row.
                | ProfileError::SlotInUse
                | ProfileError::Io => "io",
            },
        },
    };
    record(
        "mcp.profile.create",
        match outcome {
            CreateProfileOutcome::Created { .. } => "created",
            CreateProfileOutcome::Failed { reason } => reason,
        },
    );
    Ok(outcome)
}

/// The outcome of setting a room's wake policy (#2133). A refusal is a closed
/// reason, never prose.
#[derive(serde::Serialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SetRoomWakeOutcome {
    Applied,
    Refused { reason: &'static str },
}

/// Owner action: sets one room's wake policy (`all`, `mentions`, `none`) for a
/// profile's agent. The host validates the profile, its account's agent role
/// and that the account has joined the room, then hands Core the settings
/// patch the feed intake reads. Not an IPC method and not reachable from an
/// agent's connection.
#[tauri::command]
pub async fn set_agent_room_wake(
    state: State<'_, McpController>,
    profile_id: String,
    room_id: String,
    policy: koushi_state::RoomWakePolicy,
) -> Result<SetRoomWakeOutcome, ()> {
    let Some(id) = ProfileId::parse(&profile_id) else {
        return Ok(SetRoomWakeOutcome::Refused {
            reason: "profile_not_found",
        });
    };
    let outcome = match state
        .broker
        .set_room_wake(&*state.accounts, &id, &room_id, policy)
        .await
    {
        Ok(()) => SetRoomWakeOutcome::Applied,
        Err(error) => SetRoomWakeOutcome::Refused {
            reason: match error {
                RoomWakeError::ProfileNotFound => "profile_not_found",
                RoomWakeError::AccountUnavailable => "account_unavailable",
                RoomWakeError::NotAgentAccount => "not_agent_account",
                RoomWakeError::RoomNotJoined => "room_not_joined",
                RoomWakeError::Io => "io",
            },
        },
    };
    record(
        "mcp.profile.room_wake",
        match &outcome {
            SetRoomWakeOutcome::Applied => "applied",
            SetRoomWakeOutcome::Refused { reason } => reason,
        },
    );
    Ok(outcome)
}

/// Owner action: revokes a profile. The webview names only the id.
#[tauri::command]
pub async fn revoke_agent_profile(
    state: State<'_, McpController>,
    profile_id: String,
) -> Result<RevokeProfileOutcome, ()> {
    let Some(id) = ProfileId::parse(&profile_id) else {
        return Ok(RevokeProfileOutcome::NotFound);
    };
    let outcome = match state.broker.revoke_profile(&id).await {
        Ok(true) => RevokeProfileOutcome::Revoked,
        Ok(false) => RevokeProfileOutcome::NotFound,
        Err(_) => RevokeProfileOutcome::Failed,
    };
    // Also on `NotFound`: a second press must clear a row that lingers.
    if outcome != RevokeProfileOutcome::Failed {
        state.broker.refresh_profiles(&*state.accounts).await;
    }
    record(
        "mcp.profile.revoke",
        match outcome {
            RevokeProfileOutcome::Revoked => "revoked",
            RevokeProfileOutcome::NotFound => "not_found",
            RevokeProfileOutcome::Failed => "failed",
        },
    );
    Ok(outcome)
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
        .set_permission(
            &GrantSubject::client(&client_name),
            &account_id,
            need,
            allowed,
        )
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
        .remove_subject(&GrantSubject::client(&client_name))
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
    let Some(launcher) = state.launcher_path() else {
        return Ok(RegisterOutcome::LauncherUnavailable);
    };
    if state.registering.swap(true, Ordering::SeqCst) {
        return Ok(RegisterOutcome::InProgress);
    }
    // Cleared on every exit, including a panic or a dropped command future.
    struct Registering<'a>(&'a std::sync::atomic::AtomicBool);
    impl Drop for Registering<'_> {
        fn drop(&mut self) {
            self.0.store(false, Ordering::SeqCst);
        }
    }
    let _registering = Registering(&state.registering);
    let outcome = register::register(client, &launcher).await;
    record("mcp.register", outcome.kind());
    Ok(outcome)
}

/// Writes the Claude Desktop extension to the Downloads folder (or Koushi's
/// data folder) and opens it.
#[tauri::command]
pub async fn create_claude_desktop_extension(
    app: AppHandle,
    state: State<'_, McpController>,
) -> Result<ExtensionOutcome, ()> {
    let platform = Platform::current();
    if platform == Platform::Linux {
        return Ok(ExtensionOutcome::Unsupported);
    }
    let Some(launcher) = state.launcher_path() else {
        return Ok(ExtensionOutcome::LauncherUnavailable);
    };
    let directory = app
        .path()
        .download_dir()
        .ok()
        .filter(|dir| dir.is_dir())
        .or_else(|| crate::app_data_dir().ok().map(|dir| dir.join("mcp")));
    let Some(directory) = directory else {
        return Ok(ExtensionOutcome::WriteFailed);
    };
    let written = tauri::async_runtime::spawn_blocking(move || {
        let bytes = extension::build_bundle(
            std::path::Path::new(&launcher),
            env!("CARGO_PKG_VERSION"),
            platform,
        )?;
        extension::write_bundle(&directory, &bytes)
    })
    .await;
    let Ok(Ok(path)) = written else {
        record("mcp.extension", "write_failed");
        return Ok(ExtensionOutcome::WriteFailed);
    };
    let shown = path.to_string_lossy().into_owned();
    let outcome = match app.opener().open_path(&shown, None::<&str>) {
        Ok(()) => ExtensionOutcome::Opened { path: shown },
        Err(_) => ExtensionOutcome::Saved { path: shown },
    };
    record(
        "mcp.extension",
        match outcome {
            ExtensionOutcome::Opened { .. } => "opened",
            _ => "saved",
        },
    );
    Ok(outcome)
}

// ---- Dispatcher access (owner surface, stage 4) ----------------------------
//
// Owner actions, like the profile commands above: no capability names them, so
// remote content cannot invoke them (see `mcp::capability_tests`), and nothing
// on an agent's or the dispatcher's connection reaches them. The delegate
// secret leaves Rust only in the response of a fresh enable or a rotation; no
// view carries it, and nothing here logs it.

/// What the owner chose in the page's scope form. Where there is no owner
/// surface (not Unix) the commands answer "unsupported" without reading it.
#[cfg_attr(not(unix), allow(dead_code))]
#[derive(serde::Deserialize)]
pub struct OwnerScopeInput {
    pool: std::collections::BTreeMap<String, Vec<String>>,
    templates: std::collections::BTreeMap<String, koushi_mcp_host::GrantFlags>,
    sender_ceiling: std::collections::BTreeMap<String, Vec<String>>,
    socket_group: Option<u32>,
}

/// The result of an owner action, with the view read afterwards so the page
/// draws the new state. `secret` is set only by a fresh credential.
#[derive(serde::Serialize)]
pub struct OwnerActionOutcome {
    ok: bool,
    reason: Option<&'static str>,
    secret: Option<String>,
    count: usize,
    view: koushi_mcp_host::OwnerSurfaceView,
}

/// `Preview` is built only where the surface exists; elsewhere every preview
/// is `Failed { reason: "unsupported" }`.
#[cfg_attr(not(unix), allow(dead_code))]
#[derive(serde::Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum OwnerTemplatePreviewOutcome {
    Preview(koushi_mcp_host::TemplatePreview),
    Failed { reason: &'static str },
}

#[cfg(unix)]
fn owner_reason(error: koushi_mcp_host::OwnerSurfaceError) -> &'static str {
    use koushi_mcp_host::OwnerSurfaceError as E;
    match error {
        E::SocketPathTooLong { .. } => "socket_path_too_long",
        E::InvalidOwnerDir => "invalid_owner_dir",
        E::ScopeUnusable => "scope_unusable",
        E::AuditUnavailable => "audit_unavailable",
        E::Stale => "stale",
        E::BindFailed => "bind_failed",
        E::Io => "io",
    }
}

#[cfg(unix)]
async fn owner_outcome(
    state: &McpController,
    result: Result<(Option<String>, usize), &'static str>,
) -> OwnerActionOutcome {
    state.broker.refresh_profiles(&*state.accounts).await;
    let view = state.broker.owner_surface_view(&*state.accounts).await;
    let (ok, reason, secret, count) = match result {
        Ok((secret, count)) => (true, None, secret, count),
        Err(reason) => (false, Some(reason), None, 0),
    };
    OwnerActionOutcome {
        ok,
        reason,
        secret,
        count,
        view,
    }
}

#[cfg(not(unix))]
fn owner_unsupported() -> OwnerActionOutcome {
    OwnerActionOutcome {
        ok: false,
        reason: Some("unsupported"),
        secret: None,
        count: 0,
        view: koushi_mcp_host::OwnerSurfaceView::unsupported(),
    }
}

/// The page's view of the owner surface. Carries no secret.
#[tauri::command]
pub async fn get_owner_surface_view(
    state: State<'_, McpController>,
) -> Result<koushi_mcp_host::OwnerSurfaceView, ()> {
    #[cfg(unix)]
    {
        Ok(state.broker.owner_surface_view(&*state.accounts).await)
    }
    #[cfg(not(unix))]
    {
        let _ = state;
        Ok(koushi_mcp_host::OwnerSurfaceView::unsupported())
    }
}

/// Switches the surface on, or saves a changed scope while it is on. The
/// secret comes back only when this created the credential.
#[tauri::command]
pub async fn enable_owner_surface(
    state: State<'_, McpController>,
    scope: OwnerScopeInput,
) -> Result<OwnerActionOutcome, ()> {
    #[cfg(unix)]
    {
        let result = enable_owner(&state, scope).await;
        record(
            "mcp.owner_surface.enable",
            result.as_ref().map_or_else(|reason| *reason, |_| "enabled"),
        );
        Ok(owner_outcome(&state, result).await)
    }
    #[cfg(not(unix))]
    {
        let _ = (state, scope);
        Ok(owner_unsupported())
    }
}

#[cfg(unix)]
async fn enable_owner(
    state: &McpController,
    scope: OwnerScopeInput,
) -> Result<(Option<String>, usize), &'static str> {
    // The pool is the owner's choice among agent accounts the app has signed
    // in, with rooms those accounts have joined; anything else is refused here,
    // not left for the dispatcher to run into.
    let accounts = state.accounts.accounts();
    for (account_id, rooms) in &scope.pool {
        let Some(account) = accounts.iter().find(|account| &account.id == account_id) else {
            return Err("invalid_scope");
        };
        let snapshot = account.connection.snapshot();
        if !snapshot.is_agent_account()
            || rooms
                .iter()
                .any(|room| !snapshot.rooms.iter().any(|joined| &joined.room_id == room))
        {
            return Err("invalid_scope");
        }
    }
    let known_template = |name: &String| name == "worker" || name == "advisor";
    let user_id =
        |id: &String| id.starts_with('@') && id.contains(':') && !id.contains(char::is_whitespace);
    if !scope.templates.keys().all(known_template)
        || !scope.sender_ceiling.keys().all(known_template)
        || !scope.sender_ceiling.values().flatten().all(user_id)
    {
        return Err("invalid_scope");
    }
    let before = state.broker.owner_credential_id().await;
    // An edit keeps what the page does not show (the directory, the peer uids
    // and the socket root).
    let mut config = state
        .broker
        .owner_surface_config()
        .await
        .unwrap_or_default();
    config.pool = scope.pool;
    config.templates = scope
        .templates
        .into_iter()
        .map(|(name, grants)| (name, grants.into()))
        .collect();
    config.sender_ceiling = scope.sender_ceiling;
    config.socket_group = scope.socket_group;
    let created = state
        .broker
        .enable_owner_surface(config)
        .await
        .map_err(owner_reason)?;
    // Shown once, and only for a credential this call made.
    let secret = if before.as_deref() == Some(created.credential_id.as_str()) {
        None
    } else {
        state.broker.read_owner_secret().await
    };
    Ok((secret, 0))
}

/// Switches the surface off: unbinds the socket. Profiles already created are
/// not revoked.
#[tauri::command]
pub async fn disable_owner_surface(
    state: State<'_, McpController>,
) -> Result<OwnerActionOutcome, ()> {
    #[cfg(unix)]
    {
        let result = state
            .broker
            .disable_owner_surface()
            .await
            .map(|_| (None, 0))
            .map_err(owner_reason);
        record(
            "mcp.owner_surface.disable",
            result
                .as_ref()
                .map_or_else(|reason| *reason, |_| "disabled"),
        );
        Ok(owner_outcome(&state, result).await)
    }
    #[cfg(not(unix))]
    {
        let _ = state;
        Ok(owner_unsupported())
    }
}

/// Replaces the delegate secret. The new one comes back once.
#[tauri::command]
pub async fn rotate_owner_credential(
    state: State<'_, McpController>,
) -> Result<OwnerActionOutcome, ()> {
    #[cfg(unix)]
    {
        let result = match state.broker.rotate_owner_credential().await {
            Ok(_) => match state.broker.read_owner_secret().await {
                Some(secret) => Ok((Some(secret), 0)),
                None => Err("io"),
            },
            Err(error) => Err(owner_reason(error)),
        };
        record(
            "mcp.owner_surface.rotate",
            result.as_ref().map_or_else(|reason| *reason, |_| "rotated"),
        );
        Ok(owner_outcome(&state, result).await)
    }
    #[cfg(not(unix))]
    {
        let _ = state;
        Ok(owner_unsupported())
    }
}

/// Deletes the delegate credential and secret file and switches the surface
/// off. Profiles already created are not revoked.
#[tauri::command]
pub async fn remove_owner_credential(
    state: State<'_, McpController>,
) -> Result<OwnerActionOutcome, ()> {
    #[cfg(unix)]
    {
        let result = state
            .broker
            .remove_owner_credential()
            .await
            .map(|()| (None, 0))
            .map_err(owner_reason);
        record(
            "mcp.owner_surface.remove",
            result.as_ref().map_or_else(|reason| *reason, |_| "removed"),
        );
        Ok(owner_outcome(&state, result).await)
    }
    #[cfg(not(unix))]
    {
        let _ = state;
        Ok(owner_unsupported())
    }
}

/// Revokes every dispatcher-created profile and holds their slots.
#[tauri::command]
pub async fn revoke_dispatcher_profiles(
    state: State<'_, McpController>,
) -> Result<OwnerActionOutcome, ()> {
    #[cfg(unix)]
    {
        let result = state
            .broker
            .revoke_all_dispatcher_profiles()
            .await
            .map(|count| (None, count))
            .map_err(owner_reason);
        record(
            "mcp.owner_surface.revoke_all",
            result.as_ref().map_or_else(|reason| *reason, |_| "revoked"),
        );
        Ok(owner_outcome(&state, result).await)
    }
    #[cfg(not(unix))]
    {
        let _ = state;
        Ok(owner_unsupported())
    }
}

/// Lets the dispatcher create a profile for a slot the owner revoked.
#[tauri::command]
pub async fn release_owner_slot(
    state: State<'_, McpController>,
    account_id: String,
) -> Result<OwnerActionOutcome, ()> {
    #[cfg(unix)]
    {
        let result = state
            .broker
            .release_owner_slot(&account_id)
            .await
            .map(|released| (None, usize::from(released)))
            .map_err(owner_reason);
        record(
            "mcp.owner_surface.release",
            result
                .as_ref()
                .map_or_else(|reason| *reason, |_| "released"),
        );
        Ok(owner_outcome(&state, result).await)
    }
    #[cfg(not(unix))]
    {
        let _ = (state, account_id);
        Ok(owner_unsupported())
    }
}

/// What applying the templates would change; changes nothing.
#[tauri::command]
pub async fn preview_owner_template(
    state: State<'_, McpController>,
) -> Result<OwnerTemplatePreviewOutcome, ()> {
    #[cfg(unix)]
    {
        Ok(match state.broker.preview_owner_template().await {
            Ok(preview) => OwnerTemplatePreviewOutcome::Preview(preview),
            Err(error) => OwnerTemplatePreviewOutcome::Failed {
                reason: owner_reason(error),
            },
        })
    }
    #[cfg(not(unix))]
    {
        let _ = state;
        Ok(OwnerTemplatePreviewOutcome::Failed {
            reason: "unsupported",
        })
    }
}

/// Applies the templates to the dispatcher profiles, if what would change is
/// still what `preview_owner_template` showed (`fingerprint`).
#[tauri::command]
pub async fn apply_owner_template(
    state: State<'_, McpController>,
    fingerprint: String,
) -> Result<OwnerActionOutcome, ()> {
    #[cfg(unix)]
    {
        let result = state
            .broker
            .apply_owner_template(&fingerprint)
            .await
            .map(|count| (None, count))
            .map_err(owner_reason);
        record(
            "mcp.owner_surface.apply_template",
            result.as_ref().map_or_else(|reason| *reason, |_| "applied"),
        );
        Ok(owner_outcome(&state, result).await)
    }
    #[cfg(not(unix))]
    {
        let _ = (state, fingerprint);
        Ok(owner_unsupported())
    }
}

/// Outcome codes only; the client's output and paths stay out of diagnostics.
fn record(source: &'static str, outcome: &'static str) {
    koushi_diagnostics::record(
        koushi_diagnostics::DiagnosticEvent::new(
            koushi_diagnostics::DiagnosticLevel::Info,
            source,
            "outcome",
        )
        .field(koushi_diagnostics::DiagnosticField::token("kind", outcome)),
    );
}
