use koushi_state::{
    AccountManagementCapabilities, AccountManagementOperation, AccountManagementState, AppAction,
    AppState, AuthFailureKind, CapabilityState, OtherSessionsSignOutCapability, SessionInfo,
    SessionState, reduce,
};

fn ready_session() -> SessionState {
    SessionState::Ready(SessionInfo {
        homeserver: "https://example.invalid".to_owned(),
        user_id: "@user:example.invalid".to_owned(),
        device_id: "DEVICE".to_owned(),
        authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
    })
}

#[test]
fn default_capabilities_are_unknown() {
    let state = AppState::default();

    assert_eq!(
        state.account_management_capabilities,
        AccountManagementCapabilities {
            change_password: CapabilityState::Unknown,
            deactivate_account: CapabilityState::Unknown,
            sign_out_other_sessions: OtherSessionsSignOutCapability::Unknown,
        }
    );
}

#[test]
fn capabilities_load_marks_change_password_enabled() {
    let mut state = AppState::default();

    let effects = reduce(
        &mut state,
        AppAction::AccountManagementCapabilitiesLoaded {
            change_password: true,
            deactivate_account: true,
        },
    );

    assert_eq!(
        state.account_management_capabilities.change_password,
        CapabilityState::Enabled
    );
    assert!(effects.iter().any(|e| matches!(
        e,
        koushi_state::AppEffect::EmitUiEvent(
            koushi_state::UiEvent::AccountManagementCapabilitiesChanged
        )
    )));
}

#[test]
fn capabilities_load_marks_change_password_disabled() {
    let mut state = AppState::default();

    reduce(
        &mut state,
        AppAction::AccountManagementCapabilitiesLoaded {
            change_password: false,
            deactivate_account: true,
        },
    );

    assert_eq!(
        state.account_management_capabilities.change_password,
        CapabilityState::Disabled
    );
}

#[test]
fn capabilities_load_projects_deactivation_independently() {
    let mut state = AppState::default();

    reduce(
        &mut state,
        AppAction::AccountManagementCapabilitiesLoaded {
            change_password: true,
            deactivate_account: false,
        },
    );

    assert_eq!(
        state.account_management_capabilities,
        AccountManagementCapabilities {
            change_password: CapabilityState::Enabled,
            deactivate_account: CapabilityState::Disabled,
            sign_out_other_sessions: OtherSessionsSignOutCapability::Unknown,
        }
    );
}

#[test]
fn capabilities_load_failure_resets_to_unknown() {
    let mut state = AppState::default();
    state.account_management_capabilities.change_password = CapabilityState::Enabled;

    reduce(
        &mut state,
        AppAction::AccountManagementCapabilitiesLoadFailed,
    );

    assert_eq!(
        state.account_management_capabilities.change_password,
        CapabilityState::Unknown
    );
}

#[test]
fn password_change_request_enters_working_state() {
    let mut state = AppState {
        session: ready_session(),
        ..Default::default()
    };

    let effects = reduce(
        &mut state,
        AppAction::AccountManagementRequested {
            request_id: 1,
            operation: AccountManagementOperation::ChangePassword,
        },
    );

    assert_eq!(
        state.account_management,
        AccountManagementState::Working {
            request_id: 1,
            operation: AccountManagementOperation::ChangePassword,
        }
    );
    assert!(effects.iter().any(|e| matches!(
        e,
        koushi_state::AppEffect::EmitUiEvent(koushi_state::UiEvent::AccountManagementChanged)
    )));
}

#[test]
fn deactivation_request_enters_working_state() {
    let mut state = AppState {
        session: ready_session(),
        ..Default::default()
    };

    reduce(
        &mut state,
        AppAction::AccountManagementRequested {
            request_id: 2,
            operation: AccountManagementOperation::DeactivateAccount,
        },
    );

    assert_eq!(
        state.account_management,
        AccountManagementState::Working {
            request_id: 2,
            operation: AccountManagementOperation::DeactivateAccount,
        }
    );
}

#[test]
fn uia_challenge_transitions_to_awaiting_uia() {
    let mut state = AppState {
        session: ready_session(),
        account_management: AccountManagementState::Working {
            request_id: 3,
            operation: AccountManagementOperation::ChangePassword,
        },
        ..Default::default()
    };

    reduce(
        &mut state,
        AppAction::AccountManagementUiaRequired {
            request_id: 3,
            flow_id: 30,
            operation: AccountManagementOperation::ChangePassword,
        },
    );

    assert_eq!(
        state.account_management,
        AccountManagementState::AwaitingUia {
            request_id: 3,
            flow_id: 30,
            operation: AccountManagementOperation::ChangePassword,
        }
    );
}

#[test]
fn password_change_success_settles_state() {
    let mut state = AppState {
        session: ready_session(),
        account_management: AccountManagementState::Working {
            request_id: 4,
            operation: AccountManagementOperation::ChangePassword,
        },
        ..Default::default()
    };

    reduce(
        &mut state,
        AppAction::AccountManagementSucceeded {
            request_id: 4,
            operation: AccountManagementOperation::ChangePassword,
        },
    );

    assert_eq!(
        state.account_management,
        AccountManagementState::Succeeded {
            request_id: 4,
            operation: AccountManagementOperation::ChangePassword,
        }
    );
}

#[test]
fn password_change_failure_settles_state() {
    let mut state = AppState {
        session: ready_session(),
        account_management: AccountManagementState::Working {
            request_id: 5,
            operation: AccountManagementOperation::ChangePassword,
        },
        ..Default::default()
    };

    reduce(
        &mut state,
        AppAction::AccountManagementFailed {
            request_id: 5,
            operation: AccountManagementOperation::ChangePassword,
            kind: AuthFailureKind::Sdk,
        },
    );

    assert!(matches!(
        state.account_management,
        AccountManagementState::Failed {
            request_id: 5,
            operation: AccountManagementOperation::ChangePassword,
            kind: AuthFailureKind::Sdk,
        }
    ));
}

#[test]
fn a_request_while_working_is_rejected_without_effects_or_state_change() {
    let mut state = AppState {
        session: ready_session(),
        account_management: AccountManagementState::Working {
            request_id: 10,
            operation: AccountManagementOperation::ChangePassword,
        },
        ..Default::default()
    };
    let before = state.clone();

    for (request_id, operation) in [
        (11, AccountManagementOperation::ChangePassword),
        (12, AccountManagementOperation::DeactivateAccount),
        (13, AccountManagementOperation::SignOutOtherSessions),
    ] {
        let effects = reduce(
            &mut state,
            AppAction::AccountManagementRequested {
                request_id,
                operation,
            },
        );
        assert!(effects.is_empty());
        assert_eq!(state, before);
    }
}

#[test]
fn a_request_while_awaiting_uia_is_rejected_without_effects_or_state_change() {
    let mut state = AppState {
        session: ready_session(),
        account_management: AccountManagementState::AwaitingUia {
            request_id: 20,
            flow_id: 200,
            operation: AccountManagementOperation::ChangePassword,
        },
        ..Default::default()
    };
    let before = state.clone();

    for (request_id, operation) in [
        (21, AccountManagementOperation::ChangePassword),
        (22, AccountManagementOperation::DeactivateAccount),
        (23, AccountManagementOperation::SignOutOtherSessions),
    ] {
        let effects = reduce(
            &mut state,
            AppAction::AccountManagementRequested {
                request_id,
                operation,
            },
        );
        assert!(effects.is_empty());
        assert_eq!(state, before);
    }
}

#[test]
fn auth_submission_is_rejected_unless_it_matches_the_pending_uia_flow() {
    let awaiting = AppState {
        session: ready_session(),
        account_management: AccountManagementState::AwaitingUia {
            request_id: 30,
            flow_id: 300,
            operation: AccountManagementOperation::ChangePassword,
        },
        ..Default::default()
    };
    for (request_id, flow_id) in [(30, 301), (31, 300), (301, 300)] {
        let mut state = awaiting.clone();
        let before = state.clone();
        let effects = reduce(
            &mut state,
            AppAction::AccountManagementAuthSubmitted {
                request_id,
                flow_id,
            },
        );
        assert!(effects.is_empty());
        assert_eq!(state, before);
    }

    let mut working = AppState {
        session: ready_session(),
        account_management: AccountManagementState::Working {
            request_id: 30,
            operation: AccountManagementOperation::ChangePassword,
        },
        ..Default::default()
    };
    let before = working.clone();
    let effects = reduce(
        &mut working,
        AppAction::AccountManagementAuthSubmitted {
            request_id: 30,
            flow_id: 300,
        },
    );
    assert!(effects.is_empty());
    assert_eq!(working, before);
}

#[test]
fn logout_clears_capabilities() {
    let mut state = AppState {
        session: ready_session(),
        ..Default::default()
    };
    state.account_management_capabilities.change_password = CapabilityState::Enabled;

    reduce(&mut state, AppAction::LogoutRequested);

    assert_eq!(
        state.account_management_capabilities.change_password,
        CapabilityState::Unknown
    );
}
