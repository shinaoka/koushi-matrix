use super::*;
#[cfg(test)]
use crate::commands::contracts::fake_request_id;

fn admit_frontend_session_status_trigger(
    trigger: koushi_state::SessionStatusRefreshTrigger,
) -> Result<koushi_state::SessionStatusRefreshTrigger, String> {
    if trigger.is_frontend_submittable() {
        Ok(trigger)
    } else {
        Err("scheduled and recovery refreshes are core-owned".to_owned())
    }
}

#[tauri::command]
pub async fn refresh_current_session_status(
    account_tab_id: Option<String>,
    trigger: koushi_state::SessionStatusRefreshTrigger,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandAdmission, String> {
    let trigger = admit_frontend_session_status_trigger(trigger)?;
    let request_id = next_request_id_for(state.inner(), account_tab_id.as_deref()).await?;
    let admission = submit_core_command_with_admission(
        state.inner(),
        CoreCommand::Account(AccountCommand::RefreshCurrentSessionStatus {
            request_id,
            trigger,
        }),
    )
    .await?;
    Ok(admission)
}

#[tauri::command]
pub async fn load_account_management_capabilities(
    account_tab_id: Option<String>,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandAdmission, String> {
    let request_id = next_request_id_for(state.inner(), account_tab_id.as_deref()).await?;
    let admission = submit_core_command_with_admission(
        state.inner(),
        CoreCommand::Account(AccountCommand::LoadAccountManagementCapabilities { request_id }),
    )
    .await?;
    Ok(admission)
}

#[tauri::command]
pub async fn change_password(
    account_tab_id: Option<String>,
    new_password: String,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandAdmission, String> {
    let request_id = next_request_id_for(state.inner(), account_tab_id.as_deref()).await?;
    let admission = submit_core_command_with_admission(
        state.inner(),
        CoreCommand::Account(AccountCommand::ChangePassword {
            request_id,
            new_password: AuthSecret::new(new_password),
        }),
    )
    .await?;
    Ok(admission)
}

#[tauri::command]
pub async fn deactivate_account(
    account_tab_id: Option<String>,
    erase_data: bool,
    password: Option<String>,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandAdmission, String> {
    let request_id = next_request_id_for(state.inner(), account_tab_id.as_deref()).await?;
    let admission = submit_core_command_with_admission(
        state.inner(),
        CoreCommand::Account(AccountCommand::DeactivateAccount {
            request_id,
            erase_data,
            password: password
                .filter(|password| !password.is_empty())
                .map(AuthSecret::new),
        }),
    )
    .await?;
    Ok(admission)
}

/// #2304: sign out other sessions. The core validates the targets against
/// its own inventory and never accepts the current session.
#[tauri::command]
pub async fn sign_out_other_sessions(
    account_tab_id: Option<String>,
    device_ids: Vec<String>,
    password: Option<String>,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandAdmission, String> {
    let request_id = next_request_id_for(state.inner(), account_tab_id.as_deref()).await?;
    let admission = submit_core_command_with_admission(
        state.inner(),
        CoreCommand::Account(AccountCommand::SignOutOtherSessions {
            request_id,
            device_ids,
            password: password
                .filter(|password| !password.is_empty())
                .map(AuthSecret::new),
        }),
    )
    .await?;
    Ok(admission)
}

#[tauri::command]
pub async fn submit_account_management_uia(
    account_tab_id: Option<String>,
    flow_id: u64,
    password: String,
    app: AppHandle,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandAdmission, String> {
    let request_id = next_request_id_for(state.inner(), account_tab_id.as_deref()).await?;
    let admission = submit_core_command_with_admission(
        state.inner(),
        build_submit_account_management_uia_command(request_id, flow_id, AuthSecret::new(password)),
    )
    .await?;
    update_qa_window_title_from_state(&app, state.inner()).await;
    Ok(admission)
}

// ── Contact security details (#1024) ────────────────────────────────────────

pub(super) fn build_contact_security_command(
    request_id: koushi_protocol::RequestId,
    request: koushi_protocol::command::ContactSecurityRequest,
) -> CoreCommand {
    CoreCommand::Account(AccountCommand::ContactSecurity {
        request_id,
        request,
    })
}

async fn submit_contact_security(
    state: &CoreRuntimeState,
    account_tab_id: Option<&str>,
    request: koushi_protocol::command::ContactSecurityRequest,
) -> Result<FrontendCommandAdmission, String> {
    let request_id = next_request_id_for(state, account_tab_id).await?;
    submit_core_command_with_admission(state, build_contact_security_command(request_id, request))
        .await
}

/// Read-only: retrieve and then keep current the security details of the
/// contact whose User info is open. Never pins, verifies, or changes trust.
#[tauri::command]
pub async fn load_contact_security(
    account_tab_id: Option<String>,
    user_id: String,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandAdmission, String> {
    submit_contact_security(
        state.inner(),
        account_tab_id.as_deref(),
        koushi_protocol::command::ContactSecurityRequest::Load { user_id },
    )
    .await
}

/// **Verify user**: send an interactive SAS request to the contact in the
/// direct chat with them. Progress is the Rust `e2ee_trust.verification`.
#[tauri::command]
pub async fn request_contact_verification(
    account_tab_id: Option<String>,
    user_id: String,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandAdmission, String> {
    submit_contact_security(
        state.inner(),
        account_tab_id.as_deref(),
        koushi_protocol::command::ContactSecurityRequest::RequestVerification { user_id },
    )
    .await
}

#[tauri::command]
pub async fn close_contact_security(
    account_tab_id: Option<String>,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandAdmission, String> {
    submit_contact_security(
        state.inner(),
        account_tab_id.as_deref(),
        koushi_protocol::command::ContactSecurityRequest::Close,
    )
    .await
}

// ── Account notification settings (#981) ────────────────────────────────────

async fn submit_account_notifications(
    state: &CoreRuntimeState,
    account_tab_id: Option<&str>,
    request: koushi_protocol::command::AccountNotificationsRequest,
) -> Result<FrontendCommandAdmission, String> {
    let request_id = next_request_id_for(state, account_tab_id).await?;
    submit_core_command_with_admission(
        state,
        build_account_notifications_command(request_id, request),
    )
    .await
}

pub(super) fn build_account_notifications_command(
    request_id: koushi_protocol::RequestId,
    request: koushi_protocol::command::AccountNotificationsRequest,
) -> CoreCommand {
    CoreCommand::Account(AccountCommand::AccountNotifications {
        request_id,
        request,
    })
}

/// Read-only load of the account's notification rules, emails and pushers.
#[tauri::command]
pub async fn load_account_notifications(
    account_tab_id: Option<String>,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandAdmission, String> {
    submit_account_notifications(
        state.inner(),
        account_tab_id.as_deref(),
        koushi_protocol::command::AccountNotificationsRequest::Load,
    )
    .await
}

#[tauri::command]
pub async fn set_notification_category(
    account_tab_id: Option<String>,
    category: koushi_state::NotificationCategory,
    enabled: bool,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandAdmission, String> {
    submit_account_notifications(
        state.inner(),
        account_tab_id.as_deref(),
        koushi_protocol::command::AccountNotificationsRequest::SetCategory { category, enabled },
    )
    .await
}

#[tauri::command]
pub async fn set_account_push_enabled(
    account_tab_id: Option<String>,
    enabled: bool,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandAdmission, String> {
    submit_account_notifications(
        state.inner(),
        account_tab_id.as_deref(),
        koushi_protocol::command::AccountNotificationsRequest::SetAccountPush { enabled },
    )
    .await
}

#[tauri::command]
pub async fn request_notification_email_token(
    account_tab_id: Option<String>,
    address: String,
    lang: String,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandAdmission, String> {
    submit_account_notifications(
        state.inner(),
        account_tab_id.as_deref(),
        koushi_protocol::command::AccountNotificationsRequest::RequestEmailToken {
            address,
            lang: admit_notification_lang(lang),
        },
    )
    .await
}

#[tauri::command]
pub async fn resend_notification_email_token(
    account_tab_id: Option<String>,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandAdmission, String> {
    submit_account_notifications(
        state.inner(),
        account_tab_id.as_deref(),
        koushi_protocol::command::AccountNotificationsRequest::ResendEmailToken,
    )
    .await
}

#[tauri::command]
pub async fn confirm_notification_email(
    account_tab_id: Option<String>,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandAdmission, String> {
    submit_account_notifications(
        state.inner(),
        account_tab_id.as_deref(),
        koushi_protocol::command::AccountNotificationsRequest::ConfirmEmail,
    )
    .await
}

#[tauri::command]
pub async fn submit_notification_email_uia(
    account_tab_id: Option<String>,
    flow_id: u64,
    password: String,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandAdmission, String> {
    submit_account_notifications(
        state.inner(),
        account_tab_id.as_deref(),
        koushi_protocol::command::AccountNotificationsRequest::SubmitUia {
            flow_id,
            auth: IdentityResetAuthRequest::UiaaPassword {
                password: AuthSecret::new(password),
            },
        },
    )
    .await
}

#[tauri::command]
pub async fn cancel_notification_email(
    account_tab_id: Option<String>,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandAdmission, String> {
    submit_account_notifications(
        state.inner(),
        account_tab_id.as_deref(),
        koushi_protocol::command::AccountNotificationsRequest::CancelPendingEmail,
    )
    .await
}

#[tauri::command]
pub async fn enable_email_notifications(
    account_tab_id: Option<String>,
    address: String,
    lang: String,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandAdmission, String> {
    submit_account_notifications(
        state.inner(),
        account_tab_id.as_deref(),
        koushi_protocol::command::AccountNotificationsRequest::EnableEmailNotifications {
            address,
            lang: admit_notification_lang(lang),
        },
    )
    .await
}

#[tauri::command]
pub async fn disable_email_notifications(
    account_tab_id: Option<String>,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandAdmission, String> {
    submit_account_notifications(
        state.inner(),
        account_tab_id.as_deref(),
        koushi_protocol::command::AccountNotificationsRequest::DisableEmailNotifications,
    )
    .await
}

/// Add one keyword as an account `content` push rule that notifies and
/// highlights (#1427). Rust trims and validates the pattern before any request.
#[tauri::command]
pub async fn add_notification_keyword(
    account_tab_id: Option<String>,
    pattern: String,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandAdmission, String> {
    submit_account_notifications(
        state.inner(),
        account_tab_id.as_deref(),
        koushi_protocol::command::AccountNotificationsRequest::AddKeyword { pattern },
    )
    .await
}

/// Remove one keyword by the `content` rule id the list showed (#1427).
#[tauri::command]
pub async fn remove_notification_keyword(
    account_tab_id: Option<String>,
    rule_id: String,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandAdmission, String> {
    submit_account_notifications(
        state.inner(),
        account_tab_id.as_deref(),
        koushi_protocol::command::AccountNotificationsRequest::RemoveKeyword { rule_id },
    )
    .await
}

// ── Saved messages / bookmarks (#60) ────────────────────────────────────────

pub(super) fn build_saved_messages_command(
    request_id: koushi_protocol::RequestId,
    request: koushi_protocol::command::SavedMessagesRequest,
) -> CoreCommand {
    CoreCommand::Account(AccountCommand::SavedMessages {
        request_id,
        request,
    })
}

async fn submit_saved_messages(
    state: &CoreRuntimeState,
    account_tab_id: Option<&str>,
    request: koushi_protocol::command::SavedMessagesRequest,
) -> Result<FrontendCommandAdmission, String> {
    let request_id = next_request_id_for(state, account_tab_id).await?;
    submit_core_command_with_admission(state, build_saved_messages_command(request_id, request))
        .await
}

/// Read-only refresh of the account's personal saved messages (`app.koushi.saved_messages`, #60).
#[tauri::command]
pub async fn list_saved_messages(
    account_tab_id: Option<String>,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandAdmission, String> {
    submit_saved_messages(
        state.inner(),
        account_tab_id.as_deref(),
        koushi_protocol::command::SavedMessagesRequest::List,
    )
    .await
}

/// Save a message reference `(room_id, event_id)` to the account's personal saved messages (#60).
#[tauri::command]
pub async fn save_message(
    account_tab_id: Option<String>,
    room_id: String,
    event_id: String,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandAdmission, String> {
    submit_saved_messages(
        state.inner(),
        account_tab_id.as_deref(),
        koushi_protocol::command::SavedMessagesRequest::Save { room_id, event_id },
    )
    .await
}

/// Remove a message reference `(room_id, event_id)` from the account's personal saved messages (#60).
#[tauri::command]
pub async fn unsave_message(
    account_tab_id: Option<String>,
    room_id: String,
    event_id: String,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandAdmission, String> {
    submit_saved_messages(
        state.inner(),
        account_tab_id.as_deref(),
        koushi_protocol::command::SavedMessagesRequest::Unsave { room_id, event_id },
    )
    .await
}

// ── Custom emoji and sticker image packs (#52) ──────────────────────────────

pub(super) fn build_image_packs_command(
    request_id: koushi_protocol::RequestId,
    request: koushi_protocol::command::ImagePacksRequest,
) -> CoreCommand {
    CoreCommand::Account(AccountCommand::ImagePacks {
        request_id,
        request,
    })
}

async fn submit_image_packs(
    state: &CoreRuntimeState,
    account_tab_id: Option<&str>,
    request: koushi_protocol::command::ImagePacksRequest,
) -> Result<FrontendCommandAdmission, String> {
    let request_id = next_request_id_for(state, account_tab_id).await?;
    submit_core_command_with_admission(state, build_image_packs_command(request_id, request)).await
}

/// Refresh account-level `im.ponies.user_emotes` and optional room `m.image_pack` packs (#52).
#[tauri::command]
pub async fn list_image_packs(
    account_tab_id: Option<String>,
    room_id: Option<String>,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandAdmission, String> {
    submit_image_packs(
        state.inner(),
        account_tab_id.as_deref(),
        koushi_protocol::command::ImagePacksRequest::List { room_id },
    )
    .await
}

/// Load per-room `m.image_pack` state events for a specific room (#52).
#[tauri::command]
pub async fn load_room_image_packs(
    account_tab_id: Option<String>,
    room_id: String,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandAdmission, String> {
    submit_image_packs(
        state.inner(),
        account_tab_id.as_deref(),
        koushi_protocol::command::ImagePacksRequest::LoadRoomPacks { room_id },
    )
    .await
}

/// Create an image pack at account or room scope (#52).
#[tauri::command]
pub async fn create_image_pack(
    account_tab_id: Option<String>,
    scope: koushi_state::ImagePackScope,
    display_name: String,
    attribution: Option<String>,
    usage: Vec<koushi_state::ImagePackUsage>,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandAdmission, String> {
    submit_image_packs(
        state.inner(),
        account_tab_id.as_deref(),
        koushi_protocol::command::ImagePacksRequest::CreatePack {
            scope,
            display_name,
            attribution,
            usage,
        },
    )
    .await
}

/// Delete an image pack at account or room scope (#52).
#[tauri::command]
pub async fn delete_image_pack(
    account_tab_id: Option<String>,
    scope: koushi_state::ImagePackScope,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandAdmission, String> {
    submit_image_packs(
        state.inner(),
        account_tab_id.as_deref(),
        koushi_protocol::command::ImagePacksRequest::DeletePack { scope },
    )
    .await
}

/// Add or replace an image entry in an image pack (#52).
#[tauri::command]
#[expect(
    clippy::too_many_arguments,
    reason = "Tauri command: each parameter is a named IPC argument of the renderer contract"
)]
pub async fn add_image_pack_image(
    account_tab_id: Option<String>,
    scope: koushi_state::ImagePackScope,
    shortcode: String,
    body: Option<String>,
    usage: Vec<koushi_state::ImagePackUsage>,
    source: koushi_protocol::command::ImagePackImageSource,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandAdmission, String> {
    submit_image_packs(
        state.inner(),
        account_tab_id.as_deref(),
        koushi_protocol::command::ImagePacksRequest::AddImage {
            scope,
            shortcode,
            body,
            usage,
            source,
        },
    )
    .await
}

/// Remove an image entry from an image pack (#52).
#[tauri::command]
pub async fn remove_image_pack_image(
    account_tab_id: Option<String>,
    scope: koushi_state::ImagePackScope,
    shortcode: String,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandAdmission, String> {
    submit_image_packs(
        state.inner(),
        account_tab_id.as_deref(),
        koushi_protocol::command::ImagePacksRequest::RemoveImage { scope, shortcode },
    )
    .await
}

/// Rename an image entry's shortcode inside an image pack (#52).
#[tauri::command]
pub async fn set_image_pack_shortcode(
    account_tab_id: Option<String>,
    scope: koushi_state::ImagePackScope,
    old_shortcode: String,
    new_shortcode: String,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandAdmission, String> {
    submit_image_packs(
        state.inner(),
        account_tab_id.as_deref(),
        koushi_protocol::command::ImagePacksRequest::SetShortcode {
            scope,
            old_shortcode,
            new_shortcode,
        },
    )
    .await
}

/// Import an MSC2545 JSON payload into an image pack (#52).
#[tauri::command]
pub async fn import_image_pack(
    account_tab_id: Option<String>,
    scope: koushi_state::ImagePackScope,
    json: String,
    replace: bool,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandAdmission, String> {
    submit_image_packs(
        state.inner(),
        account_tab_id.as_deref(),
        koushi_protocol::command::ImagePacksRequest::ImportPack {
            scope,
            json,
            replace,
        },
    )
    .await
}

/// Export an existing image pack as canonical MSC2545 JSON (#52).
#[tauri::command]
pub async fn export_image_pack(
    account_tab_id: Option<String>,
    scope: koushi_state::ImagePackScope,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandAdmission, String> {
    submit_image_packs(
        state.inner(),
        account_tab_id.as_deref(),
        koushi_protocol::command::ImagePacksRequest::ExportPack { scope },
    )
    .await
}

/// Download and cache a renderable thumbnail for a pack image `mxc://` URI (#52).
#[tauri::command]
pub async fn download_image_pack_thumbnail(
    account_tab_id: Option<String>,
    mxc_uri: String,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandAdmission, String> {
    submit_image_packs(
        state.inner(),
        account_tab_id.as_deref(),
        koushi_protocol::command::ImagePacksRequest::DownloadThumbnail { mxc_uri },
    )
    .await
}

/// Digest language hint for the email pusher: a short BCP 47-ish tag only.
fn admit_notification_lang(lang: String) -> String {
    let valid = !lang.is_empty()
        && lang.len() <= 16
        && lang
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || character == '-');
    if valid { lang } else { "en".to_owned() }
}

pub(super) fn build_start_device_cleanup_command(
    request_id: koushi_protocol::RequestId,
) -> CoreCommand {
    CoreCommand::Account(AccountCommand::StartDeviceCleanup { request_id })
}

pub(super) fn build_submit_device_cleanup_uia_command(
    request_id: koushi_protocol::RequestId,
    flow_id: u64,
    password: AuthSecret,
) -> CoreCommand {
    CoreCommand::Account(AccountCommand::SubmitDeviceCleanupUia {
        request_id,
        flow_id,
        password,
    })
}

pub(super) fn build_erase_device_cleanup_local_data_anyway_command(
    request_id: koushi_protocol::RequestId,
) -> CoreCommand {
    CoreCommand::Account(AccountCommand::EraseDeviceCleanupLocalDataAnyway { request_id })
}

pub(super) fn build_submit_account_management_uia_command(
    request_id: koushi_protocol::RequestId,
    flow_id: u64,
    password: AuthSecret,
) -> CoreCommand {
    CoreCommand::Account(AccountCommand::SubmitAccountManagementUia {
        request_id,
        flow_id,
        auth: IdentityResetAuthRequest::UiaaPassword { password },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frontend_cannot_forge_the_core_owned_scheduler_triggers() {
        assert!(
            admit_frontend_session_status_trigger(koushi_state::SessionStatusRefreshTrigger::Open)
                .is_ok()
        );
        assert!(
            admit_frontend_session_status_trigger(
                koushi_state::SessionStatusRefreshTrigger::Manual
            )
            .is_ok()
        );
        assert!(
            admit_frontend_session_status_trigger(
                koushi_state::SessionStatusRefreshTrigger::Recovery
            )
            .is_err()
        );
        assert!(
            admit_frontend_session_status_trigger(
                koushi_state::SessionStatusRefreshTrigger::Scheduled
            )
            .is_err()
        );
    }

    #[test]
    fn device_cleanup_commands_route_to_the_provisional_account_state_machine() {
        let request_id = fake_request_id(49);
        assert!(matches!(
            build_start_device_cleanup_command(request_id),
            CoreCommand::Account(AccountCommand::StartDeviceCleanup {
                request_id: actual
            }) if actual == request_id
        ));
        match build_submit_device_cleanup_uia_command(
            request_id,
            41,
            AuthSecret::new("private-password"),
        ) {
            CoreCommand::Account(AccountCommand::SubmitDeviceCleanupUia {
                request_id: actual,
                flow_id,
                password,
            }) => {
                assert_eq!(actual, request_id);
                assert_eq!(flow_id, 41);
                assert_eq!(password.expose_secret(), "private-password");
            }
            other => panic!("unexpected command: {other:?}"),
        }
        assert!(matches!(
            build_erase_device_cleanup_local_data_anyway_command(request_id),
            CoreCommand::Account(AccountCommand::EraseDeviceCleanupLocalDataAnyway {
                request_id: actual
            }) if actual == request_id
        ));
    }
}
