use crate::{
    action::AppAction,
    effect::{AppEffect, UiEvent},
    state::{
        AccountManagementCapabilities, AccountManagementState, ActivityState, AppState,
        DirectoryState, E2eeKeyManagementState, E2eeTrustState, FilesViewState,
        FocusedContextState, InviteWorkflowState, LocalEncryptionState, NavigationState,
        QrLoginState, ScheduledSendsListState, SearchState, SessionState, SoftLogoutReauthState,
        SpaceConversationSurface, SpaceNavigationSelection, ThreadAttentionState, ThreadPaneState,
        ThreadsListState, TimelinePaneState, VerificationFlowState, compute_room_list_projection,
    },
};

use std::collections::{BTreeMap, BTreeSet};

mod account;
mod account_notifications;
mod activity;
mod avatar;
mod basic_operation;
mod contact_security;
mod directory;
mod e2ee;
mod gif_picker;
mod history_export;
mod image_packs;
mod invite_workflow;
mod live_signals;
mod local_encryption;
mod mention;
mod native_attention;
mod navigation;
mod notification_delivery;
mod profile;
mod room;
mod room_management;
mod saved_messages;
mod scheduled_sends;
mod search;
mod sender_device_advisories;
mod session;
mod session_status;
mod settings;
mod sliding_sync;
mod space_children;
mod space_members;
mod submission;
mod sync;
mod thread;
mod timeline;

pub(crate) fn visible_invites_for_ignored_users(
    invites: &[crate::state::InvitePreview],
    ignored_user_ids: &std::collections::BTreeSet<String>,
) -> Vec<crate::state::InvitePreview> {
    invites
        .iter()
        .filter(|invite| {
            invite
                .inviter_user_id
                .as_deref()
                .map(|id| !ignored_user_ids.contains(id))
                .unwrap_or(true)
        })
        .cloned()
        .collect()
}

pub(crate) fn recompute_room_list_projection(state: &mut AppState) {
    let readiness = state.room_list.readiness;
    let locally_left_room_ids = state.room_list.locally_left_room_ids.clone();
    let visible_invites =
        visible_invites_for_ignored_users(&state.invites, &state.profile.ignored_user_ids);
    state.room_list = compute_room_list_projection(
        state.room_list.active_filter,
        state.settings.values.room_list_sort,
        state.navigation.active_space_id.as_deref(),
        &state.spaces,
        &state.rooms,
        &state.room_notification_settings,
        &visible_invites,
    );
    state.room_list.readiness = readiness;
    state.room_list.locally_left_room_ids = locally_left_room_ids;
}

pub(crate) fn clear_stale_verification_flow(state: &mut AppState) -> bool {
    if matches!(state.e2ee_trust.verification, VerificationFlowState::Idle) {
        return false;
    }
    state.e2ee_trust.verification = VerificationFlowState::Idle;
    true
}

pub fn reduce(state: &mut AppState, action: AppAction) -> Vec<AppEffect> {
    let scheduled_sends_relevant =
        scheduled_sends::action_affects_scheduled_sends_projection(&action);
    let mut effects = reduce_action(state, action);
    timeline::sync_assistant_draft_markers(state);
    contact_security::sync_verification_busy(state, &mut effects);
    if scheduled_sends_relevant {
        scheduled_sends::reconcile_scheduled_sends_list(state);
    }
    effects
}

fn reduce_action(state: &mut AppState, action: AppAction) -> Vec<AppEffect> {
    match action {
        AppAction::AppStarted => session::handle_app_started(state),
        AppAction::RestoreSessionRequested => session::handle_restore_session_requested(state),
        action @ (AppAction::SlidingSyncCapabilityCheckStarted { .. }
        | AppAction::SlidingSyncCapabilityCheckCompleted { .. }
        | AppAction::SlidingSyncCapabilityRetryAccepted { .. }
        | AppAction::SlidingSyncCapabilityRevalidationStarted { .. }
        | AppAction::SlidingSyncCapabilityRevalidationCompleted { .. }) => {
            sliding_sync::reduce(state, action)
        }
        AppAction::ThreadUnreadObserved {
            room_id,
            root_event_id,
            unread,
            highlight,
        } => {
            thread::handle_thread_unread_observed(state, room_id, root_event_id, unread, highlight)
        }
        AppAction::ThreadDeliveryDiagnosticRecorded { diagnostic } => {
            state.thread_delivery = diagnostic;
            Vec::new()
        }
        AppAction::RestoreSessionSucceeded(info) => {
            session::handle_restore_session_succeeded(state, info)
        }
        AppAction::LoginSucceeded { attempt_id, info } => {
            session::handle_login_succeeded(state, attempt_id, info)
        }
        AppAction::CurrentDeviceTrustChanged(trust) => {
            let mut invalidated = false;
            if matches!(state.session, SessionState::Ready(_)) {
                if matches!(
                    trust,
                    crate::state::CurrentDeviceTrustState::Unknown
                        | crate::state::CurrentDeviceTrustState::Unverified
                ) {
                    session_status::reset(state);
                } else {
                    invalidated = session_status::invalidate_if_trust_disagrees(state, trust);
                }
            }
            let mut effects = session::handle_current_device_trust_changed(state, trust);
            if invalidated {
                effects.extend(session_status::arm_after_reset(state));
            }
            effects
        }
        AppAction::SecureBackupGateChanged(gate) => {
            session::handle_secure_backup_gate_changed(state, gate)
        }
        AppAction::AuthoritativeDeviceTrustChanged { trust, .. } => {
            let mut invalidated = false;
            if matches!(state.session, SessionState::Ready(_)) {
                if matches!(
                    trust,
                    crate::state::CurrentDeviceTrustState::Unknown
                        | crate::state::CurrentDeviceTrustState::Unverified
                ) {
                    session_status::reset(state);
                } else {
                    invalidated = session_status::invalidate_if_trust_disagrees(state, trust);
                }
            }
            let mut effects = session::handle_authoritative_device_trust_changed(state, trust);
            if invalidated {
                effects.extend(session_status::arm_after_reset(state));
            }
            effects
        }
        AppAction::VerificationMethodsDiscovered(gate) => {
            session::handle_verification_methods_discovered(state, gate)
        }
        AppAction::VerificationMethodDiscoveryFailed { kind, .. } => {
            session::handle_verification_method_discovery_failed(state, kind)
        }
        AppAction::DuplicateOneTimeKeyUpload => e2ee::handle_duplicate_one_time_key_upload(state),
        AppAction::VerificationMethodDiscoveryRetryStarted { .. } => {
            session::handle_verification_method_discovery_retry_started(state)
        }
        AppAction::VerificationMethodSubmitted { method, flow_id } => {
            session::handle_verification_method_submitted(state, method, flow_id)
        }
        AppAction::GateSasPresented { flow_id, emojis } => {
            e2ee::handle_gate_sas_presented(state, flow_id, emojis)
        }
        AppAction::VerificationGateAttemptFailed { flow_id, kind } => {
            session::handle_verification_gate_attempt_failed(state, flow_id, kind)
        }
        AppAction::DeviceCleanupStartRequested { request_id } => {
            session::handle_device_cleanup_start_requested(state, request_id)
        }
        AppAction::DeviceCleanupRemoteStarted {
            request_id,
            auth_mode,
        } => session::handle_device_cleanup_remote_started(state, request_id, auth_mode),
        AppAction::DeviceCleanupUiaRequired {
            request_id,
            flow_id,
        } => session::handle_device_cleanup_uia_required(state, request_id, flow_id),
        AppAction::DeviceCleanupUiaSubmitted {
            request_id,
            flow_id,
        } => session::handle_device_cleanup_uia_submitted(state, request_id, flow_id),
        AppAction::DeviceCleanupRemoteSettled {
            request_id,
            outcome,
        } => session::handle_device_cleanup_remote_settled(state, request_id, outcome),
        AppAction::DeviceCleanupRemoteFailed {
            request_id,
            auth_mode,
            kind,
        } => session::handle_device_cleanup_remote_failed(state, request_id, auth_mode, kind),
        AppAction::DeviceCleanupEraseLocalAnywayRequested { request_id } => {
            session::handle_device_cleanup_erase_local_anyway_requested(state, request_id)
        }
        AppAction::DeviceCleanupLocalResetFailed { request_id, kind } => {
            session::handle_device_cleanup_local_reset_failed(state, request_id, kind)
        }
        AppAction::DeviceCleanupCompleted { request_id } => {
            session::handle_device_cleanup_completed(state, request_id)
        }
        AppAction::VerificationSessionRejected { reason } => {
            session::handle_verification_session_rejected(state, reason)
        }
        AppAction::BootstrapRecoveryKeyReady {
            flow_id,
            recovery_key,
        } => session::handle_bootstrap_recovery_key_ready(state, flow_id, recovery_key),
        AppAction::BootstrapRecoveryKeyDeliveryFailed { flow_id, kind } => {
            session::handle_bootstrap_recovery_key_delivery_failed(state, flow_id, kind)
        }
        AppAction::BootstrapRecoverySavedConfirmed { flow_id } => {
            session::handle_bootstrap_recovery_saved_confirmed(state, flow_id)
        }
        AppAction::BootstrapRecoverySavedConfirmFailed { flow_id } => {
            session::handle_bootstrap_recovery_saved_confirm_failed(state, flow_id)
        }
        AppAction::ProvisionalSessionDiscarded => {
            session_status::reset(state);
            session::handle_provisional_session_discarded(state)
        }
        AppAction::E2eeRecoveryRequired { info, methods } => {
            e2ee::handle_e2ee_recovery_required(state, info, methods)
        }
        AppAction::E2eeRecoverySubmitted { flow_id, request } => {
            e2ee::handle_e2ee_recovery_submitted(state, flow_id, request)
        }
        AppAction::E2eeRecoverySucceeded => e2ee::handle_e2ee_recovery_succeeded(state),
        AppAction::RecoveryKeyQuestionChanged { user_id, due } => {
            e2ee::handle_recovery_key_question_changed(state, &user_id, due)
        }
        AppAction::KeptRecoveryKeyChanged {
            user_id,
            state: kept,
        } => e2ee::handle_kept_recovery_key_changed(state, &user_id, kept),
        AppAction::E2eeRecoveryFailed { message } => {
            e2ee::handle_e2ee_recovery_failed(state, message)
        }
        AppAction::E2eeRecoveryStateChanged {
            state: recovery_state,
            methods,
        } => e2ee::handle_e2ee_recovery_state_changed(state, recovery_state, methods),
        AppAction::VerificationRequested { request_id, target } => {
            e2ee::handle_verification_requested(
                state,
                request_id,
                target,
                crate::state::VerificationInitiator::Them,
            )
        }
        AppAction::VerificationRequestSent { request_id, target } => {
            e2ee::handle_verification_requested(
                state,
                request_id,
                target,
                crate::state::VerificationInitiator::Us,
            )
        }
        AppAction::VerificationAccepted { request_id } => {
            e2ee::handle_verification_accepted(state, request_id)
        }
        AppAction::VerificationSasPresented { request_id, emojis } => {
            e2ee::handle_verification_sas_presented(state, request_id, emojis)
        }
        AppAction::VerificationConfirmed { request_id } => {
            e2ee::handle_verification_confirmed(state, request_id)
        }
        AppAction::VerificationCancelled { request_id, reason } => {
            e2ee::handle_verification_cancelled(state, request_id, reason)
        }
        AppAction::VerificationCompleted { request_id } => {
            e2ee::handle_verification_completed(state, request_id)
        }
        AppAction::VerificationFailed { request_id, kind } => {
            e2ee::handle_verification_failed(state, request_id, kind)
        }
        AppAction::CrossSigningStatusChanged { status } => {
            e2ee::handle_cross_signing_status_changed(state, status)
        }
        AppAction::BootstrapCrossSigningRequested { request_id } => {
            e2ee::handle_bootstrap_cross_signing_requested(state, request_id)
        }
        AppAction::BootstrapCrossSigningFailed { request_id, kind } => {
            e2ee::handle_bootstrap_cross_signing_failed(state, request_id, kind)
        }
        AppAction::EnableKeyBackupRequested { request_id } => {
            e2ee::handle_enable_key_backup_requested(state, request_id)
        }
        AppAction::KeyBackupEnabled {
            request_id,
            version,
        } => e2ee::handle_key_backup_enabled(state, request_id, version),
        AppAction::KeyBackupFailed { request_id, kind } => {
            e2ee::handle_key_backup_failed(state, request_id, kind)
        }
        AppAction::RestoreKeyBackupRequested {
            request_id,
            version,
        } => e2ee::handle_restore_key_backup_requested(state, request_id, version),
        AppAction::KeyBackupRestoreProgress {
            request_id,
            restored_rooms,
            total_rooms,
        } => {
            e2ee::handle_key_backup_restore_progress(state, request_id, restored_rooms, total_rooms)
        }
        AppAction::KeyBackupRestored {
            request_id,
            version,
        } => e2ee::handle_key_backup_restored(state, request_id, version),
        AppAction::ResetIdentityRequested { request_id } => {
            e2ee::handle_reset_identity_requested(state, request_id)
        }
        AppAction::ResetIdentityAuthRequired {
            request_id,
            auth_type,
            approval_url,
        } => e2ee::handle_reset_identity_auth_required(state, request_id, auth_type, approval_url),
        AppAction::ResetIdentityAuthSubmitted { request_id } => {
            e2ee::handle_reset_identity_auth_submitted(state, request_id)
        }
        AppAction::ResetIdentityCancelled { request_id } => {
            e2ee::handle_reset_identity_cancelled(state, request_id)
        }
        AppAction::ResetIdentityTimedOut { request_id } => {
            e2ee::handle_reset_identity_timed_out(state, request_id)
        }
        AppAction::ResetIdentityCompleted { request_id } => {
            e2ee::handle_reset_identity_completed(state, request_id)
        }
        AppAction::ResetIdentityFailed { request_id, kind } => {
            e2ee::handle_reset_identity_failed(state, request_id, kind)
        }
        AppAction::RoomKeyExportRequested { request_id } => {
            e2ee::handle_room_key_export_requested(state, request_id)
        }
        AppAction::RoomKeyExported {
            request_id,
            exported_sessions,
        } => e2ee::handle_room_key_exported(state, request_id, exported_sessions),
        AppAction::RoomKeyExportFailed { request_id, kind } => {
            e2ee::handle_room_key_export_failed(state, request_id, kind)
        }
        AppAction::HistoryExportRequested {
            request_id,
            scope,
            range,
        } => history_export::handle_requested(state, request_id, scope, range),
        AppAction::HistoryExportRetryRequested {
            request_id,
            target_request_id,
        } => history_export::handle_retry_requested(state, request_id, target_request_id),
        AppAction::HistoryExportPrepared { request_id, rooms } => {
            history_export::handle_prepared(state, request_id, rooms)
        }
        AppAction::HistoryExportRoomProgressed {
            request_id,
            room_id,
            phase,
            counts,
        } => history_export::handle_room_progressed(state, request_id, &room_id, phase, counts),
        AppAction::HistoryExportRoomSettled {
            request_id,
            room_id,
            phase,
            counts,
            failure_kind,
        } => history_export::handle_room_settled(
            state,
            request_id,
            &room_id,
            phase,
            counts,
            failure_kind,
        ),
        AppAction::HistoryExportStopRequested { request_id } => {
            history_export::handle_stop_requested(state, request_id)
        }
        AppAction::HistoryExportCompleted { request_id } => {
            history_export::handle_settled(state, request_id, history_export::Settlement::Completed)
        }
        AppAction::HistoryExportStopped { request_id } => {
            history_export::handle_settled(state, request_id, history_export::Settlement::Stopped)
        }
        AppAction::HistoryExportFailed { request_id, kind } => history_export::handle_settled(
            state,
            request_id,
            history_export::Settlement::Failed(kind),
        ),
        AppAction::RoomKeyImportRequested { request_id } => {
            e2ee::handle_room_key_import_requested(state, request_id)
        }
        AppAction::RoomKeyImported {
            request_id,
            imported_count,
            total_count,
        } => e2ee::handle_room_key_imported(state, request_id, imported_count, total_count),
        AppAction::RoomKeyImportFailed { request_id, kind } => {
            e2ee::handle_room_key_import_failed(state, request_id, kind)
        }
        AppAction::SecureBackupSetupRequested { request_id, intent } => {
            e2ee::handle_secure_backup_setup_requested(state, request_id, intent)
        }
        AppAction::SecureBackupRecoveryKeyReady {
            request_id,
            recovery_key,
        } => e2ee::handle_secure_backup_recovery_key_ready(state, request_id, recovery_key),
        AppAction::SecureBackupSetupFailed { request_id, kind } => {
            e2ee::handle_secure_backup_setup_failed(state, request_id, kind)
        }
        AppAction::SecureBackupPassphraseChangeRequested { request_id } => {
            e2ee::handle_secure_backup_passphrase_change_requested(state, request_id)
        }
        AppAction::SecureBackupPassphraseChanged {
            request_id,
            recovery_key,
        } => e2ee::handle_secure_backup_passphrase_changed(state, request_id, recovery_key),
        AppAction::SecureBackupRecoveryKeySaved {
            reveal_request_id,
            written,
        } => e2ee::handle_secure_backup_recovery_key_saved(state, reveal_request_id, written),
        AppAction::SecureBackupRecoveryKeyConfirmed { reveal_request_id } => {
            e2ee::handle_secure_backup_recovery_key_confirmed(state, reveal_request_id)
        }
        AppAction::SecureBackupRecoveryKeyConfirmFailed {
            reveal_request_id,
            recovery_key,
            delivery,
        } => e2ee::handle_secure_backup_recovery_key_confirm_failed(
            state,
            reveal_request_id,
            recovery_key,
            delivery,
        ),
        AppAction::SecureBackupPassphraseChangeFailed { request_id, kind } => {
            e2ee::handle_secure_backup_passphrase_change_failed(state, request_id, kind)
        }
        AppAction::QrLoginCapabilityCheckRequested { request_id } => {
            e2ee::handle_qr_login_capability_check_requested(state, request_id)
        }
        AppAction::QrLoginUnavailable { request_id } => {
            e2ee::handle_qr_login_unavailable(state, request_id)
        }
        AppAction::QrLoginDisplayRequested { request_id } => {
            e2ee::handle_qr_login_display_requested(state, request_id)
        }
        AppAction::QrLoginScanStarted { request_id } => {
            e2ee::handle_qr_login_scan_started(state, request_id)
        }
        AppAction::QrLoginVerified { request_id } => {
            e2ee::handle_qr_login_verified(state, request_id)
        }
        AppAction::QrLoginFailed { request_id, kind } => {
            e2ee::handle_qr_login_failed(state, request_id, kind)
        }
        AppAction::RestoreSessionNotFound => session::handle_restore_session_not_found(state),
        AppAction::RestoreSessionFailed { message } => {
            session::handle_restore_session_failed(state, message)
        }
        AppAction::LoginSubmitted {
            attempt_id,
            request,
        } => session::handle_login_submitted(state, attempt_id, request),
        AppAction::AuthenticationStarted {
            attempt_id,
            homeserver,
        } => session::handle_authentication_started(state, attempt_id, homeserver),
        AppAction::LoginFailed {
            attempt_id,
            message,
            reason,
        } => session::handle_login_failed(state, attempt_id, message, reason),
        AppAction::LoginDiscoveryRequested { homeserver } => {
            session::handle_login_discovery_requested(state, homeserver)
        }
        AppAction::LoginDiscoverySucceeded {
            homeserver,
            flows,
            delegated,
        } => session::handle_login_discovery_succeeded(state, homeserver, flows, delegated),
        AppAction::LoginDiscoveryFailed { homeserver, kind } => {
            session::handle_login_discovery_failed(state, homeserver, kind)
        }
        AppAction::OtherSessionsSignOutAvailabilityResolved { info, auth } => {
            account::handle_other_sessions_sign_out_availability_resolved(state, info, auth)
        }
        AppAction::ActiveSessionAccountManagementUrlResolved { info, url } => {
            session::handle_active_session_account_management_url_resolved(state, info, url)
        }
        AppAction::SessionPersistenceFailed { message } => {
            session::handle_session_persistence_failed(state, message)
        }
        AppAction::SessionLocked => {
            if matches!(state.session, SessionState::Ready(_)) {
                session_status::reset(state);
            }
            session::handle_session_locked(state)
        }
        AppAction::SessionAuthenticationInvalidated { soft_logout } => {
            if matches!(state.session, SessionState::Ready(_)) {
                session_status::reset(state);
            }
            session::handle_session_authentication_invalidated(state, soft_logout)
        }
        AppAction::LogoutRequested => {
            session_status::reset(state);
            session::handle_logout_requested(state)
        }
        AppAction::LogoutFinished => session::handle_logout_finished(state),
        AppAction::SwitchAccountRequested { info } => {
            session_status::reset(state);
            session::handle_switch_account_requested(state, info)
        }
        AppAction::SoftLogoutReauthRequested { request_id } => {
            session::handle_soft_logout_reauth_requested(state, request_id)
        }
        AppAction::SoftLogoutReauthSucceeded { request_id } => {
            session::handle_soft_logout_reauth_succeeded(state, request_id)
        }
        AppAction::SoftLogoutReauthSessionInstalled { request_id, info } => {
            session::handle_soft_logout_reauth_session_installed(state, request_id, info)
        }
        AppAction::SoftLogoutReauthFailed { request_id, kind } => {
            session::handle_soft_logout_reauth_failed(state, request_id, kind)
        }
        AppAction::AccountManagementRequested {
            request_id,
            operation,
        } => account::handle_account_management_requested(state, request_id, operation),
        AppAction::AccountManagementUiaRequired {
            request_id,
            flow_id,
            operation,
        } => account::handle_account_management_uia_required(state, request_id, flow_id, operation),
        AppAction::AccountManagementSucceeded {
            request_id,
            operation,
        } => account::handle_account_management_succeeded(state, request_id, operation),
        AppAction::AccountManagementFailed {
            request_id,
            operation,
            kind,
        } => account::handle_account_management_failed(state, request_id, operation, kind),
        AppAction::AccountManagementAuthSubmitted {
            request_id,
            flow_id,
        } => account::handle_account_management_auth_submitted(state, request_id, flow_id),
        AppAction::AccountManagementCapabilitiesLoadRequested => {
            account::handle_account_management_capabilities_load_requested(state)
        }
        AppAction::AccountManagementCapabilitiesLoaded {
            change_password,
            deactivate_account,
        } => account::handle_account_management_capabilities_loaded(
            state,
            change_password,
            deactivate_account,
        ),
        AppAction::AccountManagementCapabilitiesLoadFailed => {
            account::handle_account_management_capabilities_load_failed(state)
        }
        AppAction::ContactSecurityLoadRequested {
            request_id,
            user_id,
        } => contact_security::handle_load_requested(state, request_id, user_id),
        AppAction::ContactSecurityLoaded {
            request_id,
            user_id,
            summary,
        } => contact_security::handle_loaded(state, request_id, &user_id, summary),
        AppAction::ContactSecurityLoadFailed {
            request_id,
            user_id,
            failure_kind,
        } => contact_security::handle_load_failed(state, request_id, &user_id, failure_kind),
        AppAction::ContactSecurityRefreshed { user_id, summary } => {
            contact_security::handle_refreshed(state, &user_id, summary)
        }
        AppAction::ContactSecurityClosed => contact_security::handle_closed(state),
        AppAction::SenderDeviceAdvisoriesUpdated { room_id, user_ids } => {
            sender_device_advisories::handle_updated(state, room_id, user_ids)
        }
        AppAction::SenderDeviceAdvisoriesCleared { room_id } => {
            sender_device_advisories::handle_cleared(state, &room_id)
        }
        AppAction::AccountNotificationsLoadRequested { request_id } => {
            account_notifications::handle_load_requested(state, request_id)
        }
        AppAction::SavedMessagesHydrated { items } => saved_messages::handle_hydrated(state, items),
        AppAction::SavedMessagesLoadRequested { request_id } => {
            saved_messages::handle_load_requested(state, request_id)
        }
        AppAction::SavedMessagesLoaded { request_id, items } => {
            saved_messages::handle_loaded(state, request_id, items)
        }
        AppAction::SavedMessagesLoadFailed {
            request_id,
            failure_kind,
        } => saved_messages::handle_load_failed(state, request_id, failure_kind),
        AppAction::SavedMessageSaveRequested {
            request_id,
            room_id,
            event_id,
        } => saved_messages::handle_save_requested(state, request_id, room_id, event_id),
        AppAction::SavedMessageUnsaveRequested {
            request_id,
            room_id,
            event_id,
        } => saved_messages::handle_unsave_requested(state, request_id, room_id, event_id),
        AppAction::SavedMessageOperationSucceeded {
            request_id,
            operation,
            items,
        } => saved_messages::handle_operation_succeeded(state, request_id, operation, items),
        AppAction::SavedMessageOperationFailed {
            request_id,
            operation,
            failure_kind,
            items,
        } => saved_messages::handle_operation_failed(
            state,
            request_id,
            operation,
            failure_kind,
            items,
        ),
        AppAction::ImagePacksHydrated {
            account_pack,
            room_packs,
        } => image_packs::handle_hydrated(state, account_pack, room_packs),
        AppAction::ImagePacksLoadRequested { request_id } => {
            image_packs::handle_load_requested(state, request_id)
        }
        AppAction::ImagePacksLoaded {
            request_id,
            account_pack,
            room_packs,
        } => image_packs::handle_loaded(state, request_id, account_pack, room_packs),
        AppAction::ImagePacksLoadFailed {
            request_id,
            failure_kind,
        } => image_packs::handle_load_failed(state, request_id, failure_kind),
        AppAction::ImagePackRoomUpdated { room_id, packs } => {
            image_packs::handle_room_updated(state, room_id, packs)
        }
        AppAction::ImagePackMutationRequested {
            request_id,
            operation,
        } => image_packs::handle_mutation_requested(state, request_id, operation),
        AppAction::ImagePackMutationSucceeded {
            request_id,
            operation,
            scope,
            pack,
        } => image_packs::handle_mutation_succeeded(state, request_id, operation, scope, pack),
        AppAction::ImagePackMutationFailed {
            request_id,
            operation,
            failure_kind,
            reconciled,
        } => image_packs::handle_mutation_failed(
            state,
            request_id,
            operation,
            failure_kind,
            reconciled,
        ),
        AppAction::ImagePackThumbnailRequested {
            request_id,
            mxc_uri,
        } => image_packs::handle_thumbnail_requested(state, request_id, mxc_uri),
        AppAction::ImagePackThumbnailUpdated { mxc_uri, thumbnail } => {
            image_packs::handle_thumbnail_updated(state, mxc_uri, thumbnail)
        }
        AppAction::GifPickerApiKeyHydrated { configured } => {
            gif_picker::handle_api_key_hydrated(state, configured)
        }
        AppAction::GifPickerApiKeyMutationRequested { request_id, saving } => {
            gif_picker::handle_api_key_mutation_requested(state, request_id, saving)
        }
        AppAction::GifPickerApiKeyMutationSucceeded {
            request_id,
            configured,
        } => gif_picker::handle_api_key_mutation_succeeded(state, request_id, configured),
        AppAction::GifPickerApiKeyMutationFailed {
            request_id,
            failure_kind,
        } => gif_picker::handle_api_key_mutation_failed(state, request_id, failure_kind),
        AppAction::GifPickerQueryRequested {
            request_id,
            query_kind,
            offset,
        } => gif_picker::handle_query_requested(state, request_id, query_kind, offset),
        AppAction::GifPickerQuerySucceeded {
            request_id,
            query_kind,
            results,
            has_more,
            next_offset,
        } => gif_picker::handle_query_succeeded(
            state,
            request_id,
            query_kind,
            results,
            has_more,
            next_offset,
        ),
        AppAction::GifPickerQueryFailed {
            request_id,
            query_kind,
            failure_kind,
        } => gif_picker::handle_query_failed(state, request_id, query_kind, failure_kind),
        AppAction::GifPickerSearchReset => gif_picker::handle_search_reset(state),
        AppAction::GifRemoteMediaRequested { url } => {
            gif_picker::handle_remote_media_requested(state, url)
        }
        AppAction::GifRemoteMediaUpdated { url, media_state } => {
            gif_picker::handle_remote_media_updated(state, url, media_state)
        }
        AppAction::AccountNotificationsLoaded {
            request_id,
            snapshot,
        } => account_notifications::handle_loaded(state, request_id, snapshot),
        AppAction::AccountNotificationsLoadFailed {
            request_id,
            failure_kind,
        } => account_notifications::handle_load_failed(state, request_id, failure_kind),
        AppAction::AccountNotificationsOperationRequested {
            request_id,
            operation,
        } => account_notifications::handle_operation_requested(state, request_id, operation),
        AppAction::AccountNotificationsEmailTokenSent {
            request_id,
            operation,
            address,
            resend_count,
        } => account_notifications::handle_email_token_sent(
            state,
            request_id,
            operation,
            address,
            resend_count,
        ),
        AppAction::AccountNotificationsUiaRequired {
            request_id,
            flow_id,
            operation,
        } => account_notifications::handle_uia_required(state, request_id, flow_id, operation),
        AppAction::AccountNotificationsUiaSubmitted {
            request_id,
            flow_id,
        } => account_notifications::handle_uia_submitted(state, request_id, flow_id),
        AppAction::AccountNotificationsOperationSucceeded {
            request_id,
            operation,
            snapshot,
        } => account_notifications::handle_operation_succeeded(
            state, request_id, operation, snapshot,
        ),
        AppAction::AccountNotificationsOperationFailed {
            request_id,
            operation,
            failure_kind,
            snapshot,
        } => account_notifications::handle_operation_failed(
            state,
            request_id,
            operation,
            failure_kind,
            snapshot,
        ),
        AppAction::AccountNotificationsPendingEmailCancelled => {
            account_notifications::handle_pending_email_cancelled(state)
        }
        AppAction::AccountNotificationsPendingEmailVerified => {
            account_notifications::handle_pending_email_verified(state)
        }
        AppAction::CurrentSessionStatusRefreshRequested {
            request_id,
            trigger,
            now_ms,
        } => session_status::handle_refresh_requested(state, request_id, trigger, now_ms),
        AppAction::CurrentSessionStatusCheckDue { token, now_ms } => {
            session_status::handle_check_due(state, token, now_ms)
        }
        AppAction::CurrentSessionStatusRefreshed {
            request_id,
            details,
        } => session_status::handle_refreshed(state, request_id, details),
        AppAction::CurrentSessionStatusRefreshFailed {
            request_id,
            kind,
            checked_at_ms,
        } => session_status::handle_refresh_failed(state, request_id, kind, checked_at_ms),
        AppAction::SettingsLoaded { values } => settings::handle_settings_loaded(state, values),
        AppAction::AccountSettingsLoaded { values } => {
            settings::handle_account_settings_loaded(state, values)
        }
        AppAction::AppSettingsSynchronized { values } => {
            settings::handle_app_settings_synchronized(state, values)
        }
        AppAction::SettingsLoadFailed { message } => {
            settings::handle_settings_load_failed(state, message)
        }
        AppAction::SettingsUpdateRequested { request_id, patch } => {
            settings::handle_settings_update_requested(state, request_id, patch)
        }
        AppAction::SettingsPersisted { request_id } => {
            settings::handle_settings_persisted(state, request_id)
        }
        AppAction::SettingsPersistFailed {
            request_id,
            message,
        } => settings::handle_settings_persist_failed(state, request_id, message),
        AppAction::RoomHistoryCommitted { room_history } => {
            settings::handle_room_history_committed(state, room_history)
        }
        AppAction::NotificationDeliveryObserved { delivery } => {
            notification_delivery::handle_observed(state, delivery)
        }
        AppAction::RoomUrlPreviewOverrideSet {
            request_id,
            room_id,
            enabled,
        } => settings::handle_room_url_preview_override_set(state, request_id, room_id, enabled),
        AppAction::RoomIndexingOverrideSet {
            request_id,
            room_id,
            preference,
        } => settings::handle_room_indexing_override_set(state, request_id, room_id, preference),
        AppAction::RoomNotificationPolicySynced { generation } => {
            settings::handle_room_notification_policy_synced(state, generation)
        }
        AppAction::RoomNotificationModeConfirmed {
            request_id,
            room_id,
            mode,
        } => settings::handle_room_notification_mode_confirmed(state, request_id, room_id, mode),
        AppAction::RoomNotificationModesObserved {
            generation,
            source,
            modes,
        } => settings::handle_room_notification_modes_observed(state, generation, source, modes),
        AppAction::RoomPreferencesLoaded { preferences } => {
            settings::handle_room_preferences_loaded(state, preferences)
        }
        AppAction::RoomActivityLoaded { activity } => {
            room::handle_room_activity_loaded(state, activity)
        }
        AppAction::RoomNotificationModeSet {
            request_id,
            room_id,
            mode,
        } => settings::handle_room_notification_mode_set(state, request_id, room_id, mode),
        AppAction::RoomNotificationModeCompleted {
            request_id,
            room_id,
        } => settings::handle_room_notification_mode_completed(state, request_id, room_id),
        AppAction::RoomNotificationModeFailed {
            request_id,
            room_id,
            kind,
        } => settings::handle_room_notification_mode_failed(state, request_id, room_id, kind),
        AppAction::OwnProfileUpdated { profile } => {
            profile::handle_own_profile_updated(state, profile)
        }
        AppAction::UserProfilesUpdated { profiles } => {
            profile::handle_user_profiles_updated(state, profiles)
        }
        AppAction::SpaceChildrenLoadRequested {
            space_id,
            generation,
        } => space_children::handle_load_requested(state, space_id, generation),
        AppAction::SpaceChildrenLoaded {
            space_id,
            generation,
            children,
            can_edit_suggested,
        } => {
            space_children::handle_loaded(state, space_id, generation, children, can_edit_suggested)
        }
        AppAction::SpaceChildSuggestedUpdateRequested {
            request_id,
            space_id,
            child_room_id,
            suggested,
        } => space_children::handle_suggested_update_requested(
            state,
            request_id,
            space_id,
            child_room_id,
            suggested,
        ),
        AppAction::SpaceChildSuggestedUpdateSettled {
            request_id,
            space_id,
            child_room_id,
            suggested,
            failure,
        } => space_children::handle_suggested_update_settled(
            state,
            request_id,
            space_id,
            child_room_id,
            suggested,
            failure,
        ),
        AppAction::SuggestedRoomsJoinRequested {
            request_id,
            space_id,
        } => space_children::handle_suggested_rooms_join_requested(state, request_id, space_id),
        AppAction::SuggestedRoomsJoinSettled {
            request_id,
            space_id,
            outcomes,
        } => space_children::handle_suggested_rooms_join_settled(
            state, request_id, space_id, outcomes,
        ),
        AppAction::SuggestedRoomsOfferDismissed { space_id } => {
            space_children::handle_suggested_rooms_offer_dismissed(state, space_id)
        }
        AppAction::SpaceChildrenLoadFailed {
            space_id,
            generation,
            failure,
        } => space_children::handle_load_failed(state, space_id, generation, failure),
        AppAction::SpaceMembersLoadRequested {
            request_id,
            space_id,
            generation,
        } => space_members::handle_load_requested(state, request_id, space_id, generation),
        AppAction::SpaceMembersLoaded {
            request_id,
            projection,
        } => space_members::handle_loaded(state, request_id, projection),
        AppAction::SpaceMembersProfilesObserved {
            request_id,
            profiles,
        } => space_members::handle_profiles_observed(state, request_id, profiles),
        AppAction::SpaceMembersProjectionReconciled {
            request_id,
            projection,
            profiles,
        } => space_members::handle_projection_reconciled(state, request_id, projection, profiles),
        AppAction::SpaceMembersBackgroundProjectionReconciled {
            request_id,
            space_id,
            generation,
            projection,
            profiles,
        } => space_members::handle_background_projection_reconciled(
            state, request_id, space_id, generation, projection, profiles,
        ),
        AppAction::SpaceMemberRoleUpdateRequested {
            request_id,
            space_id,
            user_id,
            generation,
            expected_power_levels_revision,
            expected_power_level,
            power_level,
            confirmed,
        } => space_members::handle_role_update_requested(
            state,
            request_id,
            space_id,
            user_id,
            generation,
            expected_power_levels_revision,
            expected_power_level,
            power_level,
            confirmed,
        ),
        AppAction::SpaceMemberRoleUpdateSettled {
            request_id,
            space_id,
            user_id,
            generation,
            outcome,
            sent_revision,
            projection,
        } => space_members::handle_role_update_settled(
            state,
            request_id,
            space_id,
            user_id,
            generation,
            outcome,
            sent_revision,
            projection,
        ),
        AppAction::SpaceMembersLoadFailed {
            request_id,
            space_id,
            generation,
            kind,
        } => space_members::handle_load_failed(state, request_id, space_id, generation, kind),
        AppAction::SpaceMemberInviteRequested {
            request_id,
            space_id,
            user_id,
            generation,
        } => {
            space_members::handle_invite_requested(state, request_id, space_id, user_id, generation)
        }
        AppAction::SpaceMemberInviteSettled {
            request_id,
            space_id,
            user_id,
            generation,
            outcome,
        } => space_members::handle_invite_settled(
            state, request_id, space_id, user_id, generation, outcome,
        ),
        AppAction::SpaceMemberInviteCancellationRequested {
            request_id,
            space_id,
            user_id,
            generation,
        } => space_members::handle_cancellation_requested(
            state, request_id, space_id, user_id, generation,
        ),
        AppAction::SpaceMemberInviteCancellationSettled {
            request_id,
            space_id,
            user_id,
            generation,
            outcome,
        } => space_members::handle_cancellation_settled(
            state, request_id, space_id, user_id, generation, outcome,
        ),
        AppAction::MentionCandidatesDemanded {
            request_id,
            generation,
            room_id,
            surface,
            query,
        } => mention::handle_demanded(state, request_id, generation, room_id, surface, query),
        AppAction::MentionCandidatesProjected {
            request_id,
            generation,
            room_id,
            surface,
            query,
            completeness,
            candidates,
            room_mention_allowed,
        } => mention::handle_projected(
            state,
            request_id,
            generation,
            room_id,
            surface,
            query,
            completeness,
            candidates,
            room_mention_allowed,
        ),
        AppAction::MentionCandidatesFailed {
            request_id,
            generation,
            room_id,
            surface,
            query,
            kind,
        } => mention::handle_failed(state, request_id, generation, room_id, surface, query, kind),
        AppAction::LocalUserAliasesLoaded { aliases } => {
            profile::handle_local_user_aliases_loaded(state, aliases)
        }
        AppAction::LocalUserAliasUpdateRequested {
            request_id,
            user_id,
            alias,
        } => profile::handle_local_user_alias_update_requested(state, request_id, user_id, alias),
        AppAction::LocalUserAliasUpdateSucceeded { request_id } => {
            profile::handle_local_user_alias_update_succeeded(state, request_id)
        }
        AppAction::LocalUserAliasUpdateFailed {
            request_id,
            message,
        } => profile::handle_local_user_alias_update_failed(state, request_id, message),
        AppAction::IgnoredUsersLoaded { user_ids } => {
            profile::handle_ignored_users_loaded(state, user_ids)
        }
        AppAction::IgnoredUserUpdateRequested {
            request_id,
            user_id,
            ignored,
        } => profile::handle_ignored_user_update_requested(state, request_id, user_id, ignored),
        AppAction::IgnoredUserUpdateSucceeded { request_id } => {
            profile::handle_ignored_user_update_succeeded(state, request_id)
        }
        AppAction::IgnoredUserUpdateFailed {
            request_id,
            user_id,
            ignored,
            message,
        } => {
            profile::handle_ignored_user_update_failed(state, request_id, user_id, ignored, message)
        }
        AppAction::ProfileUpdateRequested {
            request_id,
            request,
        } => profile::handle_profile_update_requested(state, request_id, request),
        AppAction::ProfileUpdateSucceeded {
            request_id,
            profile,
        } => profile::handle_profile_update_succeeded(state, request_id, profile),
        AppAction::ProfileUpdateFailed {
            request_id,
            message,
        } => profile::handle_profile_update_failed(state, request_id, message),
        AppAction::AvatarThumbnailUpdated { mxc_uri, thumbnail } => {
            profile::handle_avatar_thumbnail_updated(state, mxc_uri, thumbnail)
        }
        AppAction::SyncStarted => sync::handle_sync_started(state),
        AppAction::SyncFailed { reason } => sync::handle_sync_failed(state, reason),
        AppAction::SyncReconnecting { reason } => sync::handle_sync_reconnecting(state, reason),
        AppAction::SyncRecovered => sync::handle_sync_recovered(state),
        AppAction::SyncStopped => sync::handle_sync_stopped(state),
        AppAction::SyncStatusChanged { generation, status } => {
            sync::handle_sync_status_changed(state, generation, status)
        }
        AppAction::RoomListUpdated { spaces, rooms } => {
            room::handle_room_list_updated(state, spaces, rooms)
        }
        AppAction::RoomLeftLocally { room_id } => room::handle_room_left_locally(state, room_id),
        AppAction::RoomJoinedLocally { room_id } => {
            room::handle_room_joined_locally(state, room_id)
        }
        AppAction::RoomListBootstrapStarted { generation, source } => {
            room::handle_room_list_bootstrap_started(state, generation, source)
        }
        AppAction::RoomListSnapshotProvisional {
            generation,
            source,
            spaces,
            rooms,
            invites,
        } => room::handle_room_list_snapshot_provisional(
            state, generation, source, spaces, rooms, invites,
        ),
        AppAction::RoomListSnapshotAuthoritative {
            generation,
            source,
            spaces,
            rooms,
            invites,
        } => room::handle_room_list_snapshot_authoritative(
            state, generation, source, spaces, rooms, invites,
        ),
        AppAction::RoomListBootstrapFailed {
            generation,
            source,
            kind,
        } => room::handle_room_list_bootstrap_failed(state, generation, source, kind),
        AppAction::RoomAccessUpdated {
            generation,
            source,
            authoritative,
            observations,
        } => {
            room::handle_room_access_updated(state, generation, source, authoritative, observations)
        }
        AppAction::RoomDirectoryVisibilityObserved {
            room_id,
            visibility,
        } => room_management::handle_room_directory_visibility_observed(state, room_id, visibility),
        AppAction::RoomListFilterSelected { filter } => {
            room::handle_room_list_filter_selected(state, filter)
        }
        AppAction::RoomListFilterApplied { projection } => {
            room::handle_room_list_filter_applied(state, projection)
        }
        AppAction::RoomTagsUpdated { room_id, tags } => {
            room::handle_room_tags_updated(state, room_id, tags)
        }
        AppAction::RoomTagSet { room_id, tag, info } => {
            room::handle_room_tag_set(state, room_id, tag, info)
        }
        AppAction::RoomTagRemoved { room_id, tag } => {
            room::handle_room_tag_removed(state, room_id, tag)
        }
        AppAction::RoomPinnedEventsUpdated { room_id, pinned } => {
            room::handle_room_pinned_events_updated(state, room_id, pinned)
        }
        AppAction::PinEventRequested {
            request_id,
            room_id,
            event_id,
        } => room::handle_pin_event_requested(state, request_id, room_id, event_id),
        AppAction::PinEventCompleted {
            request_id,
            room_id,
        } => room::handle_pin_event_completed(state, request_id, room_id),
        AppAction::PinEventFailed {
            request_id,
            room_id,
            kind,
        } => room::handle_pin_event_failed(state, request_id, room_id, kind),
        AppAction::UnpinEventRequested {
            request_id,
            room_id,
            event_id,
        } => room::handle_unpin_event_requested(state, request_id, room_id, event_id),
        AppAction::UnpinEventCompleted {
            request_id,
            room_id,
        } => room::handle_unpin_event_completed(state, request_id, room_id),
        AppAction::UnpinEventFailed {
            request_id,
            room_id,
            kind,
        } => room::handle_unpin_event_failed(state, request_id, room_id, kind),
        AppAction::RoomMarkedAsReadRequested {
            request_id,
            room_id,
            event_id,
        } => room::handle_room_marked_as_read_requested(state, request_id, room_id, event_id),
        AppAction::RoomMarkedAsReadSucceeded {
            request_id,
            room_id,
        } => room::handle_room_marked_as_read_succeeded(state, request_id, room_id),
        AppAction::RoomMarkedAsReadFailed {
            request_id,
            room_id,
            kind,
        } => room::handle_room_marked_as_read_failed(state, request_id, room_id, kind),
        AppAction::RoomAndThreadsMarkedAsReadRequested {
            request_id,
            room_id,
        } => room::handle_room_and_threads_marked_as_read_requested(state, request_id, room_id),
        AppAction::RoomAndThreadsMarkedAsReadSucceeded {
            request_id,
            room_id,
            boundary_event_id,
        } => room::handle_room_and_threads_marked_as_read_succeeded(
            state,
            request_id,
            room_id,
            boundary_event_id,
        ),
        AppAction::RoomAndThreadsMarkedAsReadFailed {
            request_id,
            room_id,
            kind,
        } => room::handle_room_and_threads_marked_as_read_failed(state, request_id, room_id, kind),
        AppAction::RoomMarkedAsUnreadRequested {
            request_id,
            room_id,
            unread,
        } => room::handle_room_marked_as_unread_requested(state, request_id, room_id, unread),
        AppAction::RoomMarkedAsUnreadSucceeded {
            request_id,
            room_id,
            unread,
        } => room::handle_room_marked_as_unread_succeeded(state, request_id, room_id, unread),
        AppAction::RoomMarkedAsUnreadFailed {
            request_id,
            room_id,
            kind,
        } => room::handle_room_marked_as_unread_failed(state, request_id, room_id, kind),
        AppAction::DirectoryQueryRequested { request_id, query } => {
            directory::handle_directory_query_requested(state, request_id, query)
        }
        AppAction::DirectoryQuerySucceeded {
            request_id,
            query,
            rooms,
            next_batch,
        } => {
            directory::handle_directory_query_succeeded(state, request_id, query, rooms, next_batch)
        }
        AppAction::DirectoryQueryFailed {
            request_id,
            query,
            kind,
        } => directory::handle_directory_query_failed(state, request_id, query, kind),
        AppAction::DirectoryPreviewRequested {
            request_id,
            room_id_or_alias,
            via_servers,
        } => directory::handle_directory_preview_requested(
            state,
            request_id,
            room_id_or_alias,
            via_servers,
        ),
        AppAction::DirectoryPreviewLoaded { request_id, room } => {
            directory::handle_directory_preview_loaded(state, request_id, room)
        }
        AppAction::DirectoryPreviewFailed {
            request_id,
            room_id_or_alias,
            via_servers,
            kind,
        } => directory::handle_directory_preview_failed(
            state,
            request_id,
            room_id_or_alias,
            via_servers,
            kind,
        ),
        AppAction::DirectoryPreviewDismissed => {
            directory::handle_directory_preview_dismissed(state)
        }
        AppAction::DirectoryJoinRequested {
            request_id,
            room_id_or_alias,
            via_servers,
        } => directory::handle_directory_join_requested(
            state,
            request_id,
            room_id_or_alias,
            via_servers,
        ),
        AppAction::DirectoryJoinSucceeded {
            request_id,
            room_id,
        } => directory::handle_directory_join_succeeded(state, request_id, room_id),
        AppAction::DirectoryJoinFailed {
            request_id,
            room_id_or_alias,
            via_servers,
            kind,
        } => directory::handle_directory_join_failed(
            state,
            request_id,
            room_id_or_alias,
            via_servers,
            kind,
        ),
        AppAction::HistoryKeyRecoveryChanged {
            room_id,
            state: next,
        } => {
            let current = state
                .room_management
                .history_keys
                .entry(room_id)
                .or_default();
            let regresses_same_operation = next.generation == current.generation
                && matches!(
                    next.status,
                    crate::HistoryKeyRecoveryStatus::Sending
                        | crate::HistoryKeyRecoveryStatus::Idle
                )
                && !matches!(
                    current.status,
                    crate::HistoryKeyRecoveryStatus::Sending
                        | crate::HistoryKeyRecoveryStatus::Idle
                );
            if next.generation >= current.generation && !regresses_same_operation {
                *current = next;
            }
            Vec::new()
        }
        AppAction::RoomTopicObserved {
            room_id,
            account_epoch,
            topic,
            can_change_topic,
        } => {
            if is_session_ready(state)
                && state.sliding_sync_account_epoch == account_epoch
                && state.room_management.selected_room_id.as_deref() == Some(room_id.as_str())
                && let Some(settings) = state
                    .room_management
                    .settings
                    .as_mut()
                    .filter(|settings| settings.room_id == room_id)
            {
                settings.topic = topic;
                settings.permissions.can_change_topic = can_change_topic;
            }
            Vec::new()
        }
        AppAction::RoomSettingsSnapshotLoaded { room_id, settings } => {
            room_management::handle_room_settings_snapshot_loaded(state, room_id, settings)
        }
        AppAction::RoomSettingUpdateRequested {
            request_id,
            room_id,
            change,
        } => room_management::handle_room_setting_update_requested(
            state, request_id, room_id, &change,
        ),
        AppAction::RoomSettingUpdateSucceeded {
            request_id,
            room_id,
            change,
            settings,
        } => room_management::handle_room_setting_update_succeeded(
            state, request_id, room_id, &change, settings,
        ),
        AppAction::RoomSettingUpdateFailed {
            request_id,
            room_id,
            kind,
        } => room_management::handle_room_setting_update_failed(state, request_id, room_id, kind),
        AppAction::RoomAccessDraftRuleSet { scope, rule } => {
            room_management::handle_room_access_draft_rule_set(state, scope, rule)
        }
        AppAction::RoomAccessDraftAllowTargetsSet {
            scope,
            allow_targets,
        } => {
            room_management::handle_room_access_draft_allow_targets_set(state, scope, allow_targets)
        }
        AppAction::RoomAccessDraftAllowTargetToggled {
            scope,
            target,
            selected,
        } => room_management::handle_room_access_draft_allow_target_toggled(
            state, scope, target, selected,
        ),
        AppAction::RoomAccessDraftHistorySet { scope, history } => {
            room_management::handle_room_access_draft_history_set(state, scope, history)
        }
        AppAction::RoomAccessDraftReset { scope } => {
            room_management::handle_room_access_draft_reset(state, scope)
        }
        AppAction::RoomAccessDraftOpened { scope, create } => {
            room_management::handle_room_access_draft_opened(state, scope, create)
        }
        AppAction::RoomModerationRequested {
            request_id,
            room_id,
            target_user_id: _,
            action,
            reason: _,
        } => room_management::handle_room_moderation_requested(state, request_id, room_id, action),
        AppAction::RoomModerationSucceeded {
            request_id,
            room_id,
            target_user_id,
            action,
        } => room_management::handle_room_moderation_succeeded(
            state,
            request_id,
            room_id,
            target_user_id,
            action,
        ),
        AppAction::RoomModerationFailed {
            request_id,
            room_id,
            target_user_id: _,
            action: _,
            kind,
        } => room_management::handle_room_moderation_failed(state, request_id, room_id, kind),
        AppAction::RoomMemberRoleUpdateRequested {
            request_id,
            room_id,
            target_user_id: _,
            power_level: _,
        } => room_management::handle_room_member_role_update_requested(state, request_id, room_id),
        AppAction::RoomMemberRoleUpdateSucceeded {
            request_id,
            room_id,
            target_user_id,
            power_level,
        } => room_management::handle_room_member_role_update_succeeded(
            state,
            request_id,
            room_id,
            target_user_id,
            power_level,
        ),
        AppAction::RoomMemberRoleUpdateFailed {
            request_id,
            room_id,
            target_user_id: _,
            kind,
        } => {
            room_management::handle_room_member_role_update_failed(state, request_id, room_id, kind)
        }
        AppAction::ActivityOpened { request_id } => {
            activity::handle_activity_opened(state, request_id)
        }
        AppAction::ActivityClosed => activity::handle_activity_closed(state),
        AppAction::ActivitySnapshotLoaded {
            request_id,
            active_tab,
            recent,
            unread,
            excluded_room_ids,
        } => activity::handle_activity_snapshot_loaded(
            state,
            request_id,
            active_tab,
            recent,
            unread,
            excluded_room_ids,
        ),
        AppAction::ActivityRowsObserved { .. } => activity::handle_activity_rows_observed(state),
        AppAction::CanonicalActivityWindowReconciled { .. }
        | AppAction::CanonicalActivityWindowChanged { .. }
        | AppAction::CanonicalActivityWindowReleased { .. } => {
            activity::handle_canonical_activity_window_reconciled(state)
        }
        AppAction::ActivityResolutionRowsObserved { .. } => {
            activity::handle_activity_rows_observed(state)
        }
        AppAction::ActivityRowsUpdated {
            recent,
            unread,
            excluded_room_ids,
        } => activity::handle_activity_rows_updated(state, recent, unread, excluded_room_ids),
        AppAction::ActivityResolutionStarted {
            generation,
            unresolved_room_count,
        } => activity::handle_activity_resolution_started(state, generation, unresolved_room_count),
        AppAction::ActivityResolutionSucceeded { generation } => {
            activity::handle_activity_resolution_succeeded(state, generation)
        }
        AppAction::ActivityResolutionFailed {
            generation,
            unresolved_room_count,
            kind,
        } => activity::handle_activity_resolution_failed(
            state,
            generation,
            unresolved_room_count,
            kind,
        ),
        AppAction::ActivityTabSelected { tab } => {
            activity::handle_activity_tab_selected(state, tab)
        }
        AppAction::ActivityMarkReadRequested { request_id, target } => {
            activity::handle_activity_mark_read_requested(state, request_id, target)
        }
        AppAction::ActivityMarkReadSucceeded {
            request_id,
            cleared_event_ids,
        } => activity::handle_activity_mark_read_succeeded(state, request_id, cleared_event_ids),
        AppAction::ActivityMarkReadFailed {
            request_id,
            target,
            kind,
        } => activity::handle_activity_mark_read_failed(state, request_id, target, kind),
        AppAction::LocalEncryptionProbeRequested { request_id } => {
            local_encryption::handle_local_encryption_probe_requested(state, request_id)
        }
        AppAction::LocalEncryptionHealthChanged { request_id, health } => {
            local_encryption::handle_local_encryption_health_changed(state, request_id, health)
        }
        AppAction::ResetLocalDataRequested { request_id } => {
            local_encryption::handle_reset_local_data_requested(state, request_id)
        }
        AppAction::ResetLocalDataCompleted { request_id } => {
            local_encryption::handle_reset_local_data_completed(state, request_id)
        }
        AppAction::ResetLocalDataFailed { request_id } => {
            local_encryption::handle_reset_local_data_failed(state, request_id)
        }
        AppAction::NativeAttentionUpdated { attention } => {
            native_attention::handle_native_attention_updated(state, attention)
        }
        AppAction::NativeWindowFocusChanged {
            focused,
            observation_generation,
        } => native_attention::handle_native_window_focus_changed(
            state,
            focused,
            observation_generation,
        ),
        AppAction::NativeAttentionDispatchStarted { dispatch_id } => {
            native_attention::handle_dispatch_started(state, dispatch_id)
        }
        AppAction::NativeAttentionDispatchSettled {
            dispatch_id,
            outcome,
        } => native_attention::handle_dispatch_settled(state, dispatch_id, outcome),
        AppAction::JapaneseCatalogProfileChanged { profile } => {
            native_attention::handle_japanese_catalog_profile_changed(state, profile)
        }
        AppAction::InviteListUpdated { invites } => {
            navigation::handle_invite_list_updated(state, invites)
        }
        AppAction::InviteWorkflowOpened { room_id } => {
            invite_workflow::handle_invite_workflow_opened(state, room_id)
        }
        AppAction::InviteWorkflowClosed => invite_workflow::handle_invite_workflow_closed(state),
        AppAction::InviteTargetQueryChanged { room_id, query } => {
            invite_workflow::handle_invite_target_query_changed(state, room_id, query)
        }
        AppAction::InviteScopeSelected { room_id, scope } => {
            invite_workflow::handle_invite_scope_selected(state, room_id, scope)
        }
        AppAction::InviteTargetSelected { room_id, user_id } => {
            invite_workflow::handle_invite_target_selected(state, room_id, user_id)
        }
        AppAction::InviteTargetRemoved { user_id } => {
            invite_workflow::handle_invite_target_removed(state, user_id)
        }
        AppAction::InviteBatchRequested {
            request_id,
            room_id,
            user_ids,
            scope,
        } => invite_workflow::handle_invite_batch_requested(
            state, request_id, room_id, user_ids, scope,
        ),
        AppAction::InviteBatchCompleted {
            request_id,
            room_id,
            results,
        } => invite_workflow::handle_invite_batch_completed(state, request_id, room_id, results),
        AppAction::InviteBatchFailed {
            request_id,
            room_id,
            kind,
        } => invite_workflow::handle_invite_batch_failed(state, request_id, room_id, kind),
        AppAction::NavigationLoaded { navigation } => {
            navigation::handle_navigation_loaded(state, navigation)
        }
        AppAction::NavigationPreferenceUpdated { update } => {
            navigation::handle_navigation_preference_updated(state, update)
        }
        AppAction::EventNavigationStarted { source } => {
            navigation::handle_event_navigation_started(state, source)
        }
        AppAction::EventNavigationAnchored { generation } => {
            navigation::handle_event_navigation_anchored(state, generation)
        }
        AppAction::EventNavigationLiveFallback { generation } => {
            navigation::handle_event_navigation_live_fallback(state, generation)
        }
        AppAction::EventNavigationInPlace {
            generation,
            event_id,
        } => navigation::handle_event_navigation_in_place(state, generation, event_id),
        AppAction::EventNavigationFailed { generation, kind } => {
            navigation::handle_event_navigation_failed(state, generation, kind)
        }
        AppAction::EventNavigationCleared => navigation::handle_event_navigation_cleared(state),
        AppAction::EventNavigationFailureDismissed => {
            navigation::handle_event_navigation_failure_dismissed(state)
        }
        AppAction::OwnSessionsChecked {
            devices,
            current_session_verified,
        } => e2ee::handle_own_sessions_checked(state, devices, current_session_verified),
        AppAction::UnverifiedOwnSessionsAlertDismissed => {
            e2ee::handle_unverified_own_sessions_alert_dismissed(state)
        }
        AppAction::TimelineScrollAnchorUpdated { room_id, anchor } => {
            navigation::handle_timeline_scroll_anchor_updated(state, room_id, anchor)
        }
        AppAction::EnterAnchoredTimeline { room_id, event_id } => {
            navigation::handle_enter_anchored_timeline(state, room_id, event_id)
        }
        AppAction::ReturnMainTimelineToLive { room_id } => {
            navigation::handle_return_main_timeline_to_live(state, room_id)
        }
        AppAction::SelectSpace { space_id } => navigation::handle_select_space(state, space_id),
        AppAction::SelectSpaceWithoutRoom { space_id } => {
            navigation::handle_select_space_without_room(state, space_id)
        }
        AppAction::RestorePriorNavigationSnapshot {
            active_filter,
            last_selection_by_space_id,
            last_room_by_space_id,
        } => navigation::handle_restore_prior_navigation_snapshot(
            state,
            active_filter,
            last_selection_by_space_id,
            last_room_by_space_id,
        ),
        AppAction::ReorderSpaces { space_ids } => {
            navigation::handle_reorder_spaces(state, space_ids)
        }
        AppAction::SpaceOrderWriteFailed { space_id, order } => {
            navigation::handle_space_order_write_failed(state, space_id, order)
        }
        AppAction::SelectRoom { room_id } => navigation::handle_select_room(state, room_id),
        AppAction::TimelineSubscribed { room_id } => {
            timeline::handle_timeline_subscribed(state, room_id)
        }
        AppAction::TimelineSubscriptionFailed {
            room_id,
            message: _,
        } => timeline::handle_timeline_subscription_failed(state, room_id),
        AppAction::TimelineContinuityInspectionStarted {
            room_id,
            generation,
        } => timeline::handle_timeline_continuity_inspection_started(state, room_id, generation),
        AppAction::TimelineContinuityInspected {
            room_id,
            generation,
            inspection,
        } => timeline::handle_timeline_continuity_inspected(state, room_id, generation, inspection),
        AppAction::TimelineGapRepairStarted {
            room_id,
            generation,
            gap_count,
        } => timeline::handle_timeline_gap_repair_started(state, room_id, generation, gap_count),
        AppAction::TimelineGapRepairProgressed {
            room_id,
            generation,
            gap_count,
            batches_processed,
            minimum_batch_id,
        } => timeline::handle_timeline_gap_repair_progressed(
            state,
            room_id,
            generation,
            gap_count,
            batches_processed,
            minimum_batch_id,
        ),
        AppAction::TimelineGapRepairFailed {
            room_id,
            generation,
            gap_count,
            batches_processed,
            kind,
        } => timeline::handle_timeline_gap_repair_failed(
            state,
            room_id,
            generation,
            gap_count,
            batches_processed,
            kind,
        ),
        AppAction::TimelineBackPaginationRequested { room_id } => {
            timeline::handle_timeline_back_pagination_requested(state, room_id)
        }
        AppAction::TimelineBackPaginationFinished { room_id } => {
            timeline::handle_timeline_back_pagination_finished(state, room_id)
        }
        AppAction::ScheduledSendCapabilityChanged { capability } => {
            timeline::handle_scheduled_send_capability_changed(state, capability)
        }
        AppAction::ScheduledSendsLoaded { scheduled_sends } => {
            timeline::handle_scheduled_sends_loaded(state, scheduled_sends)
        }
        AppAction::ScheduledSendCreated { item } => {
            timeline::handle_scheduled_send_created(state, item)
        }
        AppAction::ScheduledSendCreatedAtRevision {
            item,
            draft_revision,
        } => timeline::handle_scheduled_send_created_at_revision(state, item, draft_revision),
        AppAction::ScheduledSendDispatchStarted { scheduled_id } => {
            timeline::handle_scheduled_send_dispatch_started(state, scheduled_id)
        }
        AppAction::ScheduledSendDispatchFailed {
            scheduled_id,
            retry_at_ms,
        } => timeline::handle_scheduled_send_dispatch_failed(state, scheduled_id, retry_at_ms),
        AppAction::ScheduledSendRescheduled {
            scheduled_id,
            body,
            document,
            send_at_ms,
            handle,
        } => timeline::handle_scheduled_send_rescheduled(
            state,
            scheduled_id,
            body,
            document,
            send_at_ms,
            handle,
        ),
        AppAction::ScheduledSendCancelled {
            scheduled_id,
            delay_id,
        } => timeline::handle_scheduled_send_cancelled(state, scheduled_id, delay_id),
        AppAction::ScheduledSendDispatched { scheduled_id } => {
            timeline::handle_scheduled_send_dispatched(state, scheduled_id)
        }
        AppAction::ScheduledSendServerCheckStarted {
            scheduled_id,
            delay_id,
        } => timeline::handle_scheduled_send_server_check_started(state, scheduled_id, delay_id),
        AppAction::ScheduledSendServerCheckDeferred {
            scheduled_id,
            delay_id,
            recheck_at_ms,
        } => timeline::handle_scheduled_send_server_check_deferred(
            state,
            scheduled_id,
            delay_id,
            recheck_at_ms,
        ),
        AppAction::ScheduledSendServerDelivered {
            scheduled_id,
            delay_id,
        } => timeline::handle_scheduled_send_server_delivered(state, scheduled_id, delay_id),
        AppAction::ScheduledSendServerCancelledElsewhere {
            scheduled_id,
            delay_id,
        } => timeline::handle_scheduled_send_server_cancelled_elsewhere(
            state,
            scheduled_id,
            delay_id,
        ),
        AppAction::ScheduledSendPersistenceFailed { message } => {
            timeline::handle_scheduled_send_persistence_failed(state, message)
        }
        AppAction::ScheduledSendPersisted => timeline::handle_scheduled_send_persisted(state),
        AppAction::UploadStagingChanged { target, items } => {
            timeline::handle_upload_staging_changed(state, target, items)
        }
        AppAction::UploadStagingCaptionChanged {
            target,
            staged_id,
            caption,
        } => timeline::handle_upload_staging_caption_changed(state, target, staged_id, caption),
        AppAction::UploadStagingCompressionChanged {
            target,
            staged_id,
            compression_choice,
        } => timeline::handle_upload_staging_compression_changed(
            state,
            target,
            staged_id,
            compression_choice,
        ),
        AppAction::UploadStagingOutputSelected {
            target,
            staged_id,
            selection,
        } => timeline::handle_upload_staging_output_selected(state, target, staged_id, selection),
        AppAction::UploadStagingCleared { target } => {
            timeline::handle_upload_staging_cleared(state, target)
        }
        AppAction::MediaGalleryUpdated {
            room_id,
            items,
            pagination,
        } => timeline::handle_media_gallery_updated(state, room_id, items, pagination),
        AppAction::DisplayMediaReplaced { room_id, entries } => {
            if !is_session_ready(state)
                || state.timeline.room_id.as_deref() != Some(&room_id)
                || state.timeline.display_media == entries
            {
                Vec::new()
            } else {
                state.timeline.display_media = entries;
                vec![AppEffect::EmitUiEvent(UiEvent::TimelineChanged { room_id })]
            }
        }
        AppAction::MediaDownloadUpdated {
            room_id,
            event_id,
            state: download_state,
        } => timeline::handle_media_download_updated(state, room_id, event_id, download_state),
        AppAction::ReplyQuoteThumbnailUpdated {
            room_id,
            quoted_event_id,
            state: download_state,
        } => timeline::handle_reply_quote_thumbnail_updated(
            state,
            room_id,
            quoted_event_id,
            download_state,
        ),
        AppAction::ComposerDraftsLoaded { drafts } => {
            timeline::handle_composer_drafts_loaded(state, drafts)
        }
        AppAction::ComposerDraftChanged { room_id, document } => {
            let Ok(revision) = crate::ComposerDraftRevision::checked_successor(
                state.composer_drafts.room_revision(&room_id),
                crate::ComposerDraftRevision::ZERO,
            ) else {
                return Vec::new();
            };
            timeline::handle_composer_draft_changed(state, room_id, document, revision)
        }
        AppAction::ComposerDraftChangedAtRevision {
            room_id,
            document,
            revision,
        } => timeline::handle_composer_draft_changed(state, room_id, document, revision),
        AppAction::ComposerDraftSeeded { room_id, document } => {
            timeline::handle_composer_draft_seeded(state, room_id, document)
        }
        AppAction::AssistantDraftStaged {
            target,
            document,
            client_name,
            replace,
            reply_to_event_id,
        } => timeline::handle_assistant_draft_staged(
            state,
            target,
            document,
            client_name,
            replace,
            reply_to_event_id,
        ),
        AppAction::AssistantDraftMarkerDismissed { target } => {
            timeline::handle_assistant_draft_marker_dismissed(state, target)
        }
        AppAction::SendTextSubmitted {
            room_id,
            transaction_id,
            body,
        } => {
            let draft_revision = state.composer_drafts.room_revision(&room_id);
            timeline::handle_send_text_submitted(
                state,
                room_id,
                transaction_id,
                body,
                draft_revision,
            )
        }
        AppAction::SendTextSubmittedAtRevision {
            room_id,
            transaction_id,
            body,
            draft_revision,
        } => timeline::handle_send_text_submitted(
            state,
            room_id,
            transaction_id,
            body,
            draft_revision,
        ),
        AppAction::SendTextFinished {
            room_id,
            transaction_id,
        } => timeline::handle_send_text_finished(state, room_id, transaction_id),
        AppAction::SendTextFailed {
            room_id,
            transaction_id,
            message,
        } => timeline::handle_send_text_failed(state, room_id, transaction_id, message),
        AppAction::ComposerSubmissionAccepted {
            submission_id,
            room_id,
            transaction_id,
            body,
        } => {
            let draft_revision = state.composer_drafts.room_revision(&room_id);
            timeline::handle_composer_submission_accepted(
                state,
                submission_id,
                room_id,
                transaction_id,
                body,
                draft_revision,
            )
        }
        AppAction::ComposerSubmissionAcceptedAtRevision {
            submission_id,
            room_id,
            transaction_id,
            body,
            draft_revision,
        } => timeline::handle_composer_submission_accepted(
            state,
            submission_id,
            room_id,
            transaction_id,
            body,
            draft_revision,
        ),
        AppAction::ComposerSubmissionFinished {
            submission_id,
            room_id,
            transaction_id,
        } => timeline::handle_composer_submission_finished(
            state,
            submission_id,
            room_id,
            transaction_id,
        ),
        AppAction::ComposerSubmissionQueued {
            submission_id,
            transaction_id,
            target,
            draft_revision,
        } => {
            submission::handle_queued(state, submission_id, transaction_id, target, draft_revision)
        }
        AppAction::ComposerSubmissionSettled {
            submission_id,
            transaction_id,
            target,
            outcome,
        } => submission::handle_settled(state, submission_id, transaction_id, target, outcome),
        AppAction::ComposerReplyTargetSelected { room_id, event_id } => {
            timeline::handle_composer_reply_target_selected(state, room_id, event_id)
        }
        AppAction::ComposerReplyCancelled => timeline::handle_composer_reply_cancelled(state),
        AppAction::ThreadComposerReplyTargetSelected {
            room_id,
            root_event_id,
            event_id,
        } => thread::handle_thread_composer_reply_target_selected(
            state,
            room_id,
            root_event_id,
            event_id,
        ),
        AppAction::ThreadComposerReplyCancelled {
            room_id,
            root_event_id,
        } => thread::handle_thread_composer_reply_cancelled(state, room_id, root_event_id),
        AppAction::ThreadComposerDraftChanged {
            room_id,
            root_event_id,
            document,
        } => {
            let Ok(revision) = crate::ComposerDraftRevision::checked_successor(
                state
                    .composer_drafts
                    .thread_revision(&room_id, &root_event_id),
                crate::ComposerDraftRevision::ZERO,
            ) else {
                return Vec::new();
            };
            thread::handle_thread_composer_draft_changed(
                state,
                room_id,
                root_event_id,
                document,
                revision,
            )
        }
        AppAction::ThreadComposerDraftChangedAtRevision {
            room_id,
            root_event_id,
            document,
            revision,
        } => thread::handle_thread_composer_draft_changed(
            state,
            room_id,
            root_event_id,
            document,
            revision,
        ),
        AppAction::ThreadReplySubmitted {
            room_id,
            root_event_id,
            transaction_id,
            body: _,
        } => {
            let draft_revision = state
                .composer_drafts
                .thread_revision(&room_id, &root_event_id);
            thread::handle_thread_reply_submitted(
                state,
                room_id,
                root_event_id,
                transaction_id,
                draft_revision,
            )
        }
        AppAction::ThreadReplySubmittedAtRevision {
            room_id,
            root_event_id,
            transaction_id,
            body: _,
            draft_revision,
        } => thread::handle_thread_reply_submitted(
            state,
            room_id,
            root_event_id,
            transaction_id,
            draft_revision,
        ),
        AppAction::ThreadSubmissionAccepted {
            submission_id,
            room_id,
            root_event_id,
            transaction_id,
            body: _,
        } => {
            let draft_revision = state
                .composer_drafts
                .thread_revision(&room_id, &root_event_id);
            thread::handle_thread_submission_accepted(
                state,
                submission_id,
                room_id,
                root_event_id,
                transaction_id,
                draft_revision,
            )
        }
        AppAction::ThreadSubmissionAcceptedAtRevision {
            submission_id,
            room_id,
            root_event_id,
            transaction_id,
            body: _,
            draft_revision,
        } => thread::handle_thread_submission_accepted(
            state,
            submission_id,
            room_id,
            root_event_id,
            transaction_id,
            draft_revision,
        ),
        AppAction::ComposerDraftAccepted {
            target,
            submitted_revision,
            consumes_draft,
        } => timeline::handle_composer_draft_accepted(
            state,
            target,
            submitted_revision,
            consumes_draft,
        ),
        AppAction::ThreadReplyFinished {
            room_id,
            root_event_id,
            transaction_id,
        } => thread::handle_thread_reply_finished(state, room_id, root_event_id, transaction_id),
        AppAction::ThreadReplyFailed {
            room_id,
            root_event_id,
            transaction_id,
            message,
        } => thread::handle_thread_reply_failed(
            state,
            room_id,
            root_event_id,
            transaction_id,
            message,
        ),
        AppAction::OpenThread {
            room_id,
            root_event_id,
            intent,
        } => thread::handle_open_thread(state, room_id, root_event_id, intent),
        AppAction::ThreadSubscribed {
            room_id,
            root_event_id,
        } => thread::handle_thread_subscribed(state, room_id, root_event_id),
        AppAction::ThreadSubscriptionFailed {
            room_id,
            root_event_id,
            message,
            failure_kind,
        } => thread::handle_thread_subscription_failed(
            state,
            room_id,
            root_event_id,
            message,
            failure_kind,
        ),
        AppAction::ThreadActivityObserved {
            room_id,
            root_event_id,
        } => thread::handle_thread_activity_observed(state, room_id, root_event_id),
        AppAction::ThreadAttentionUpdated {
            room_id,
            root_event_id,
            notification_count,
            highlight_count,
            live_event_marker_count,
        } => thread::handle_thread_attention_updated(
            state,
            room_id,
            root_event_id,
            notification_count,
            highlight_count,
            live_event_marker_count,
        ),
        AppAction::CloseThread => thread::handle_close_thread(state),
        AppAction::OpenFocusedContext { room_id, event_id } => {
            thread::handle_open_focused_context(state, room_id, event_id)
        }
        AppAction::FocusedContextSubscribed { room_id, event_id } => {
            thread::handle_focused_context_subscribed(state, room_id, event_id)
        }
        AppAction::FocusedContextSubscriptionFailed {
            room_id,
            event_id,
            message,
            failure_kind: _,
        } => thread::handle_focused_context_subscription_failed(state, room_id, event_id, message),
        AppAction::CloseFocusedContext => thread::handle_close_focused_context(state),
        AppAction::SearchEdited { query, scope } => {
            search::handle_search_edited(state, query, scope)
        }
        AppAction::SearchSubmitted {
            request_id,
            connection_id,
            query,
            scope,
        } => search::handle_search_submitted(state, request_id, connection_id, query, scope),
        AppAction::SearchSucceeded {
            request_id,
            connection_id,
            query,
            scope,
            results,
        } => {
            search::handle_search_succeeded(state, request_id, connection_id, query, scope, results)
        }
        AppAction::SearchFailed {
            request_id,
            connection_id,
            query,
            scope,
            message,
        } => search::handle_search_failed(state, request_id, connection_id, query, scope, message),
        AppAction::SearchClosed => search::handle_search_closed(state),
        AppAction::SearchIndexRebuildRequested { request_id: _ } => {
            search::handle_search_index_rebuild_requested(state)
        }
        AppAction::HistoryCrawlStarted {
            request_id: _,
            room_id,
            timestamp_ms,
        } => search::handle_history_crawl_started(state, room_id, timestamp_ms),
        AppAction::HistoryCrawlProgress {
            room_id,
            processed,
            indexed,
            timestamp_ms,
        } => {
            search::handle_history_crawl_progress(state, room_id, processed, indexed, timestamp_ms)
        }
        AppAction::HistoryCrawlWaitingForLiveSearch {
            room_id,
            processed,
            timestamp_ms: _,
        } => search::handle_history_crawl_waiting_for_live_search(state, room_id, processed),
        AppAction::HistoryCrawlCompleted {
            room_id,
            indexed,
            timestamp_ms,
        } => search::handle_history_crawl_completed(state, room_id, indexed, timestamp_ms),
        AppAction::HistoryCrawlFailed {
            room_id,
            kind,
            timestamp_ms,
        } => search::handle_history_crawl_failed(state, room_id, kind, timestamp_ms),
        AppAction::HistoryCrawlStopped { room_id } => {
            search::handle_history_crawl_stopped(state, room_id)
        }
        AppAction::FilesViewOpened {
            request_id,
            scope,
            filter,
            sort,
        } => search::handle_files_view_opened(state, request_id, scope, filter, sort),
        AppAction::FilesViewClosed => search::handle_files_view_closed(state),
        AppAction::FilesViewQueryRequested {
            request_id,
            scope,
            filter,
            sort,
        } => search::handle_files_view_query_requested(state, request_id, scope, filter, sort),
        AppAction::FilesViewQuerySucceeded { request_id, items } => {
            search::handle_files_view_query_succeeded(state, request_id, items)
        }
        AppAction::FilesViewQueryFailed {
            request_id,
            message,
        } => search::handle_files_view_query_failed(state, request_id, message),
        AppAction::FilesViewSelectionChanged { event_id } => {
            search::handle_files_view_selection_changed(state, event_id)
        }
        AppAction::OpenThreadsList {
            request_id,
            room_id,
        } => thread::handle_open_threads_list(state, request_id, room_id),
        AppAction::ThreadsListOpened {
            request_id,
            room_id,
            items,
            end_reached,
        } => thread::handle_threads_list_opened(state, request_id, room_id, items, end_reached),
        AppAction::ThreadsListUpdated {
            request_id,
            room_id,
            items,
            is_paginating,
            end_reached,
        } => thread::handle_threads_list_updated(
            state,
            request_id,
            room_id,
            items,
            is_paginating,
            end_reached,
        ),
        AppAction::ThreadsListPaginationCompleted {
            request_id,
            room_id,
            items,
            end_reached,
        } => thread::handle_threads_list_pagination_completed(
            state,
            request_id,
            room_id,
            items,
            end_reached,
        ),
        AppAction::ThreadsListFailed {
            request_id,
            room_id,
            failure_kind,
        } => thread::handle_threads_list_failed(state, request_id, room_id, failure_kind),
        AppAction::PaginateThreadsList {
            request_id,
            room_id,
        } => thread::handle_paginate_threads_list(state, request_id, room_id),
        AppAction::CloseThreadsList => thread::handle_close_threads_list(state),
        AppAction::OpenScheduledSendsList { scope } => {
            scheduled_sends::handle_open_scheduled_sends_list(state, scope)
        }
        AppAction::CloseScheduledSendsList => {
            scheduled_sends::handle_close_scheduled_sends_list(state)
        }
        AppAction::ThreadRootProjectionObserved {
            room_id,
            root_event_id,
            activity_event_id,
            activity_timestamp_ms,
        } => thread::handle_thread_root_projection_observed(
            state,
            room_id,
            root_event_id,
            activity_event_id,
            activity_timestamp_ms,
        ),
        AppAction::ThreadRootProjectionReady {
            room_id,
            root_event_id,
            activity_event_id,
            activity_timestamp_ms,
        } => thread::handle_thread_root_projection_ready(
            state,
            room_id,
            root_event_id,
            activity_event_id,
            activity_timestamp_ms,
        ),
        AppAction::ThreadRootProjectionFailed {
            room_id,
            root_event_id,
            activity_event_id,
            activity_timestamp_ms,
            failure_kind,
        } => thread::handle_thread_root_projection_failed(
            state,
            room_id,
            root_event_id,
            activity_event_id,
            activity_timestamp_ms,
            failure_kind,
        ),
        AppAction::ThreadRootProjectionCleared {
            room_id,
            root_event_id,
        } => thread::handle_thread_root_projection_cleared(state, room_id, root_event_id),
        AppAction::ThreadRootProjectionsCleared { room_id } => {
            thread::handle_thread_root_projections_cleared(state, room_id)
        }
        AppAction::ClearError { code } => basic_operation::handle_clear_error(state, code),
        AppAction::BasicOperationRequested {
            request_id,
            request,
        } => basic_operation::handle_basic_operation_requested(state, request_id, request),
        AppAction::BasicOperationSucceeded { request_id } => {
            basic_operation::handle_basic_operation_succeeded(state, request_id)
        }
        AppAction::BasicOperationFailed {
            request_id,
            message,
        } => basic_operation::handle_basic_operation_failed(state, request_id, message),
        AppAction::RoomAddressAvailabilityRequested {
            request_id,
            full_alias,
        } => basic_operation::handle_room_address_availability_requested(
            state, request_id, full_alias,
        ),
        AppAction::RoomAddressAvailabilitySettled {
            request_id,
            full_alias,
            availability,
            suggestion,
        } => basic_operation::handle_room_address_availability_settled(
            state,
            request_id,
            full_alias,
            availability,
            suggestion,
        ),
        AppAction::RoomAddressAvailabilityCleared => {
            basic_operation::handle_room_address_availability_cleared(state)
        }
        AppAction::SpaceChildLinkSettled {
            request_id,
            space_id,
            child_room_id,
            outcome,
        } => basic_operation::handle_space_child_link_settled(
            state,
            request_id,
            space_id,
            child_room_id,
            outcome,
        ),
        AppAction::LiveRoomReceiptSummariesUpdated {
            room_id,
            scope,
            scoped_event_ids,
            receipts_by_event,
        } => live_signals::handle_live_room_receipt_summaries_updated(
            state,
            room_id,
            scope,
            scoped_event_ids,
            receipts_by_event,
        ),
        AppAction::LiveRoomProfilesObserved { room_id, profiles } => {
            live_signals::handle_live_room_profiles_observed(state, room_id, profiles)
        }
        AppAction::LiveRoomReceiptsWindowReconciled {
            room_id,
            scope,
            scoped_event_ids,
            receipts_by_event,
        } => live_signals::handle_live_room_receipts_window_reconciled(
            state,
            room_id,
            scope,
            scoped_event_ids,
            receipts_by_event,
        ),
        AppAction::FullyReadMarkerUpdated { room_id, event_id } => {
            live_signals::handle_fully_read_marker_updated(state, room_id, event_id)
        }
        AppAction::ConfirmedReadBoundarySettled { room_id, event_id } => {
            live_signals::handle_confirmed_read_boundary_settled(state, room_id, event_id)
        }
        AppAction::TypingUsersUpdated { room_id, user_ids } => {
            live_signals::handle_typing_users_updated(state, room_id, user_ids)
        }
        AppAction::PresenceUpdated { user_id, presence } => {
            live_signals::handle_presence_updated(state, user_id, presence)
        }
    }
}

pub(crate) fn is_session_ready(state: &AppState) -> bool {
    matches!(state.session, SessionState::Ready(_))
}

pub(crate) fn has_session_projection_context(state: &AppState) -> bool {
    matches!(
        state.session,
        SessionState::Ready(_) | SessionState::Locked(_) | SessionState::SwitchingAccount { .. }
    )
}

pub(crate) fn has_verification_gate_projection_context(state: &AppState) -> bool {
    matches!(
        state.session,
        SessionState::Provisional { .. }
            | SessionState::AwaitingVerification { .. }
            | SessionState::Verifying { .. }
            | SessionState::AwaitingBootstrapConfirmation { .. }
            | SessionState::Rejecting { .. }
    )
}

pub(crate) fn clear_login_failed_errors(state: &mut AppState) -> bool {
    let previous_len = state.errors.len();
    state.errors.retain(|error| error.code != "login_failed");
    state.errors.len() != previous_len
}

pub(crate) fn session_user_id(state: &AppState) -> Option<&str> {
    match &state.session {
        SessionState::Ready(info)
        | SessionState::Provisional { info, .. }
        | SessionState::AwaitingVerification { info, .. }
        | SessionState::Verifying { info, .. }
        | SessionState::AwaitingBootstrapConfirmation { info, .. }
        | SessionState::Rejecting { info, .. }
        | SessionState::Locked(info)
        | SessionState::CapabilityBlocked { info, .. }
        | SessionState::SwitchingAccount { info } => Some(info.user_id.as_str()),
        _ => None,
    }
}

pub(crate) fn current_session_info(state: &AppState) -> Option<crate::state::SessionInfo> {
    match &state.session {
        SessionState::Provisional { info, .. }
        | SessionState::AwaitingVerification { info, .. }
        | SessionState::Verifying { info, .. }
        | SessionState::AwaitingBootstrapConfirmation { info, .. }
        | SessionState::Rejecting { info, .. }
        | SessionState::Ready(info)
        | SessionState::Locked(info) => Some(info.clone()),
        SessionState::CapabilityBlocked { info, .. } => Some(info.clone()),
        SessionState::SignedOut
        | SessionState::Restoring
        | SessionState::SwitchingAccount { .. }
        | SessionState::Authenticating { .. }
        | SessionState::LoggingOut => None,
    }
}

/// Withdraws a local scheduled-send save failure (#1159).
///
/// The notice belongs to the account session that produced it, so every path
/// that retires or replaces that session must withdraw it. Returns the effect to
/// emit only when a notice was actually removed, so callers never emit a
/// redundant `ErrorChanged`.
pub(crate) fn withdraw_scheduled_send_persistence_failure(
    state: &mut AppState,
) -> Option<AppEffect> {
    let previous_len = state.errors.len();
    state
        .errors
        .retain(|error| error.code != timeline::SCHEDULED_SEND_PERSISTENCE_FAILED);
    (state.errors.len() != previous_len).then_some(AppEffect::EmitUiEvent(UiEvent::ErrorChanged))
}

pub(crate) fn clear_session_views(state: &mut AppState) -> Vec<AppEffect> {
    let previous_room_id = state.timeline.room_id.clone();
    let had_invite_workflow = state.invite_workflow != InviteWorkflowState::default();
    let had_focused_context = state.focused_context != FocusedContextState::Closed;
    let had_thread = state.thread != ThreadPaneState::Closed
        || state.thread_attention != ThreadAttentionState::Closed;
    let had_search = state.search != SearchState::Closed;
    let had_e2ee_trust = state.e2ee_trust != E2eeTrustState::default();
    let had_e2ee_key_management =
        state.e2ee_trust.key_management != E2eeKeyManagementState::default();
    let had_account_management = state.account_management != AccountManagementState::Idle;
    let had_account_management_capabilities =
        state.account_management_capabilities != AccountManagementCapabilities::default();
    let had_account_notifications =
        state.account_notifications != crate::state::AccountNotificationsState::default();
    let had_saved_messages = state.saved_messages != crate::state::SavedMessagesState::default();
    let had_image_packs = state.image_packs != crate::state::ImagePacksState::default();
    let had_contact_security =
        state.contact_security != crate::state::ContactSecurityState::default();
    let had_sender_device_advisories =
        state.sender_device_advisories != crate::state::SenderDeviceAdvisoriesState::default();
    let had_soft_logout_reauth = state.soft_logout_reauth != SoftLogoutReauthState::Idle;
    let had_qr_login = state.qr_login != QrLoginState::Idle;
    let had_live_signals = state.live_signals != Default::default();
    let had_profile = state.profile != Default::default();
    let had_room_interactions = !state.room_interactions.is_empty();
    let had_directory = state.directory != DirectoryState::default();
    let had_activity = !matches!(state.activity, ActivityState::Closed { .. });
    let had_room_management = state.room_management != Default::default();
    let had_mention_candidates = state.mention_candidates != Default::default();
    let had_local_encryption = state.local_encryption != LocalEncryptionState::Unknown;
    let had_native_attention = state.native_attention != Default::default();
    let had_files_view = state.files_view != FilesViewState::Closed;
    let had_history_export = state.history_export != Default::default();
    let had_threads_list = state.threads_list != ThreadsListState::Closed;
    let had_link_preview_settings = !state.link_preview_settings.room_overrides.is_empty();
    let had_room_preferences = !state.room_preferences.rooms.is_empty();
    let had_room_notification_settings = !state.room_notification_settings.is_empty();
    let had_search_crawler = state.search_crawler != Default::default();
    let had_space_members = state.space_members != Default::default();

    // #1159: the notice belongs to the session being retired.
    let scheduled_send_persistence_effect = withdraw_scheduled_send_persistence_failure(state);
    state.navigation = NavigationState::default();
    state.link_preview_settings = Default::default();
    state.room_preferences = Default::default();
    // #1364: the activity cache describes the session being retired, so it must
    // not leak into the next account's projection.
    state.room_activity = Default::default();
    state.spaces.clear();
    state.space_order_echoes.clear();
    state.rooms.clear();
    state.room_access.clear();
    state.room_access_observed.clear();
    state.invites.clear();
    state.room_list = Default::default();
    state.room_interactions.clear();
    state.composer_drafts.reset();
    state.scheduled_sends = Default::default();
    state.upload_staging = Default::default();
    state.media_gallery = Default::default();
    state.directory = DirectoryState::default();
    state.activity = ActivityState::default();
    state.room_management = Default::default();
    state.mention_candidates = Default::default();
    state.profile = Default::default();
    state.timeline = Default::default();
    state.thread = ThreadPaneState::Closed;
    state.thread_attention = ThreadAttentionState::Closed;
    // #1238: the per-root thread-cache values feed room badges, so they must not
    // survive the session that observed them.
    state.thread_unread.clear();
    state.locally_read_activity.clear();
    state.focused_context = FocusedContextState::Closed;
    state.search_request_connection_id = None;
    state.search = SearchState::Closed;
    state.search_crawler = Default::default();
    state.files_view = FilesViewState::Closed;
    state.history_export = Default::default();
    state.threads_list = ThreadsListState::Closed;
    state.e2ee_trust = E2eeTrustState::default();
    state.account_management_url = None;
    state.account_management = AccountManagementState::Idle;
    state.account_management_capabilities = AccountManagementCapabilities::default();
    state.account_notifications = Default::default();
    state.saved_messages = Default::default();
    state.image_packs = Default::default();
    state.contact_security = Default::default();
    state.sender_device_advisories = Default::default();
    state.soft_logout_reauth = SoftLogoutReauthState::Idle;
    state.qr_login = QrLoginState::Idle;
    state.live_signals = Default::default();
    state.local_encryption = LocalEncryptionState::Unknown;
    state.native_attention = Default::default();
    state.invite_workflow = Default::default();
    state.space_members = Default::default();
    // #1410: the offer and the joins it waits for belong to the retired
    // session; the children generation itself keeps counting.
    let had_suggested_offer = space_children::clear_session_suggestions(&mut state.space_children);
    state.basic_operation = Default::default();
    state.space_child_links = Default::default();
    state.room_address_availability = Default::default();
    state.room_notification_settings.clear();
    state.room_notification_awaiting_echo.clear();

    let mut effects = vec![AppEffect::EmitUiEvent(UiEvent::RoomListChanged)];
    if had_invite_workflow {
        effects.push(AppEffect::EmitUiEvent(UiEvent::InviteWorkflowChanged));
    }
    if let Some(room_id) = previous_room_id {
        effects.push(AppEffect::EmitUiEvent(UiEvent::TimelineChanged { room_id }));
    }
    if had_thread {
        effects.push(AppEffect::EmitUiEvent(UiEvent::ThreadChanged));
    }
    if had_focused_context {
        effects.push(AppEffect::EmitUiEvent(UiEvent::FocusedContextChanged));
    }
    if had_search {
        effects.push(AppEffect::EmitUiEvent(UiEvent::SearchChanged));
    }
    if had_search_crawler {
        effects.push(AppEffect::EmitUiEvent(UiEvent::SearchCrawlerChanged));
    }
    if had_e2ee_trust {
        effects.push(AppEffect::EmitUiEvent(UiEvent::E2eeTrustChanged));
    }
    if had_e2ee_key_management {
        effects.push(AppEffect::EmitUiEvent(UiEvent::E2eeKeyManagementChanged));
    }
    if had_account_management {
        effects.push(AppEffect::EmitUiEvent(UiEvent::AccountManagementChanged));
    }
    if had_account_management_capabilities {
        effects.push(AppEffect::EmitUiEvent(
            UiEvent::AccountManagementCapabilitiesChanged,
        ));
    }
    if had_account_notifications {
        effects.push(AppEffect::EmitUiEvent(UiEvent::AccountNotificationsChanged));
    }
    if had_saved_messages {
        effects.push(AppEffect::EmitUiEvent(UiEvent::SavedMessagesChanged));
    }
    if had_image_packs {
        effects.push(AppEffect::EmitUiEvent(UiEvent::ImagePacksChanged));
    }
    if had_contact_security {
        effects.push(AppEffect::EmitUiEvent(UiEvent::ContactSecurityChanged));
    }
    if had_sender_device_advisories {
        effects.push(AppEffect::EmitUiEvent(
            UiEvent::SenderDeviceAdvisoriesChanged,
        ));
    }
    if had_soft_logout_reauth {
        effects.push(AppEffect::EmitUiEvent(UiEvent::SoftLogoutReauthChanged));
    }
    if had_qr_login {
        effects.push(AppEffect::EmitUiEvent(UiEvent::QrLoginChanged));
    }
    if had_live_signals {
        effects.push(AppEffect::EmitUiEvent(UiEvent::LiveSignalsChanged));
    }
    if had_profile {
        effects.push(AppEffect::EmitUiEvent(UiEvent::ProfileChanged(
            Default::default(),
        )));
    }
    if had_room_interactions {
        effects.push(AppEffect::EmitUiEvent(UiEvent::RoomInteractionsChanged));
    }
    if had_directory {
        effects.push(AppEffect::EmitUiEvent(UiEvent::DirectoryChanged));
    }
    if had_activity {
        effects.push(AppEffect::EmitUiEvent(UiEvent::ActivityChanged));
    }
    if had_room_management {
        effects.push(AppEffect::EmitUiEvent(UiEvent::RoomManagementChanged));
    }
    if had_mention_candidates {
        effects.push(AppEffect::EmitUiEvent(UiEvent::MentionCandidatesChanged));
    }
    if had_local_encryption {
        effects.push(AppEffect::EmitUiEvent(UiEvent::LocalEncryptionChanged));
    }
    if had_native_attention {
        effects.push(AppEffect::EmitUiEvent(UiEvent::NativeAttentionChanged));
    }
    if had_files_view {
        effects.push(AppEffect::EmitUiEvent(UiEvent::FilesViewChanged));
    }
    if had_history_export {
        effects.push(AppEffect::EmitUiEvent(UiEvent::HistoryExportChanged));
    }
    if had_threads_list {
        effects.push(AppEffect::EmitUiEvent(UiEvent::ThreadsListChanged));
    }
    if had_link_preview_settings || had_room_preferences {
        effects.push(AppEffect::EmitUiEvent(UiEvent::LinkPreviewSettingsChanged));
    }
    if had_room_notification_settings {
        effects.push(AppEffect::EmitUiEvent(
            UiEvent::RoomNotificationSettingsChanged,
        ));
    }
    if had_space_members {
        effects.push(AppEffect::EmitUiEvent(UiEvent::SpaceMembersChanged));
    }
    if had_suggested_offer {
        effects.push(AppEffect::EmitUiEvent(UiEvent::SpaceChildrenChanged));
    }
    if let Some(effect) = scheduled_send_persistence_effect {
        effects.push(effect);
    }
    effects
}

pub(crate) fn refresh_open_room_settings_member_display_projection(
    state: &mut AppState,
    own_user_id: Option<&str>,
) -> bool {
    let Some(settings) = state.room_management.settings.as_mut() else {
        return false;
    };
    crate::state::refresh_room_settings_member_display_projection(
        settings,
        &state.profile,
        own_user_id,
    )
}

pub(crate) fn refresh_open_room_summary_display_projection(
    state: &mut AppState,
    own_user_id: Option<&str>,
) -> bool {
    crate::state::refresh_room_summary_display_projection_shared(
        &mut state.rooms,
        &state.profile,
        own_user_id,
    )
}

pub(crate) fn refresh_native_attention_candidate_display_projection(state: &mut AppState) -> bool {
    let Some(candidate) = state.native_attention.summary.candidate.as_ref() else {
        return false;
    };
    // #1818: the room comes from the serialized handle first, so a relabel of the
    // published candidate also works after a restore, when the payload that names the
    // room is gone. The payload is the fallback for a summary written before the handle.
    let Some(candidate_room_id) = state
        .native_attention
        .summary
        .alert_room
        .and_then(|handle| {
            state
                .rooms
                .iter()
                .find(|room| crate::state::native_attention_room_handle(&room.room_id) == handle)
        })
        .map(|room| room.room_id.as_str())
        .or_else(|| {
            state
                .native_attention
                .notification
                .as_ref()
                .map(|notification| notification.target.room_id.as_str())
        })
    else {
        return false;
    };
    let Some(display_label) = state
        .rooms
        .iter()
        .find(|room| room.room_id.as_str() == candidate_room_id && room.tags.low_priority.is_none())
        .and_then(|room| {
            crate::state::room_attention_summary(
                room.display_label.clone(),
                room.is_dm,
                room.notification_count,
                room.highlight_count,
                room.unread_count,
            )
        })
        .filter(|summary| {
            summary.kind == candidate.kind
                && summary.unread_count == candidate.unread_count
                && summary.highlight_count == candidate.highlight_count
        })
        .map(|summary| summary.room_display_name)
    else {
        return false;
    };
    if candidate.room_display_name == display_label {
        return false;
    }
    let locale = crate::resolve_catalog_locale(&state.settings.values.locale);
    let Some(candidate) = state.native_attention.summary.candidate.as_mut() else {
        return false;
    };
    let candidate_kind = candidate.kind;
    candidate.room_display_name = display_label.clone();
    if let Some(notification) = state.native_attention.notification.as_mut() {
        notification.refresh_title_for_candidate(&display_label, candidate_kind, locale);
    }
    true
}

pub(crate) fn profile_changed_effects(
    user_ids: Vec<String>,
    room_management_changed: bool,
    room_list_changed: bool,
    native_attention_changed: bool,
    live_signals_changed: bool,
    space_members_changed: bool,
) -> Vec<AppEffect> {
    let mut effects = vec![AppEffect::EmitUiEvent(UiEvent::ProfileChanged(
        crate::ProfileDisplayChange { user_ids },
    ))];
    if room_list_changed {
        effects.push(AppEffect::EmitUiEvent(UiEvent::RoomListChanged));
    }
    if room_management_changed {
        effects.push(AppEffect::EmitUiEvent(UiEvent::RoomManagementChanged));
    }
    if native_attention_changed {
        effects.push(AppEffect::EmitUiEvent(UiEvent::NativeAttentionChanged));
    }
    if live_signals_changed {
        effects.push(AppEffect::EmitUiEvent(UiEvent::LiveSignalsChanged));
    }
    if space_members_changed {
        effects.push(AppEffect::EmitUiEvent(UiEvent::SpaceMembersChanged));
    }
    effects
}

pub(crate) fn room_exists(state: &AppState, room_id: &str) -> bool {
    state.rooms.iter().any(|room| room.room_id == room_id)
}

pub(crate) fn retain_navigation_room_memory(state: &mut AppState, authoritative: bool) {
    // #445: a provisional or incomplete Sliding Sync projection is not evidence
    // that a remembered conversation is gone. Pruning on one erased a valid
    // selection during the window before the authoritative projection landed,
    // so only an authoritative projection may invalidate memory here.
    if !authoritative {
        return;
    }

    let known_space_ids = state
        .spaces
        .iter()
        .map(|space| space.space_id.clone())
        .collect::<BTreeSet<_>>();

    let retained_legacy = state
        .navigation
        .last_room_by_space_id
        .iter()
        .filter(|(space_id, room_id)| room_belongs_to_space(state, room_id, space_id))
        .map(|(space_id, room_id)| (space_id.clone(), room_id.clone()))
        .collect::<BTreeMap<_, _>>();

    let retained_selections = state
        .navigation
        .last_selection_by_space_id
        .iter()
        .filter(|(space_id, _)| known_space_ids.contains(space_id.as_str()))
        .map(|(space_id, selection)| {
            // A Space the user still has keeps its surface memory even when the
            // remembered conversation itself became inaccessible.
            let room_id = selection
                .room_id
                .as_deref()
                .filter(|room_id| room_belongs_to_space(state, room_id, space_id))
                .map(str::to_owned);
            (
                space_id.clone(),
                SpaceNavigationSelection {
                    surface: selection.surface,
                    room_id,
                },
            )
        })
        .collect::<BTreeMap<_, _>>();

    state.navigation.last_room_by_space_id = retained_legacy;
    state.navigation.last_selection_by_space_id = retained_selections;
}

pub(crate) fn active_room_left_selected_space(state: &AppState, active_room_id: &str) -> bool {
    let Some(active_space_id) = state.navigation.active_space_id.as_deref() else {
        return false;
    };
    let Some(active_room) = state
        .rooms
        .iter()
        .find(|room| room.room_id == active_room_id)
    else {
        return false;
    };
    if active_room.is_dm {
        return false;
    }

    state
        .spaces
        .iter()
        .find(|space| space.space_id == active_space_id)
        .is_some_and(|space| {
            !space
                .child_room_ids
                .iter()
                .any(|room_id| room_id == active_room_id)
        })
}

pub(crate) fn retarget_active_room_for_selected_space(
    state: &mut AppState,
    effects: &mut Vec<AppEffect>,
    previous_room_id: String,
) {
    let next_room_id = first_room_id_in_active_space(state);
    let had_thread = state.thread != ThreadPaneState::Closed
        || state.thread_attention != ThreadAttentionState::Closed;

    match next_room_id {
        Some(room_id) => {
            select_active_room_after_room_list_update(state, effects, room_id);
        }
        None => {
            state.navigation.active_room_id = None;
            state.thread = ThreadPaneState::Closed;
            state.thread_attention = ThreadAttentionState::Closed;
            state.timeline = Default::default();
            // #1160: the active room left the selected Space and no replacement
            // room exists, so an automatic room clear is retiring the room
            // context. Close the scoped scheduled-sends panel like the
            // room-disappeared path in room.rs rather than keeping its
            // body-bearing items open.
            state.scheduled_sends_list = ScheduledSendsListState::Closed;
            effects.push(AppEffect::EmitUiEvent(UiEvent::TimelineChanged {
                room_id: previous_room_id,
            }));

            if had_thread {
                effects.push(AppEffect::EmitUiEvent(UiEvent::ThreadChanged));
            }
        }
    }
}

pub(crate) fn select_active_room_after_room_list_update(
    state: &mut AppState,
    effects: &mut Vec<AppEffect>,
    room_id: String,
) {
    let had_thread = state.thread != ThreadPaneState::Closed
        || state.thread_attention != ThreadAttentionState::Closed;

    state.navigation.active_room_id = Some(room_id.clone());
    state.timeline = TimelinePaneState {
        room_id: Some(room_id.clone()),
        is_subscribed: false,
        is_paginating_backwards: false,
        composer: state.composer_drafts.composer_for_room(&room_id),
        submission_registry: state.timeline.submission_registry.clone(),
        scheduled_send_capability: state.scheduled_sends.capability.clone(),
        scheduled_sends: state.scheduled_sends.items_for_room(&room_id),
        staged_uploads: state.upload_staging.items_for_room(&room_id),
        media_gallery: state.media_gallery.items_for_room(&room_id),
        media_gallery_pagination: state.media_gallery.pagination_for_room(&room_id),
        display_media: Default::default(),
        media_downloads: Default::default(),
        reply_quote_thumbnails: Default::default(),
        continuity: Default::default(),
    };
    state.thread = ThreadPaneState::Closed;
    state.thread_attention = ThreadAttentionState::Closed;
    effects.push(AppEffect::SubscribeTimeline {
        room_id: room_id.clone(),
    });
    effects.push(AppEffect::EmitUiEvent(UiEvent::TimelineChanged { room_id }));

    if had_thread {
        effects.push(AppEffect::EmitUiEvent(UiEvent::ThreadChanged));
    }
}

pub(crate) fn select_active_room_for_navigation(
    state: &mut AppState,
    effects: &mut Vec<AppEffect>,
    room_id: String,
) {
    let had_thread = state.thread != ThreadPaneState::Closed
        || state.thread_attention != ThreadAttentionState::Closed;
    let had_threads_list = state.threads_list != ThreadsListState::Closed;

    state.navigation.active_room_id = Some(room_id.clone());
    state.timeline = TimelinePaneState {
        room_id: Some(room_id.clone()),
        is_subscribed: false,
        is_paginating_backwards: false,
        composer: state.composer_drafts.composer_for_room(&room_id),
        submission_registry: state.timeline.submission_registry.clone(),
        scheduled_send_capability: state.scheduled_sends.capability.clone(),
        scheduled_sends: state.scheduled_sends.items_for_room(&room_id),
        staged_uploads: state.upload_staging.items_for_room(&room_id),
        media_gallery: state.media_gallery.items_for_room(&room_id),
        media_gallery_pagination: state.media_gallery.pagination_for_room(&room_id),
        display_media: Default::default(),
        media_downloads: Default::default(),
        reply_quote_thumbnails: Default::default(),
        continuity: Default::default(),
    };
    state.thread = ThreadPaneState::Closed;
    state.thread_attention = ThreadAttentionState::Closed;
    state.threads_list = ThreadsListState::Closed;
    state.focused_context = FocusedContextState::Closed;
    // #161: switching rooms resets the main pane to the live timeline.
    state.navigation.main_timeline_anchor = None;
    state.navigation.event_navigation = crate::state::EventNavigationState::Idle;
    effects.push(AppEffect::SubscribeTimeline {
        room_id: room_id.clone(),
    });
    effects.push(AppEffect::EmitUiEvent(UiEvent::TimelineChanged { room_id }));

    if had_thread {
        effects.push(AppEffect::EmitUiEvent(UiEvent::ThreadChanged));
    }
    if had_threads_list {
        effects.push(AppEffect::EmitUiEvent(UiEvent::ThreadsListChanged));
    }
}

pub(crate) fn clear_active_room_for_navigation(
    state: &mut AppState,
    effects: &mut Vec<AppEffect>,
    previous_room_id: String,
) {
    let had_thread = state.thread != ThreadPaneState::Closed
        || state.thread_attention != ThreadAttentionState::Closed;
    let had_threads_list = state.threads_list != ThreadsListState::Closed;

    state.navigation.active_room_id = None;
    state.timeline = Default::default();
    state.thread = ThreadPaneState::Closed;
    state.thread_attention = ThreadAttentionState::Closed;
    state.threads_list = ThreadsListState::Closed;
    state.focused_context = FocusedContextState::Closed;
    // #161: clearing the active room resets the main pane to the live timeline.
    state.navigation.main_timeline_anchor = None;
    state.navigation.event_navigation = crate::state::EventNavigationState::Idle;
    // #1366: a revealed sidebar section exists only for the conversation that
    // revealed it; with no open conversation there is nothing to keep open.
    state.navigation.revealed_sidebar_section = None;
    effects.push(AppEffect::EmitUiEvent(UiEvent::TimelineChanged {
        room_id: previous_room_id,
    }));

    if had_thread {
        effects.push(AppEffect::EmitUiEvent(UiEvent::ThreadChanged));
    }
    if had_threads_list {
        effects.push(AppEffect::EmitUiEvent(UiEvent::ThreadsListChanged));
    }
}

pub(crate) fn refresh_timeline_scheduled_sends(state: &mut AppState) {
    state.timeline.scheduled_send_capability = state.scheduled_sends.capability.clone();
    state.timeline.scheduled_sends = state
        .timeline
        .room_id
        .as_deref()
        .map(|room_id| state.scheduled_sends.items_for_room(room_id))
        .unwrap_or_default();
}

pub(crate) fn refresh_timeline_upload_staging(state: &mut AppState) {
    state.timeline.staged_uploads = state
        .timeline
        .room_id
        .as_deref()
        .map(|room_id| state.upload_staging.items_for_room(room_id))
        .unwrap_or_default();
}

pub(crate) fn refresh_timeline_media_gallery(state: &mut AppState) {
    state.timeline.media_gallery = state
        .timeline
        .room_id
        .as_deref()
        .map(|room_id| state.media_gallery.items_for_room(room_id))
        .unwrap_or_default();
    state.timeline.media_gallery_pagination = state
        .timeline
        .room_id
        .as_deref()
        .map(|room_id| state.media_gallery.pagination_for_room(room_id))
        .unwrap_or_default();
}

pub(crate) fn preferred_room_id_in_active_space(state: &AppState) -> Option<String> {
    let active_space_id = state.navigation.active_space_id.as_deref()?;
    preferred_room_id_in_space(state, active_space_id)
}

pub(crate) fn first_default_room_id(state: &AppState) -> Option<String> {
    state
        .rooms
        .iter()
        .find(|room| !room.is_dm)
        .or_else(|| state.rooms.first())
        .map(|room| room.room_id.clone())
}

pub(crate) fn remember_active_room_for_current_space(state: &mut AppState) {
    let Some(space_id) = state.navigation.active_space_id.clone() else {
        return;
    };
    let Some(room_id) = state.navigation.active_room_id.clone() else {
        return;
    };
    if !room_belongs_to_space(state, &room_id, &space_id) {
        return;
    }
    let is_dm = state
        .rooms
        .iter()
        .any(|room| room.room_id == room_id && room.is_dm);
    let surface = if is_dm {
        SpaceConversationSurface::Dms
    } else {
        SpaceConversationSurface::Rooms
    };
    state.navigation.last_selection_by_space_id.insert(
        space_id.clone(),
        SpaceNavigationSelection {
            surface,
            room_id: Some(room_id.clone()),
        },
    );
    if !is_dm {
        // Keep the legacy map non-DM-only so an older build reading the same
        // persisted `navigation.v1` payload behaves exactly as it did before.
        state
            .navigation
            .last_room_by_space_id
            .insert(space_id, room_id);
    }
}

/// The remembered selection for a Space, validated against what that Space can
/// currently show, with a deterministic fallback (#445).
pub(crate) fn preferred_selection_in_space(
    state: &AppState,
    space_id: &str,
) -> SpaceNavigationSelection {
    if let Some(selection) = state.navigation.last_selection_by_space_id.get(space_id) {
        if let Some(room_id) = selection.room_id.as_deref()
            && room_belongs_to_space(state, room_id, space_id)
        {
            return selection.clone();
        }
        if selection.surface == SpaceConversationSurface::Dms {
            // The remembered DM is no longer visible here, but the surface is
            // still valid memory: fall back inside that surface rather than
            // silently switching the user back to Rooms.
            return SpaceNavigationSelection {
                surface: SpaceConversationSurface::Dms,
                room_id: first_dm_room_id_in_space(state, space_id),
            };
        }
    }
    if let Some(room_id) = state
        .navigation
        .last_room_by_space_id
        .get(space_id)
        .filter(|room_id| room_belongs_to_space(state, room_id, space_id))
    {
        // Migration path: a payload persisted before `last_selection_by_space_id`
        // existed only ever recorded non-DM rooms.
        return SpaceNavigationSelection {
            surface: SpaceConversationSurface::Rooms,
            room_id: Some(room_id.clone()),
        };
    }
    SpaceNavigationSelection {
        surface: SpaceConversationSurface::Rooms,
        room_id: first_room_id_in_space(state, space_id),
    }
}

fn preferred_room_id_in_space(state: &AppState, space_id: &str) -> Option<String> {
    preferred_selection_in_space(state, space_id).room_id
}

fn first_dm_room_id_in_space(state: &AppState, space_id: &str) -> Option<String> {
    state
        .rooms
        .iter()
        .find(|room| {
            room.is_dm
                && room
                    .dm_space_ids
                    .iter()
                    .any(|candidate| candidate == space_id)
        })
        .map(|room| room.room_id.clone())
}

fn first_room_id_in_active_space(state: &AppState) -> Option<String> {
    let active_space_id = state.navigation.active_space_id.as_deref()?;
    first_room_id_in_space(state, active_space_id)
}

fn first_room_id_in_space(state: &AppState, space_id: &str) -> Option<String> {
    let active_space = state
        .spaces
        .iter()
        .find(|space| space.space_id == space_id)?;

    active_space
        .child_room_ids
        .iter()
        .find_map(|child_room_id| {
            state
                .rooms
                .iter()
                .find(|room| room.room_id == *child_room_id && !room.is_dm)
                .map(|room| room.room_id.clone())
        })
}

fn room_belongs_to_space(state: &AppState, room_id: &str, space_id: &str) -> bool {
    let Some(room) = state.rooms.iter().find(|room| room.room_id == room_id) else {
        return false;
    };
    if room.is_dm {
        // #445: a DM is not a Matrix child room of a Space, but every Space has
        // a DMs surface showing a Space-filtered DM list, so for navigation
        // memory a DM belongs to the Spaces whose DM projection shows it.
        // Returning `false` unconditionally here is why a DM selection could
        // never be remembered or restored.
        return room
            .dm_space_ids
            .iter()
            .any(|candidate| candidate == space_id);
    }

    state
        .spaces
        .iter()
        .find(|space| space.space_id == space_id)
        .is_some_and(|space| {
            space
                .child_room_ids
                .iter()
                .any(|child_room_id| child_room_id == room_id)
        })
}

#[cfg(test)]
mod tests;
