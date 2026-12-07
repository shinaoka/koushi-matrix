use crate::{
    effect::{AppEffect, UiEvent},
    state::{
        AccountManagementCapabilities, AccountManagementState, AppState, AuthFailureKind,
        CapabilityState,
    },
};

use super::is_session_ready;

pub(crate) fn handle_account_management_requested(
    state: &mut AppState,
    request_id: u64,
    operation: crate::state::AccountManagementOperation,
) -> Vec<AppEffect> {
    if !is_session_ready(state)
        || matches!(
            state.account_management,
            AccountManagementState::Working { .. } | AccountManagementState::AwaitingUia { .. }
        )
    {
        return Vec::new();
    }
    state.account_management = AccountManagementState::Working {
        request_id,
        operation,
    };
    vec![AppEffect::EmitUiEvent(UiEvent::AccountManagementChanged)]
}

pub(crate) fn handle_account_management_uia_required(
    state: &mut AppState,
    request_id: u64,
    flow_id: u64,
    operation: crate::state::AccountManagementOperation,
) -> Vec<AppEffect> {
    if !matches!(
        state.account_management,
        AccountManagementState::Working {
            request_id: active,
            operation: active_operation,
        } if active == request_id && active_operation == operation
    ) {
        return Vec::new();
    }
    state.account_management = AccountManagementState::AwaitingUia {
        request_id,
        flow_id,
        operation,
    };
    vec![AppEffect::EmitUiEvent(UiEvent::AccountManagementChanged)]
}

pub(crate) fn handle_account_management_succeeded(
    state: &mut AppState,
    request_id: u64,
    operation: crate::state::AccountManagementOperation,
) -> Vec<AppEffect> {
    if !account_management_matches(&state.account_management, request_id, operation) {
        return Vec::new();
    }
    state.account_management = AccountManagementState::Succeeded {
        request_id,
        operation,
    };
    vec![AppEffect::EmitUiEvent(UiEvent::AccountManagementChanged)]
}

pub(crate) fn handle_account_management_failed(
    state: &mut AppState,
    request_id: u64,
    operation: crate::state::AccountManagementOperation,
    kind: AuthFailureKind,
) -> Vec<AppEffect> {
    if !account_management_matches(&state.account_management, request_id, operation) {
        return Vec::new();
    }
    state.account_management = AccountManagementState::Failed {
        request_id,
        operation,
        kind,
    };
    vec![AppEffect::EmitUiEvent(UiEvent::AccountManagementChanged)]
}

pub(crate) fn handle_account_management_auth_submitted(
    state: &mut AppState,
    request_id: u64,
    flow_id: u64,
) -> Vec<AppEffect> {
    let operation = match &state.account_management {
        AccountManagementState::AwaitingUia {
            request_id: active_request_id,
            flow_id: active_flow_id,
            operation,
        } if *active_request_id == request_id && *active_flow_id == flow_id => *operation,
        _ => return Vec::new(),
    };
    state.account_management = AccountManagementState::Working {
        request_id,
        operation,
    };
    vec![AppEffect::EmitUiEvent(UiEvent::AccountManagementChanged)]
}

pub(crate) fn handle_account_management_capabilities_load_requested(
    state: &mut AppState,
) -> Vec<AppEffect> {
    reset_loaded_account_management_capabilities(state);
    vec![AppEffect::EmitUiEvent(
        UiEvent::AccountManagementCapabilitiesChanged,
    )]
}

pub(crate) fn handle_account_management_capabilities_loaded(
    state: &mut AppState,
    change_password: bool,
    deactivate_account: bool,
) -> Vec<AppEffect> {
    let capability = |enabled| {
        if enabled {
            CapabilityState::Enabled
        } else {
            CapabilityState::Disabled
        }
    };
    state.account_management_capabilities.change_password = capability(change_password);
    state.account_management_capabilities.deactivate_account = capability(deactivate_account);
    vec![AppEffect::EmitUiEvent(
        UiEvent::AccountManagementCapabilitiesChanged,
    )]
}

pub(crate) fn handle_account_management_capabilities_load_failed(
    state: &mut AppState,
) -> Vec<AppEffect> {
    reset_loaded_account_management_capabilities(state);
    vec![AppEffect::EmitUiEvent(
        UiEvent::AccountManagementCapabilitiesChanged,
    )]
}

pub(crate) fn handle_other_sessions_sign_out_availability_resolved(
    state: &mut AppState,
    info: crate::state::SessionInfo,
    auth: Option<crate::state::OtherSessionsSignOutAuth>,
) -> Vec<AppEffect> {
    let capability = match auth {
        Some(auth) => crate::state::OtherSessionsSignOutCapability::Enabled { auth },
        None => crate::state::OtherSessionsSignOutCapability::Disabled,
    };
    if !matches!(&state.session, crate::state::SessionState::Ready(active) if active == &info)
        || state
            .account_management_capabilities
            .sign_out_other_sessions
            == capability
    {
        return Vec::new();
    }
    state
        .account_management_capabilities
        .sign_out_other_sessions = capability;
    vec![AppEffect::EmitUiEvent(
        UiEvent::AccountManagementCapabilitiesChanged,
    )]
}

// --- Private helpers ---

/// #2304: `sign_out_other_sessions` is resolved with the active session's
/// account-management destination, not by the capability load, so a reload
/// keeps it.
fn reset_loaded_account_management_capabilities(state: &mut AppState) {
    state.account_management_capabilities = AccountManagementCapabilities {
        sign_out_other_sessions: state
            .account_management_capabilities
            .sign_out_other_sessions,
        ..AccountManagementCapabilities::default()
    };
}

fn account_management_matches(
    state: &AccountManagementState,
    request_id: u64,
    operation: crate::state::AccountManagementOperation,
) -> bool {
    matches!(
        state,
        AccountManagementState::Working {
            request_id: active,
            operation: active_operation,
        }
        | AccountManagementState::AwaitingUia {
            request_id: active,
            operation: active_operation,
            ..
        } if *active == request_id && *active_operation == operation
    )
}
