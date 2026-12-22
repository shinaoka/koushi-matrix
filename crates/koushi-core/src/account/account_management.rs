//! `account_management` ownership for AccountActor.

use koushi_state::{AccountManagementOperation, AppAction, AuthFailureKind};

use koushi_protocol::failure::CoreFailure;
use koushi_protocol::ids::RequestId;

use super::actor::AccountActor;

pub(super) struct PendingUiaOperation {
    operation: AccountManagementOperation,
    new_password: Option<koushi_state::AuthSecret>,
    erase_data: bool,
    /// #2304: validated sign-out targets, kept only in the actor.
    device_ids: Vec<String>,
    uiaa_session: Option<String>,
}

impl AccountActor {
    pub(super) async fn start_active_session_account_management_discovery(
        &mut self,
        session: std::sync::Arc<koushi_sdk::MatrixClientSession>,
    ) {
        self.stop_active_session_account_management_discovery()
            .await;
        self.account_management_discovery_generation =
            self.account_management_discovery_generation.wrapping_add(1);
        let generation = self.account_management_discovery_generation;
        let info = session.info.clone();
        let tx = self.self_tx.clone();
        #[cfg(test)]
        let override_result = self
            .account_management_discovery_override
            .lock()
            .expect("account-management discovery override lock")
            .take();
        self.account_management_discovery_task = Some(crate::executor::spawn(async move {
            #[cfg(test)]
            let destination = match override_result {
                Some(result) => match result.await {
                    Ok(Some(url)) => koushi_sdk::AccountManagementDestination::Present(url),
                    Ok(None) => koushi_sdk::AccountManagementDestination::Absent,
                    Err(_) => koushi_sdk::AccountManagementDestination::Unresolved,
                },
                None => {
                    koushi_sdk::resolve_active_session_account_management_destination(&session)
                        .await
                }
            };
            #[cfg(not(test))]
            let destination =
                koushi_sdk::resolve_active_session_account_management_destination(&session).await;
            let _ = tx
                .send(
                    super::actor::AccountMessage::ActiveSessionAccountManagementUrlResolved {
                        generation,
                        info,
                        destination,
                    },
                )
                .await;
        }));
    }

    pub(super) async fn stop_active_session_account_management_discovery(&mut self) {
        self.other_sessions_sign_out_auth = None;
        self.account_management_discovery_generation =
            self.account_management_discovery_generation.wrapping_add(1);
        if let Some(task) = self.account_management_discovery_task.take() {
            task.abort();
            let _ = task.await;
        }
    }

    pub(super) async fn handle_active_session_account_management_url_resolved(
        &mut self,
        generation: u64,
        info: koushi_state::SessionInfo,
        destination: koushi_sdk::AccountManagementDestination,
    ) {
        if generation != self.account_management_discovery_generation
            || !self.session_promoted
            || !matches!(self.session.as_deref(), Some(session) if session.info == info)
        {
            return;
        }
        if let Some(task) = self.account_management_discovery_task.take() {
            let _ = task.await;
        }
        let auth = (destination == koushi_sdk::AccountManagementDestination::Absent)
            .then(|| {
                self.session
                    .as_deref()
                    .and_then(koushi_sdk::other_sessions_sign_out_auth)
            })
            .flatten();
        self.other_sessions_sign_out_auth = auth;
        self.send_actions(vec![
            AppAction::ActiveSessionAccountManagementUrlResolved {
                info: info.clone(),
                url: destination
                    .into_url()
                    .map(koushi_state::AccountManagementUrl::from_validated),
            },
            AppAction::OtherSessionsSignOutAvailabilityResolved { info, auth },
        ])
        .await;
    }

    /// #2304 / #2307: sign out other sessions of an eligible Matrix account
    /// whose server offers no account-management destination. Targets must
    /// come from the last settled own-session inventory and never include this
    /// session. Sessions created without a password (SSO / token) first send a
    /// bare `/delete_devices`; #2634: only when the server answers with a
    /// password-only challenge can a resubmitted password answer it.
    pub(super) async fn handle_sign_out_other_sessions(
        &mut self,
        request_id: RequestId,
        device_ids: Vec<String>,
        password: Option<koushi_state::AuthSecret>,
    ) {
        let operation = AccountManagementOperation::SignOutOtherSessions;
        if self.account_management_start_is_blocked() {
            drop(password);
            self.reject_account_management_start_while_uia_pending(request_id, operation)
                .await;
            return;
        }
        let Some(session) = self.session.clone() else {
            self.project_account_management_failure(
                request_id,
                operation,
                AuthFailureKind::Sdk,
                CoreFailure::SessionRequired,
            )
            .await;
            return;
        };
        let Some((auth_capability, device_ids)) =
            self.validated_sign_out_targets(&session, device_ids)
        else {
            self.project_account_management_failure(
                request_id,
                operation,
                AuthFailureKind::Unsupported,
                CoreFailure::AccountOperationFailed {
                    kind: AuthFailureKind::Unsupported,
                },
            )
            .await;
            return;
        };

        let mut result = koushi_sdk::sign_out_devices(&session, &device_ids, None, None).await;
        // As deactivation: the dialog collects the password up front, so one
        // password-only challenge is answered with it. Any other flow, or a
        // second challenge, ends the attempt instead of looping.
        if let (
            Err(koushi_sdk::DeviceSignOutError::UiaaChallenge {
                session: uiaa_session,
                password_stage,
            }),
            Some(password),
        ) = (&result, password)
        {
            if !password_stage {
                self.project_account_management_failure(
                    request_id,
                    operation,
                    AuthFailureKind::Unsupported,
                    CoreFailure::AccountOperationFailed {
                        kind: AuthFailureKind::Unsupported,
                    },
                )
                .await;
                return;
            }
            let auth = koushi_state::IdentityResetAuthRequest::UiaaPassword { password };
            result = koushi_sdk::sign_out_devices(
                &session,
                &device_ids,
                Some(&auth),
                uiaa_session.as_deref(),
            )
            .await;
            drop(auth);
            if matches!(
                result,
                Err(koushi_sdk::DeviceSignOutError::UiaaChallenge { .. })
            ) {
                self.project_account_management_failure(
                    request_id,
                    operation,
                    AuthFailureKind::Forbidden,
                    CoreFailure::AccountOperationFailed {
                        kind: AuthFailureKind::Forbidden,
                    },
                )
                .await;
                return;
            }
        }
        match result {
            Ok(()) => {
                self.finish_other_sessions_sign_out(request_id.sequence)
                    .await
            }
            Err(koushi_sdk::DeviceSignOutError::UiaaChallenge {
                session: uiaa_session,
                password_stage,
            }) => {
                // No pending UIA entry without a password capability: the
                // dialog asks for the password and submits a new command.
                let refusal = if !password_stage {
                    Some(AuthFailureKind::Unsupported)
                } else if auth_capability != koushi_state::OtherSessionsSignOutAuth::Password {
                    Some(AuthFailureKind::Forbidden)
                } else {
                    None
                };
                if let Some(kind) = refusal {
                    self.project_account_management_failure(
                        request_id,
                        operation,
                        kind,
                        CoreFailure::AccountOperationFailed { kind },
                    )
                    .await;
                    return;
                }
                let flow_id = request_id.sequence;
                self.pending_uia_operations.insert(
                    flow_id,
                    PendingUiaOperation {
                        operation,
                        new_password: None,
                        erase_data: false,
                        device_ids,
                        uiaa_session,
                    },
                );
                self.send_actions(vec![AppAction::AccountManagementUiaRequired {
                    request_id: request_id.sequence,
                    flow_id,
                    operation,
                }])
                .await;
            }
            Err(error) => {
                let kind = device_sign_out_failure_kind(&error);
                self.project_account_management_failure(
                    request_id,
                    operation,
                    kind,
                    CoreFailure::AccountOperationFailed { kind },
                )
                .await;
            }
        }
    }

    /// The session's settled sign-out auth capability and deduplicated
    /// targets, or `None` when the request must be refused before any server
    /// call: sign-out unavailable for this session, an empty list, the current
    /// session, or an ID outside the last inventory.
    fn validated_sign_out_targets(
        &self,
        session: &koushi_sdk::MatrixClientSession,
        device_ids: Vec<String>,
    ) -> Option<(koushi_state::OtherSessionsSignOutAuth, Vec<String>)> {
        let auth_capability = self.other_sessions_sign_out_auth?;
        if device_ids.is_empty() {
            return None;
        }
        let inventory = self.own_session_check.other_device_ids.as_ref()?;
        let targets: std::collections::BTreeSet<String> = device_ids.into_iter().collect();
        let current = session.info.device_id.as_str();
        if targets
            .iter()
            .any(|id| id == current || !inventory.contains(id))
        {
            return None;
        }
        Some((auth_capability, targets.into_iter().collect()))
    }

    async fn finish_other_sessions_sign_out(&mut self, flow_id: u64) {
        self.pending_uia_operations.remove(&flow_id);
        self.send_actions(vec![AppAction::AccountManagementSucceeded {
            request_id: flow_id,
            operation: AccountManagementOperation::SignOutOtherSessions,
        }])
        .await;
        // The list and alert change only through a fresh server inventory.
        self.request_own_session_check_now();
    }

    pub(super) async fn handle_load_account_management_capabilities(
        &mut self,
        request_id: RequestId,
    ) {
        let session = match &self.session {
            Some(session) => session.clone(),
            None => {
                self.send_actions(vec![AppAction::AccountManagementCapabilitiesLoadFailed])
                    .await;
                self.emit_failure(request_id, CoreFailure::SessionRequired);
                return;
            }
        };

        let capabilities = koushi_sdk::account_management_capabilities(&session).await;
        self.send_actions(vec![AppAction::AccountManagementCapabilitiesLoaded {
            change_password: capabilities.change_password,
            deactivate_account: capabilities.deactivate_account,
        }])
        .await;
    }

    pub(super) async fn handle_change_password(
        &mut self,
        request_id: RequestId,
        new_password: koushi_state::AuthSecret,
    ) {
        let operation = AccountManagementOperation::ChangePassword;
        if self.account_management_start_is_blocked() {
            drop(new_password);
            self.reject_account_management_start_while_uia_pending(request_id, operation)
                .await;
            return;
        }
        let session = match &self.session {
            Some(session) => session.clone(),
            None => {
                self.project_account_management_failure(
                    request_id,
                    operation,
                    AuthFailureKind::Sdk,
                    CoreFailure::SessionRequired,
                )
                .await;
                return;
            }
        };

        let result = koushi_sdk::change_password(&session, &new_password, None, None).await;
        match result {
            Ok(()) => {
                self.send_actions(vec![AppAction::AccountManagementSucceeded {
                    request_id: request_id.sequence,
                    operation,
                }])
                .await;
            }
            Err(koushi_sdk::AccountManagementError::UiaaChallenge { session }) => {
                let flow_id = request_id.sequence;
                self.pending_uia_operations.insert(
                    flow_id,
                    PendingUiaOperation {
                        operation,
                        new_password: Some(new_password),
                        erase_data: false,
                        device_ids: Vec::new(),
                        uiaa_session: session,
                    },
                );
                self.send_actions(vec![AppAction::AccountManagementUiaRequired {
                    request_id: request_id.sequence,
                    flow_id,
                    operation,
                }])
                .await;
            }
            Err(koushi_sdk::AccountManagementError::Sdk(_)) => {
                drop(new_password);
                self.project_account_management_failure(
                    request_id,
                    operation,
                    AuthFailureKind::Sdk,
                    CoreFailure::AccountOperationFailed {
                        kind: AuthFailureKind::Sdk,
                    },
                )
                .await;
            }
        }
    }

    pub(super) async fn handle_deactivate_account(
        &mut self,
        request_id: RequestId,
        erase_data: bool,
        password: Option<koushi_state::AuthSecret>,
    ) {
        let operation = AccountManagementOperation::DeactivateAccount;
        if self.account_management_start_is_blocked() {
            drop(password);
            self.reject_account_management_start_while_uia_pending(request_id, operation)
                .await;
            return;
        }
        let session = match &self.session {
            Some(session) => session.clone(),
            None => {
                self.project_account_management_failure(
                    request_id,
                    operation,
                    AuthFailureKind::Sdk,
                    CoreFailure::SessionRequired,
                )
                .await;
                return;
            }
        };

        let mut result = koushi_sdk::deactivate_account(&session, erase_data, None, None).await;
        // Element X parity: the dialog collects the password up front, so a
        // first UIA challenge is answered once with it. A second challenge
        // means the password was rejected; report it instead of looping.
        if let (
            Err(koushi_sdk::AccountManagementError::UiaaChallenge {
                session: uiaa_session,
            }),
            Some(password),
        ) = (&result, password)
        {
            let auth = koushi_state::IdentityResetAuthRequest::UiaaPassword { password };
            result = koushi_sdk::deactivate_account(
                &session,
                erase_data,
                Some(&auth),
                uiaa_session.as_deref(),
            )
            .await;
            drop(auth);
            // Like Element X, only the password stage is answered. A second
            // challenge (rejected password, or an extra stage the dialog
            // cannot complete) ends the attempt as Forbidden.
            if matches!(
                result,
                Err(koushi_sdk::AccountManagementError::UiaaChallenge { .. })
            ) {
                self.project_account_management_failure(
                    request_id,
                    operation,
                    AuthFailureKind::Forbidden,
                    CoreFailure::AccountOperationFailed {
                        kind: AuthFailureKind::Forbidden,
                    },
                )
                .await;
                return;
            }
        }
        match result {
            Ok(()) => {
                self.pending_uia_operations.remove(&request_id.sequence);
                self.send_actions(vec![AppAction::AccountManagementSucceeded {
                    request_id: request_id.sequence,
                    operation,
                }])
                .await;
                // Deactivation ends the account on the server. Perform local
                // sign-out cleanup without sending a second /logout request.
                self.perform_logout(request_id, false, false).await;
            }
            Err(koushi_sdk::AccountManagementError::UiaaChallenge { session }) => {
                let flow_id = request_id.sequence;
                self.pending_uia_operations.insert(
                    flow_id,
                    PendingUiaOperation {
                        operation,
                        new_password: None,
                        erase_data,
                        device_ids: Vec::new(),
                        uiaa_session: session,
                    },
                );
                self.send_actions(vec![AppAction::AccountManagementUiaRequired {
                    request_id: request_id.sequence,
                    flow_id,
                    operation,
                }])
                .await;
            }
            Err(koushi_sdk::AccountManagementError::Sdk(_)) => {
                self.project_account_management_failure(
                    request_id,
                    operation,
                    AuthFailureKind::Sdk,
                    CoreFailure::AccountOperationFailed {
                        kind: AuthFailureKind::Sdk,
                    },
                )
                .await;
            }
        }
    }

    pub(super) async fn handle_submit_account_management_uia(
        &mut self,
        request_id: RequestId,
        flow_id: u64,
        auth: koushi_state::IdentityResetAuthRequest,
    ) {
        let Some(mut pending) = self.pending_uia_operations.remove(&flow_id) else {
            self.emit_failure(
                request_id,
                CoreFailure::AccountOperationFailed {
                    kind: AuthFailureKind::Sdk,
                },
            );
            return;
        };
        let operation = pending.operation;
        let session = match &self.session {
            Some(session) => session.clone(),
            None => {
                self.project_account_management_failure(
                    RequestId {
                        connection_id: request_id.connection_id,
                        sequence: flow_id,
                    },
                    operation,
                    AuthFailureKind::Sdk,
                    CoreFailure::SessionRequired,
                )
                .await;
                return;
            }
        };

        let result = match operation {
            AccountManagementOperation::SignOutOtherSessions => {
                self.submit_other_sessions_sign_out_uia(request_id, flow_id, pending, auth)
                    .await;
                return;
            }
            AccountManagementOperation::ChangePassword => {
                let Some(new_password) = pending.new_password.as_ref() else {
                    self.project_account_management_failure(
                        RequestId {
                            connection_id: request_id.connection_id,
                            sequence: flow_id,
                        },
                        operation,
                        AuthFailureKind::Sdk,
                        CoreFailure::AccountOperationFailed {
                            kind: AuthFailureKind::Sdk,
                        },
                    )
                    .await;
                    return;
                };
                koushi_sdk::change_password(
                    &session,
                    new_password,
                    Some(&auth),
                    pending.uiaa_session.as_deref(),
                )
                .await
            }
            AccountManagementOperation::DeactivateAccount => {
                koushi_sdk::deactivate_account(
                    &session,
                    pending.erase_data,
                    Some(&auth),
                    pending.uiaa_session.as_deref(),
                )
                .await
            }
        };
        drop(auth);
        match result {
            Ok(()) => {
                let was_deactivation = operation == AccountManagementOperation::DeactivateAccount;
                self.send_actions(vec![AppAction::AccountManagementSucceeded {
                    request_id: flow_id,
                    operation,
                }])
                .await;
                if was_deactivation {
                    self.perform_logout(
                        RequestId {
                            connection_id: request_id.connection_id,
                            sequence: flow_id,
                        },
                        false,
                        false,
                    )
                    .await;
                }
            }
            Err(koushi_sdk::AccountManagementError::UiaaChallenge { session }) => {
                pending.uiaa_session = session;
                self.pending_uia_operations.insert(flow_id, pending);
                self.emit_failure(
                    request_id,
                    CoreFailure::AccountOperationFailed {
                        kind: AuthFailureKind::Forbidden,
                    },
                );
            }
            Err(koushi_sdk::AccountManagementError::Sdk(_)) => {
                self.project_account_management_failure(
                    RequestId {
                        connection_id: request_id.connection_id,
                        sequence: flow_id,
                    },
                    operation,
                    AuthFailureKind::Sdk,
                    CoreFailure::AccountOperationFailed {
                        kind: AuthFailureKind::Sdk,
                    },
                )
                .await;
            }
        }
    }

    async fn submit_other_sessions_sign_out_uia(
        &mut self,
        request_id: RequestId,
        flow_id: u64,
        mut pending: PendingUiaOperation,
        auth: koushi_state::IdentityResetAuthRequest,
    ) {
        let operation = pending.operation;
        let flow_request_id = RequestId {
            connection_id: request_id.connection_id,
            sequence: flow_id,
        };
        let Some(session) = self.session.clone() else {
            self.project_account_management_failure(
                flow_request_id,
                operation,
                AuthFailureKind::Sdk,
                CoreFailure::SessionRequired,
            )
            .await;
            return;
        };
        // Availability may have been lost (trust demotion, rediscovery)
        // while the challenge was pending.
        if self.other_sessions_sign_out_auth
            != Some(koushi_state::OtherSessionsSignOutAuth::Password)
        {
            drop(auth);
            self.project_account_management_failure(
                flow_request_id,
                operation,
                AuthFailureKind::Unsupported,
                CoreFailure::AccountOperationFailed {
                    kind: AuthFailureKind::Unsupported,
                },
            )
            .await;
            return;
        }
        let result = koushi_sdk::sign_out_devices(
            &session,
            &pending.device_ids,
            Some(&auth),
            pending.uiaa_session.as_deref(),
        )
        .await;
        drop(auth);
        match result {
            Ok(()) => self.finish_other_sessions_sign_out(flow_id).await,
            Err(koushi_sdk::DeviceSignOutError::UiaaChallenge { session, .. }) => {
                pending.uiaa_session = session;
                self.pending_uia_operations.insert(flow_id, pending);
                self.emit_failure(
                    request_id,
                    CoreFailure::AccountOperationFailed {
                        kind: AuthFailureKind::Forbidden,
                    },
                );
            }
            Err(error) => {
                let kind = device_sign_out_failure_kind(&error);
                self.project_account_management_failure(
                    flow_request_id,
                    operation,
                    kind,
                    CoreFailure::AccountOperationFailed { kind },
                )
                .await;
            }
        }
    }

    async fn project_account_management_failure(
        &self,
        request_id: RequestId,
        operation: AccountManagementOperation,
        kind: AuthFailureKind,
        failure: CoreFailure,
    ) {
        self.send_actions(vec![AppAction::AccountManagementFailed {
            request_id: request_id.sequence,
            operation,
            kind,
        }])
        .await;
        self.emit_failure(request_id, failure);
    }

    /// The actor holds at most one pending account-management UIA
    /// continuation; a second start must not begin another server operation
    /// (#2480).
    fn account_management_start_is_blocked(&self) -> bool {
        !self.pending_uia_operations.is_empty()
    }

    async fn reject_account_management_start_while_uia_pending(
        &mut self,
        request_id: RequestId,
        operation: AccountManagementOperation,
    ) {
        self.project_account_management_failure(
            request_id,
            operation,
            AuthFailureKind::Unsupported,
            CoreFailure::AccountOperationFailed {
                kind: AuthFailureKind::Unsupported,
            },
        )
        .await;
    }
}

fn device_sign_out_failure_kind(error: &koushi_sdk::DeviceSignOutError) -> AuthFailureKind {
    match error {
        koushi_sdk::DeviceSignOutError::UiaaChallenge { .. } => AuthFailureKind::Forbidden,
        koushi_sdk::DeviceSignOutError::RateLimited => AuthFailureKind::RateLimited,
        koushi_sdk::DeviceSignOutError::Network => AuthFailureKind::Network,
        koushi_sdk::DeviceSignOutError::Sdk => AuthFailureKind::Sdk,
    }
}

#[cfg(test)]
mod tests;
