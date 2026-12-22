use std::sync::Arc;
use std::time::Duration;

use koushi_state::{AppAction, AuthFailureKind, VerificationCancelReason};
use tokio::sync::oneshot;

use super::{
    SecureBackupInspectionAdmission, apply_secure_backup_connectivity_edge,
    backup_state_change_requires_gate_check, backup_state_change_requires_inspection,
    classify_e2ee_trust_auth_failure, classify_e2ee_trust_error, classify_recovery_error,
    project_bootstrap_cross_signing_result, project_enable_key_backup_result,
    project_reset_identity_auth_required, project_reset_identity_completed,
    project_restore_key_backup_result, recovery_result_is_current,
    secure_backup_inspection_admission, secure_backup_inspection_completion_action,
    secure_backup_inspection_deadline_failure, secure_backup_inspection_settled_event,
    secure_backup_monitor_wakeup_is_current, secure_backup_retry_delay,
};
use crate::account::actor::{AccountActorHandle, AccountMessage};
use crate::account::test_support::{
    KeyQueryControl, acknowledge_next_verified_projection,
    consume_initial_unknown_trust_projection, inspect_secure_backup_owners,
    inspect_session_runtime, inspect_sync_owners, login_gated_actor, promoted_actor_with_control,
    shutdown_and_ack, spawn_actor_with_dirs, test_request_id,
};
use crate::account::verification::incoming_verification_request_id;
use koushi_protocol::command::AccountCommand;

use crate::executor;
use koushi_protocol::event::CoreEvent;

use koushi_protocol::failure::CoreFailure;
use koushi_protocol::ids::{AccountKey, RequestId, RuntimeConnectionId};

use tempfile::tempdir;

/// Verified-promoted actor with a short connectivity-wait deadline so the
/// deadline expiry is observable in real time without long sleeps.
async fn verified_actor_with_short_deadline(
    wait: Duration,
) -> (
    AccountActorHandle,
    tokio::sync::mpsc::Receiver<Vec<AppAction>>,
) {
    let (handle, mut action_rx) = login_gated_actor().await;
    handle
        .send(AccountMessage::ConfigureSecureBackupDeferWait { wait })
        .await;
    consume_initial_unknown_trust_projection(&mut action_rx).await;
    assert!(
        handle
            .send(AccountMessage::CurrentDeviceTrustChanged {
                generation: 2,
                trust: koushi_state::CurrentDeviceTrustState::Verified,
            })
            .await
    );
    acknowledge_next_verified_projection(&handle, &mut action_rx).await;
    (handle, action_rx)
}

async fn recv_gate_action_matching(
    handle: &AccountActorHandle,
    action_rx: &mut tokio::sync::mpsc::Receiver<Vec<AppAction>>,
    pred: fn(&koushi_state::SecureBackupGateState) -> bool,
) -> koushi_state::SecureBackupGateState {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let remaining = deadline
            .checked_duration_since(tokio::time::Instant::now())
            .expect("gate action timeout");
        let actions = tokio::time::timeout(remaining, action_rx.recv())
            .await
            .expect("gate action deadline")
            .expect("account action channel");
        crate::account::test_support::route_sliding_sync_effects(handle, &actions).await;
        for action in actions {
            if let AppAction::SecureBackupGateChanged(gate) = &action
                && pred(gate)
            {
                return gate.clone();
            }
        }
    }
}

async fn assert_no_gate_action_within(
    action_rx: &mut tokio::sync::mpsc::Receiver<Vec<AppAction>>,
    window: Duration,
) {
    let quiet = tokio::time::timeout(window, async {
        loop {
            let actions = action_rx.recv().await.expect("account action channel");
            if let Some(gate) = actions.iter().find_map(|action| match action {
                AppAction::SecureBackupGateChanged(gate) => Some(gate),
                _ => None,
            }) {
                panic!("unexpected SecureBackupGateChanged: {gate:?}");
            }
        }
    })
    .await;
    assert!(quiet.is_err(), "no SecureBackupGateChanged expected");
}

fn ready_secure_backup_inspection() -> koushi_sdk::MatrixSecureBackupInspection {
    koushi_sdk::MatrixSecureBackupInspection {
        server: koushi_sdk::MatrixSecureBackupServerState::Present,
        local: koushi_sdk::MatrixSecureBackupLocalState::Enabled,
        recovery: koushi_sdk::MatrixSecureBackupRecoveryState::Enabled,
        upload: koushi_sdk::MatrixSecureBackupUploadState::Settled,
        trust: koushi_sdk::MatrixSecureBackupTrustState::Trusted,
        recovery_key_delivery_pending: false,
        local_cross_signing_complete: true,
    }
}

#[test]
fn secure_backup_completion_rejects_stale_or_unpromoted_sessions() {
    for (current_generation, promoted, completed_generation) in [(5, true, 4), (5, false, 5)] {
        assert!(
            secure_backup_inspection_completion_action(
                current_generation,
                promoted,
                false,
                completed_generation,
                Ok(ready_secure_backup_inspection()),
            )
            .is_none()
        );
    }

    assert!(matches!(
        secure_backup_inspection_completion_action(
            5,
            true,
            false,
            5,
            Ok(ready_secure_backup_inspection()),
        ),
        Some(AppAction::SecureBackupGateChanged(
            koushi_state::SecureBackupGateState::Ready
        ))
    ));
    assert!(matches!(
        secure_backup_inspection_completion_action(
            5,
            true,
            true,
            5,
            Err(secure_backup_inspection_deadline_failure()),
        ),
        Some(AppAction::SecureBackupGateChanged(
            koushi_state::SecureBackupGateState::DegradedRetrying {
                failure: koushi_state::SecureBackupGateFailureKind::Timeout,
                ..
            }
        ))
    ));
    assert!(matches!(
        secure_backup_inspection_completion_action(
            5,
            true,
            false,
            5,
            Err(secure_backup_inspection_deadline_failure()),
        ),
        Some(AppAction::SecureBackupGateChanged(
            koushi_state::SecureBackupGateState::BlockedFailed {
                failure: koushi_state::SecureBackupGateFailureKind::Timeout,
                ..
            }
        ))
    ));
}

#[test]
fn inconclusive_backup_probe_does_not_revoke_existing_send_admission() {
    let mut inspection = ready_secure_backup_inspection();
    inspection.server = koushi_sdk::MatrixSecureBackupServerState::Unknown;
    inspection.trust = koushi_sdk::MatrixSecureBackupTrustState::Unknown;

    assert!(matches!(
        secure_backup_inspection_completion_action(5, true, true, 5, Ok(inspection)),
        Some(AppAction::SecureBackupGateChanged(
            koushi_state::SecureBackupGateState::DegradedRetrying {
                failure: koushi_state::SecureBackupGateFailureKind::Network,
                ..
            }
        ))
    ));
    assert!(matches!(
        secure_backup_inspection_completion_action(5, true, false, 5, Ok(inspection)),
        Some(AppAction::SecureBackupGateChanged(
            koushi_state::SecureBackupGateState::BlockedFailed { .. }
        ))
    ));
}

#[test]
fn structured_inspection_failure_keeps_its_bounded_detail_on_the_gate() {
    let detail = |http_status, matrix_error_kind, retryable| {
        Some(koushi_state::SecureBackupFailureDetail {
            stage: koushi_state::SecureBackupFailureStage::InspectServerTrust,
            transport: koushi_state::SecureBackupFailureTransport::HttpResponse,
            http_status,
            matrix_error_kind,
            retryable,
        })
    };

    // A received 5xx response is retryable: admission is retained and the gate
    // degrades without pretending the request never reached the server.
    let action = secure_backup_inspection_completion_action(
        5,
        true,
        true,
        5,
        Err(koushi_state::SecureBackupInspectionFailure {
            kind: koushi_state::SecureBackupGateFailureKind::ServerResponse,
            detail: detail(
                Some(503),
                Some(koushi_state::SecureBackupMatrixErrorKind::Unknown),
                true,
            ),
        }),
    )
    .expect("gate action");
    let AppAction::SecureBackupGateChanged(gate) = action else {
        panic!("expected a gate change");
    };
    let (kind, structured) = gate.failure().expect("gate failure");
    assert_eq!(
        kind,
        koushi_state::SecureBackupGateFailureKind::ServerResponse
    );
    let structured = structured.expect("structured detail survives");
    assert_eq!(structured.http_status, Some(503));
    assert_eq!(
        structured.transport,
        koushi_state::SecureBackupFailureTransport::HttpResponse
    );
    assert!(structured.retryable);
    assert!(matches!(
        gate,
        koushi_state::SecureBackupGateState::DegradedRetrying { .. }
    ));

    // A non-retryable server response blocks instead of silently degrading.
    let action = secure_backup_inspection_completion_action(
        5,
        true,
        true,
        5,
        Err(koushi_state::SecureBackupInspectionFailure {
            kind: koushi_state::SecureBackupGateFailureKind::Unauthorized,
            detail: detail(
                Some(401),
                Some(koushi_state::SecureBackupMatrixErrorKind::UnknownToken),
                false,
            ),
        }),
    )
    .expect("gate action");
    let AppAction::SecureBackupGateChanged(gate) = action else {
        panic!("expected a gate change");
    };
    assert!(matches!(
        gate,
        koushi_state::SecureBackupGateState::BlockedFailed { .. }
    ));

    // The inspection deadline is a structured timeout, not a bare kind.
    let deadline = secure_backup_inspection_deadline_failure();
    assert_eq!(
        deadline.kind,
        koushi_state::SecureBackupGateFailureKind::Timeout
    );
    let structured = deadline.detail.expect("deadline detail");
    assert_eq!(
        structured.stage,
        koushi_state::SecureBackupFailureStage::InspectionDeadline
    );
    assert_eq!(
        structured.transport,
        koushi_state::SecureBackupFailureTransport::Timeout
    );
    assert!(structured.retryable);
}

#[test]
fn inspection_settled_diagnostics_carry_only_bounded_failure_facts() {
    use koushi_diagnostics::{DiagnosticValue, record};

    let _diagnostic_lock = koushi_diagnostics::test_support::lock();
    let before = koushi_diagnostics::test_support::detail_cursor();
    let gate = koushi_state::SecureBackupGateState::BlockedFailed {
        failure: koushi_state::SecureBackupGateFailureKind::ServerResponse,
        detail: Some(koushi_state::SecureBackupFailureDetail {
            stage: koushi_state::SecureBackupFailureStage::InspectServerTrust,
            transport: koushi_state::SecureBackupFailureTransport::HttpResponse,
            http_status: Some(503),
            matrix_error_kind: Some(koushi_state::SecureBackupMatrixErrorKind::Unknown),
            retryable: true,
        }),
    };
    record(secure_backup_inspection_settled_event(&gate, 1234));

    let record = koushi_diagnostics::test_support::detail_records_since(before)
        .into_iter()
        .find(|record| {
            record.event.source == "core.secure_backup"
                && record.event.stage == "inspection_settled"
        })
        .expect("settled diagnostic");
    let field = |key: &str| {
        record
            .event
            .fields
            .iter()
            .find(|field| field.key == key)
            .map(|field| field.value.clone())
    };
    assert_eq!(
        field("gate"),
        Some(DiagnosticValue::Token("blocked_failed"))
    );
    assert_eq!(
        field("failure"),
        Some(DiagnosticValue::Token("server_response"))
    );
    assert_eq!(
        field("failure_stage"),
        Some(DiagnosticValue::Token("inspect_server_trust"))
    );
    assert_eq!(
        field("failure_transport"),
        Some(DiagnosticValue::Token("http_response"))
    );
    assert_eq!(field("http_status"), Some(DiagnosticValue::Count(503)));
    assert_eq!(
        field("matrix_error_kind"),
        Some(DiagnosticValue::Token("unknown"))
    );
    assert_eq!(field("retryable"), Some(DiagnosticValue::Boolean(true)));
    assert_eq!(
        field("elapsed_ms"),
        Some(DiagnosticValue::Milliseconds(1234))
    );

    // No raw SDK/server text can appear: every recorded value is bounded.
    for field in &record.event.fields {
        match &field.value {
            DiagnosticValue::Token(_)
            | DiagnosticValue::Count(_)
            | DiagnosticValue::Boolean(_)
            | DiagnosticValue::Milliseconds(_) => {}
            other => panic!("unbounded diagnostic value {other:?} for {}", field.key),
        }
    }
}

#[test]
fn healthy_backup_state_notification_does_not_close_the_composer() {
    let enabled = koushi_sdk::MatrixSecureBackupState {
        backup: koushi_sdk::MatrixSecureBackupLocalState::Enabled,
        recovery: koushi_sdk::MatrixSecureBackupRecoveryState::Enabled,
    };
    assert!(!backup_state_change_requires_gate_check(enabled));
    assert!(!backup_state_change_requires_inspection(enabled, true));
    assert!(backup_state_change_requires_inspection(enabled, false));
    let disabled = koushi_sdk::MatrixSecureBackupState {
        backup: koushi_sdk::MatrixSecureBackupLocalState::Disabled,
        ..enabled
    };
    assert!(backup_state_change_requires_gate_check(disabled));
    assert!(backup_state_change_requires_inspection(disabled, true));
    let unknown = koushi_sdk::MatrixSecureBackupState {
        backup: koushi_sdk::MatrixSecureBackupLocalState::Unknown,
        ..enabled
    };
    assert!(!backup_state_change_requires_gate_check(unknown));
    assert!(!backup_state_change_requires_inspection(unknown, true));
    assert!(!backup_state_change_requires_inspection(unknown, false));
}

#[test]
fn secure_backup_monitor_rejects_stale_generation_serial_and_locked_session_wakeups() {
    assert!(secure_backup_monitor_wakeup_is_current(7, 11, true, 7, 11));
    assert!(!secure_backup_monitor_wakeup_is_current(7, 11, true, 6, 11));
    assert!(!secure_backup_monitor_wakeup_is_current(7, 11, true, 7, 10));
    assert!(!secure_backup_monitor_wakeup_is_current(
        7, 11, false, 7, 11
    ));
}

#[test]
fn secure_backup_inspection_is_deferred_until_sync_connectivity_is_proven() {
    assert_eq!(
        secure_backup_inspection_admission(false, false),
        SecureBackupInspectionAdmission::Defer
    );
    assert_eq!(
        secure_backup_inspection_admission(false, true),
        SecureBackupInspectionAdmission::Coalesce
    );
    assert_eq!(
        secure_backup_inspection_admission(true, false),
        SecureBackupInspectionAdmission::Start
    );
}

#[test]
fn secure_backup_backoff_resets_only_once_across_a_flapping_recovery_epoch() {
    let mut attempt = 4;
    let mut epoch = false;
    let mut reset_consumed = false;

    assert!(!apply_secure_backup_connectivity_edge(
        false,
        &mut attempt,
        &mut epoch,
        &mut reset_consumed,
    ));
    assert!(apply_secure_backup_connectivity_edge(
        true,
        &mut attempt,
        &mut epoch,
        &mut reset_consumed,
    ));
    assert_eq!(attempt, 0);
    assert!(epoch);
    assert!(reset_consumed);

    attempt = 3;
    assert!(!apply_secure_backup_connectivity_edge(
        false,
        &mut attempt,
        &mut epoch,
        &mut reset_consumed,
    ));
    assert!(!apply_secure_backup_connectivity_edge(
        true,
        &mut attempt,
        &mut epoch,
        &mut reset_consumed,
    ));
    assert_eq!(attempt, 3, "a flap in the same epoch must preserve backoff");
}

#[test]
fn secure_backup_retry_delay_is_exponential_jittered_and_capped() {
    let delays = (0..10)
        .map(|attempt| secure_backup_retry_delay(attempt, 17))
        .collect::<Vec<_>>();

    assert!(delays.windows(2).all(|pair| pair[0] <= pair[1]));
    assert!(delays[0] >= Duration::from_secs(5));
    assert!(delays[0] <= Duration::from_secs(6));
    assert!(
        delays
            .iter()
            .all(|delay| *delay <= Duration::from_secs(300))
    );
    assert_eq!(delays.last(), Some(&Duration::from_secs(300)));
    assert_ne!(
        secure_backup_retry_delay(2, 17),
        secure_backup_retry_delay(2, 18),
        "monitor serial must contribute bounded jitter"
    );
}

#[test]
fn recovery_result_requires_current_generation_flow_request_and_session() {
    let current = test_request_id();
    let other = RequestId {
        connection_id: current.connection_id,
        sequence: current.sequence + 1,
    };

    assert!(recovery_result_is_current(
        4, 4, 9, 9, current, current, true
    ));
    assert!(!recovery_result_is_current(
        3, 4, 9, 9, current, current, true
    ));
    assert!(!recovery_result_is_current(
        4, 4, 8, 9, current, current, true
    ));
    assert!(!recovery_result_is_current(
        4, 4, 9, 9, other, current, true
    ));
    assert!(!recovery_result_is_current(
        4, 4, 9, 9, current, current, false
    ));
}

#[tokio::test]
async fn recovery_proof_success_waits_for_verified_trust_before_promotion() {
    let (handle, mut action_rx) = login_gated_actor().await;
    let flow_id = 81;
    let request_id = incoming_verification_request_id(flow_id);
    handle
        .send(AccountMessage::ConfigureSyntheticRecoveryTask {
            flow_id,
            pending: false,
        })
        .await;
    let (download_release, download) = oneshot::channel();
    handle
        .send(AccountMessage::ConfigureRecoveryDownload {
            completion: download,
        })
        .await;
    download_release
        .send(true)
        .expect("release recovery download");
    handle
        .send(AccountMessage::RecoveryFinished {
            kept: None,
            generation: 2,
            flow_id,
            request_id,
            result: Ok(()),
        })
        .await;
    assert_eq!(
        inspect_session_runtime(&handle).await,
        (true, false, false, true),
        "accepted recovery proof must not promote until SDK current-device trust is Verified"
    );
    assert!(matches!(
        action_rx.recv().await.as_deref(),
        Some([AppAction::AuthoritativeDeviceTrustChanged {
            generation: 2,
            trust: koushi_state::CurrentDeviceTrustState::Unknown,
            ..
        }])
    ));

    handle
        .send(AccountMessage::CurrentDeviceTrustChanged {
            generation: 2,
            trust: koushi_state::CurrentDeviceTrustState::Verified,
        })
        .await;
    acknowledge_next_verified_projection(&handle, &mut action_rx).await;
    assert_eq!(
        inspect_session_runtime(&handle).await,
        (true, true, true, true),
        "Verified trust must complete promotion after recovery proof settlement"
    );
    loop {
        let actions = executor::timeout(Duration::from_secs(1), action_rx.recv())
            .await
            .expect("restore-key-backup request after recovery verification")
            .expect("account actions");
        if matches!(
            actions.as_slice(),
            [AppAction::RestoreKeyBackupRequested { .. }]
        ) {
            break;
        }
    }
    let _ = handle.send(AccountMessage::Shutdown).await;
}

#[tokio::test]
async fn recovery_submission_pauses_and_failure_resumes_the_single_provisional_owner() {
    let (handle, mut action_rx) = login_gated_actor().await;
    assert_eq!(inspect_sync_owners(&handle).await, (true, false, false));

    let (completion_tx, completion) = oneshot::channel();
    handle
        .send(AccountMessage::ConfigureRecoveryResult { completion })
        .await;
    handle
        .send(AccountMessage::Command(AccountCommand::SubmitRecovery {
            request_id: RequestId {
                connection_id: RuntimeConnectionId(1),
                sequence: 901,
            },
            request: koushi_state::RecoveryRequest {
                secret: koushi_state::AuthSecret::new("synthetic-recovery-secret"),
            },
        }))
        .await;
    assert_eq!(
        inspect_sync_owners(&handle).await,
        (false, false, false),
        "recovery submission must stop and join provisional encryption sync"
    );

    completion_tx
        .send(Err(koushi_sdk::E2eeRecoveryError::Sdk(
            "synthetic failure".to_owned(),
        )))
        .expect("release recovery result");
    loop {
        let actions = action_rx.recv().await.expect("recovery failure action");
        if matches!(actions.as_slice(), [AppAction::E2eeRecoveryFailed { .. }]) {
            break;
        }
    }
    assert_eq!(
        inspect_sync_owners(&handle).await,
        (true, false, false),
        "failed recovery must resume exactly one provisional encryption owner"
    );
    let _ = handle.send(AccountMessage::Shutdown).await;
}

#[tokio::test]
async fn recovery_trust_settlement_timeout_returns_to_recovery_failure() {
    let _diagnostic_lock = koushi_diagnostics::test_support::lock_async().await;
    let diagnostic_start = koushi_diagnostics::test_support::detail_cursor();
    let (handle, mut action_rx) = login_gated_actor().await;
    let flow_id = 80;
    let request_id = incoming_verification_request_id(flow_id);
    handle
        .send(AccountMessage::ConfigureSyntheticRecoveryTask {
            flow_id,
            pending: false,
        })
        .await;
    handle
        .send(AccountMessage::RecoveryFinished {
            kept: None,
            generation: 2,
            flow_id,
            request_id,
            result: Ok(()),
        })
        .await;
    assert!(matches!(
        action_rx.recv().await.as_deref(),
        Some([AppAction::AuthoritativeDeviceTrustChanged {
            generation: 2,
            trust: koushi_state::CurrentDeviceTrustState::Unknown,
            ..
        }])
    ));
    handle
        .send(AccountMessage::RecoveryTrustSettlementTimedOut {
            generation: 2,
            flow_id,
            request_id,
            trust: koushi_state::CurrentDeviceTrustState::Unknown,
        })
        .await;
    loop {
        let actions = executor::timeout(Duration::from_secs(1), action_rx.recv())
            .await
            .expect("recovery timeout failure projection")
            .expect("account actions");
        if matches!(actions.as_slice(), [AppAction::E2eeRecoveryFailed { .. }]) {
            break;
        }
    }
    assert_eq!(
        inspect_session_runtime(&handle).await,
        (true, false, false, true),
        "recovery trust timeout must not promote the session or leave normal runtime running"
    );
    assert!(
        koushi_diagnostics::test_support::detail_records_since(diagnostic_start)
            .iter()
            .any(|record| {
                record.event.source == "core.recovery_verification"
                    && record.event.stage == "trust_settlement_timeout_projected"
                    && record.event.fields.iter().any(|field| {
                        field.key == "failure_kind"
                            && field.value == koushi_diagnostics::DiagnosticValue::Token("timeout")
                    })
            }),
        "timeout projection must be visible in diagnostics"
    );
    let _ = handle.send(AccountMessage::Shutdown).await;
}

#[tokio::test]
async fn invalid_recovery_terminal_stays_gated_without_normal_runtime() {
    let (handle, mut action_rx) = login_gated_actor().await;
    let flow_id = 82;
    let request_id = incoming_verification_request_id(flow_id);
    handle
        .send(AccountMessage::ConfigureSyntheticRecoveryTask {
            flow_id,
            pending: false,
        })
        .await;
    handle
        .send(AccountMessage::RecoveryFinished {
            kept: None,
            generation: 2,
            flow_id,
            request_id,
            result: Err(koushi_sdk::E2eeRecoveryError::Sdk(
                "invalid fixture secret".to_owned(),
            )),
        })
        .await;
    while !matches!(
        action_rx.recv().await.as_deref(),
        Some([AppAction::E2eeRecoveryFailed { .. }])
    ) {}
    assert_eq!(
        inspect_session_runtime(&handle).await,
        (true, false, false, true)
    );
    let _ = handle.send(AccountMessage::Shutdown).await;
}

#[tokio::test]
async fn recovery_cancel_is_processed_while_task_is_pending_and_stale_result_is_ignored() {
    let cred_dir = tempdir().expect("tempdir");
    let data_dir = tempdir().expect("tempdir");
    let (handle, mut action_rx, _event_rx) =
        spawn_actor_with_dirs(cred_dir.path(), data_dir.path());
    let flow_id = 71;
    assert!(
        handle
            .send(AccountMessage::ConfigureSyntheticRecoveryTask {
                flow_id,
                pending: true
            })
            .await
    );
    assert!(
        handle
            .send(AccountMessage::Command(
                AccountCommand::CancelVerification {
                    request_id: test_request_id(),
                    flow_id,
                    reason: VerificationCancelReason::User,
                },
            ))
            .await
    );
    let actions = tokio::time::timeout(std::time::Duration::from_secs(1), action_rx.recv())
        .await
        .expect("cancel projection timeout")
        .expect("cancel projection");
    assert_eq!(
        actions,
        vec![AppAction::VerificationGateAttemptFailed {
            flow_id,
            kind: koushi_state::VerificationGateFailureKind::Cancelled,
        }]
    );
    let (response, pending) = oneshot::channel();
    assert!(
        handle
            .send(AccountMessage::InspectRecoveryTask { response })
            .await
    );
    assert!(!pending.await.expect("recovery task inspection"));

    assert!(
        handle
            .send(AccountMessage::RecoveryFinished {
                kept: None,
                generation: 0,
                flow_id,
                request_id: incoming_verification_request_id(flow_id),
                result: Ok(()),
            })
            .await
    );
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(50), action_rx.recv())
            .await
            .is_err(),
        "stale recovery result must not project a second terminal"
    );
    shutdown_and_ack(&handle).await;
}

/// Verify classify_recovery_error maps SDK error text to coarse kinds
/// without leaking the raw message in any public type.
#[test]
fn recovery_error_classification_invalid_key() {
    let err = koushi_sdk::E2eeRecoveryError::Sdk("invalid recovery key".to_owned());
    assert_eq!(
        classify_recovery_error(&err),
        koushi_protocol::failure::RecoveryFailureKind::InvalidRecoveryKey,
        "SDK 'invalid' text must map to InvalidRecoveryKey"
    );
}

#[test]
fn recovery_error_classification_network() {
    let err = koushi_sdk::E2eeRecoveryError::Runtime("runtime error".to_owned());
    assert_eq!(
        classify_recovery_error(&err),
        koushi_protocol::failure::RecoveryFailureKind::Network,
        "Runtime error must map to Network"
    );
}

#[test]
fn recovery_error_classification_server_fallback() {
    let err = koushi_sdk::E2eeRecoveryError::Sdk("unexpected server error".to_owned());
    assert_eq!(
        classify_recovery_error(&err),
        koushi_protocol::failure::RecoveryFailureKind::Server,
        "Unknown SDK error must map to Server (conservative)"
    );
}

/// Verify that RecoveryRequest's Debug output does not leak the secret.
#[test]
fn recovery_request_debug_redacts_secret() {
    use koushi_state::AuthSecret;
    let req = koushi_state::RecoveryRequest {
        secret: AuthSecret::new("super-secret-recovery-key"),
    };
    let debug = format!("{req:?}");
    assert!(
        !debug.contains("super-secret-recovery-key"),
        "RecoveryRequest Debug must redact the secret: {debug}"
    );
}

/// Network-free: SubmitRecovery without an active session must emit
/// SessionRequired, not panic or crash.
#[tokio::test]
async fn submit_recovery_without_session_emits_session_required() {
    use koushi_state::AuthSecret;
    let cred_dir = tempdir().expect("tempdir");
    let data_dir = tempdir().expect("tempdir");
    let (handle, _action_rx, mut event_rx) =
        spawn_actor_with_dirs(cred_dir.path(), data_dir.path());

    let request_id = test_request_id();
    assert!(
        handle
            .send(AccountMessage::Command(AccountCommand::SubmitRecovery {
                request_id,
                request: koushi_state::RecoveryRequest {
                    secret: AuthSecret::new("some-key"),
                },
            }))
            .await
    );

    match event_rx.recv().await.expect("event") {
        CoreEvent::OperationFailed {
            request_id: ev_id,
            failure,
        } => {
            assert_eq!(ev_id, request_id);
            assert_eq!(failure, CoreFailure::SessionRequired);
        }
        other => panic!("expected OperationFailed(SessionRequired), got {other:?}"),
    }
}

/// #2288: the handler took a registered staging file but has no session. The
/// plaintext file must be deleted and the request must settle as a failure.
#[tokio::test]
async fn a_migrated_key_import_without_a_session_deletes_the_staging_file() {
    use crate::native_artifact::{NativeArtifactKind, NativeArtifactPort, NativeArtifactRegistry};

    let cred_dir = tempdir().expect("tempdir");
    let data_dir = tempdir().expect("tempdir");
    let staging_dir = tempdir().expect("tempdir");
    let staging = staging_dir.path().join("koushi-migrated-keys-handler.json");
    std::fs::write(&staging, b"synthetic").expect("staging file");
    let registry = Arc::new(NativeArtifactRegistry::new());
    let (handle, mut action_rx, mut event_rx) =
        super::super::test_support::spawn_actor_with_native_artifacts(
            cred_dir.path(),
            data_dir.path(),
            registry.clone(),
        );

    let request_id = test_request_id();
    registry
        .register(
            request_id,
            NativeArtifactKind::MigratedRoomKeysStaging,
            staging.clone(),
        )
        .expect("register");
    assert!(
        handle
            .send(AccountMessage::Command(
                AccountCommand::ImportMigratedRoomKeys { request_id }
            ))
            .await
    );

    let actions = action_rx.recv().await.expect("import failure action batch");
    assert_eq!(
        actions,
        vec![AppAction::RoomKeyImportFailed {
            request_id: request_id.sequence,
            kind: koushi_state::TrustOperationFailureKind::Sdk,
        }]
    );
    match event_rx.recv().await.expect("event") {
        CoreEvent::OperationFailed {
            request_id: ev_id,
            failure,
        } => {
            assert_eq!(ev_id, request_id);
            assert_eq!(failure, CoreFailure::SessionRequired);
        }
        other => panic!("expected OperationFailed(SessionRequired), got {other:?}"),
    }
    assert!(
        !staging.exists(),
        "the handler must delete the staging file"
    );
    assert!(registry.is_empty());
}

/// #2542: an import queued onto a shutting-down AccountActor before its queue
/// closes is never handled; once AccountActor drops its queue, the plaintext
/// staging file must be deleted even while the handle and registry stay alive.
#[tokio::test]
async fn dropping_a_shutting_down_account_actor_queue_deletes_the_staging_file() {
    use crate::native_artifact::{NativeArtifactKind, NativeArtifactPort, NativeArtifactRegistry};

    let cred_dir = tempdir().expect("tempdir");
    let data_dir = tempdir().expect("tempdir");
    let staging_dir = tempdir().expect("tempdir");
    let staging = staging_dir
        .path()
        .join("koushi-migrated-keys-shutdown.json");
    std::fs::write(&staging, b"{\"version\":1,\"keys\":[]}").expect("staging file");
    let registry = Arc::new(NativeArtifactRegistry::new());
    let (handle, _action_rx, _event_rx) =
        super::super::test_support::spawn_actor_with_native_artifacts(
            cred_dir.path(),
            data_dir.path(),
            registry.clone(),
        );

    let (entered_tx, entered_rx) = oneshot::channel();
    let (release_tx, release_rx) = oneshot::channel();
    assert!(
        handle
            .send(AccountMessage::ConfigureShutdownGate {
                entered: entered_tx,
                release: release_rx,
            })
            .await
    );
    let (ack_tx, ack_rx) = oneshot::channel();
    assert!(
        handle
            .send(AccountMessage::ShutdownWithAck {
                acknowledged: ack_tx,
            })
            .await
    );
    entered_rx
        .await
        .expect("actor should pause at shutdown gate after leaving its command loop");

    let request_id = test_request_id();
    registry
        .register(
            request_id,
            NativeArtifactKind::MigratedRoomKeysStaging,
            staging.clone(),
        )
        .expect("register");
    assert!(
        handle
            .send(AccountMessage::Command(
                AccountCommand::ImportMigratedRoomKeys { request_id }
            ))
            .await,
        "command enqueues while the shutdown-gated actor's queue is still open"
    );
    assert!(
        staging.exists(),
        "staging file remains until the queued command is dropped"
    );

    release_tx.send(()).expect("release shutdown gate");
    assert!(
        ack_rx.await.expect("shutdown acknowledgment"),
        "shutdown should complete cleanly"
    );

    // Both `handle` and `registry` are still alive here; the file must already
    // be deleted by AccountActor dropping its queue, not by registry drop.
    assert!(
        !staging.exists(),
        "dropping the AccountActor queue must delete the queued staging file"
    );
    assert!(registry.is_empty());
    drop(handle);
    drop(registry);
}

/// Network-free: E2EE trust commands require an active store-backed
/// session. Runtime may allow recovery commands while AppState is
/// NeedsRecovery; without an actor session they must still fail as
/// SessionRequired, not as local-encryption unavailable.
#[tokio::test]
async fn e2ee_trust_commands_without_session_emit_session_required() {
    let cred_dir = tempdir().expect("tempdir");
    let data_dir = tempdir().expect("tempdir");
    let (handle, mut action_rx, mut event_rx) =
        spawn_actor_with_dirs(cred_dir.path(), data_dir.path());

    let request_id = test_request_id();
    assert!(
        handle
            .send(AccountMessage::Command(
                AccountCommand::BootstrapCrossSigning {
                    request_id,
                    auth: None,
                }
            ))
            .await
    );

    let actions = action_rx.recv().await.expect("trust failure action batch");
    assert_eq!(
        actions,
        vec![AppAction::BootstrapCrossSigningFailed {
            request_id: request_id.sequence,
            kind: koushi_state::TrustOperationFailureKind::Sdk,
        }]
    );

    match event_rx.recv().await.expect("event") {
        CoreEvent::OperationFailed {
            request_id: ev_id,
            failure,
        } => {
            assert_eq!(ev_id, request_id);
            assert_eq!(failure, CoreFailure::SessionRequired);
        }
        other => panic!("expected OperationFailed(SessionRequired), got {other:?}"),
    }
}

/// #1879: a migrated key import whose staged file is not registered cannot
/// import anything, and the request has to settle as a failure rather than stay
/// in `Importing`. The desktop adapter only gets an admission when this does not
/// happen; this covers the handler's own contract.
#[tokio::test]
async fn a_migrated_key_import_without_its_staging_file_fails_the_request() {
    let cred_dir = tempdir().expect("tempdir");
    let data_dir = tempdir().expect("tempdir");
    let (handle, mut action_rx, mut event_rx) =
        spawn_actor_with_dirs(cred_dir.path(), data_dir.path());

    let request_id = test_request_id();
    assert!(
        handle
            .send(AccountMessage::Command(
                AccountCommand::ImportMigratedRoomKeys { request_id }
            ))
            .await
    );

    let actions = action_rx.recv().await.expect("import failure action batch");
    assert_eq!(
        actions,
        vec![AppAction::RoomKeyImportFailed {
            request_id: request_id.sequence,
            kind: koushi_state::TrustOperationFailureKind::Sdk,
        }]
    );

    match event_rx.recv().await.expect("event") {
        CoreEvent::OperationFailed {
            request_id: ev_id,
            failure,
        } => {
            assert_eq!(ev_id, request_id);
            assert_eq!(
                failure,
                CoreFailure::AccountOperationFailed {
                    kind: AuthFailureKind::Sdk,
                }
            );
        }
        other => panic!("expected OperationFailed(AccountOperationFailed), got {other:?}"),
    }
}

#[test]
fn e2ee_trust_error_classification_is_kind_only() {
    assert_eq!(
        classify_e2ee_trust_error(&koushi_sdk::E2eeTrustError::NoOlmMachine),
        koushi_state::TrustOperationFailureKind::Sdk
    );
    assert_eq!(
        classify_e2ee_trust_error(&koushi_sdk::E2eeTrustError::Sdk(
            "timeout while talking to @alice:example.test".to_owned()
        )),
        koushi_state::TrustOperationFailureKind::Timeout
    );
    assert_eq!(
        classify_e2ee_trust_error(&koushi_sdk::E2eeTrustError::Sdk("M_FORBIDDEN".to_owned())),
        koushi_state::TrustOperationFailureKind::Forbidden
    );
    let invalid_passphrase = koushi_sdk::E2eeTrustError::Sdk("invalid passphrase MAC".to_owned());
    assert_eq!(
        classify_e2ee_trust_error(&invalid_passphrase),
        koushi_state::TrustOperationFailureKind::InvalidPassphrase
    );
    assert_eq!(
        classify_e2ee_trust_auth_failure(&invalid_passphrase),
        AuthFailureKind::Sdk
    );
}

#[test]
fn e2ee_trust_sdk_results_project_actions_and_typed_events() {
    let request_id = test_request_id();
    let account_key = AccountKey("@alice:example.test".to_owned());

    let (actions, events) = project_bootstrap_cross_signing_result(
        request_id,
        account_key.clone(),
        Ok(koushi_state::CrossSigningStatus::Trusted),
    );
    assert_eq!(
        actions,
        vec![AppAction::CrossSigningStatusChanged {
            status: koushi_state::CrossSigningStatus::Trusted,
        }]
    );
    assert!(matches!(
        events.as_slice(),
        [CoreEvent::E2eeTrust(
            koushi_protocol::event::E2eeTrustEvent::CrossSigningChanged {
                status: koushi_state::CrossSigningStatus::Trusted,
                ..
            }
        )]
    ));

    let (actions, events) = project_bootstrap_cross_signing_result(
        request_id,
        account_key,
        Err(koushi_sdk::E2eeTrustError::Sdk(
            "timeout from @alice:example.test".to_owned(),
        )),
    );
    assert_eq!(
        actions,
        vec![AppAction::BootstrapCrossSigningFailed {
            request_id: request_id.sequence,
            kind: koushi_state::TrustOperationFailureKind::Timeout,
        }]
    );
    assert!(matches!(
        events.as_slice(),
        [CoreEvent::E2eeTrust(
            koushi_protocol::event::E2eeTrustEvent::CrossSigningChanged {
                status: koushi_state::CrossSigningStatus::Failed {
                    kind: koushi_state::TrustOperationFailureKind::Timeout,
                    ..
                },
                ..
            }
        )]
    ));
    let debug = format!("{events:?}");
    assert!(!debug.contains("@alice:example.test"));
    assert!(!debug.contains("timeout from"));

    let (actions, events) = project_enable_key_backup_result(
        request_id,
        AccountKey("@alice:example.test".to_owned()),
        Ok(koushi_state::KeyBackupStatus::Enabled {
            version: "available".to_owned(),
        }),
    );
    assert_eq!(
        actions,
        vec![AppAction::KeyBackupEnabled {
            request_id: request_id.sequence,
            version: "available".to_owned(),
        }]
    );
    assert!(matches!(
        events.as_slice(),
        [CoreEvent::E2eeTrust(
            koushi_protocol::event::E2eeTrustEvent::KeyBackupChanged {
                status: koushi_state::KeyBackupStatus::Enabled { .. },
                ..
            }
        )]
    ));

    let (actions, events) = project_restore_key_backup_result(
        request_id,
        AccountKey("@alice:example.test".to_owned()),
        Ok(koushi_sdk::KeyBackupRestoreSummary {
            scope: koushi_sdk::KeyBackupRestoreScope::JoinedRooms,
            version: Some("available".to_owned()),
            restored_rooms: 2,
            total_rooms: Some(3),
        }),
    );
    assert_eq!(
        actions,
        vec![
            AppAction::KeyBackupRestoreProgress {
                request_id: request_id.sequence,
                restored_rooms: 2,
                total_rooms: Some(3),
            },
            AppAction::KeyBackupRestored {
                request_id: request_id.sequence,
                version: Some("available".to_owned()),
            },
        ]
    );
    assert!(matches!(
        events.as_slice(),
        [
            CoreEvent::E2eeTrust(koushi_protocol::event::E2eeTrustEvent::KeyBackupChanged {
                status: koushi_state::KeyBackupStatus::Restoring {
                    restored_rooms: 2,
                    total_rooms: Some(3),
                    ..
                },
                ..
            }),
            CoreEvent::E2eeTrust(koushi_protocol::event::E2eeTrustEvent::KeyBackupChanged {
                status: koushi_state::KeyBackupStatus::Enabled { .. },
                ..
            })
        ]
    ));
}

#[test]
fn identity_reset_sdk_results_project_actions_and_typed_events() {
    let request_id = test_request_id();
    let account_key = AccountKey("@alice:example.test".to_owned());

    let (actions, events) = project_reset_identity_completed(request_id, account_key.clone());
    assert_eq!(
        actions,
        vec![AppAction::ResetIdentityCompleted {
            request_id: request_id.sequence,
        }]
    );
    assert!(matches!(
        events.as_slice(),
        [CoreEvent::E2eeTrust(
            koushi_protocol::event::E2eeTrustEvent::IdentityResetChanged {
                state: koushi_state::IdentityResetState::Idle,
                ..
            }
        )]
    ));

    let (actions, events) = project_reset_identity_auth_required(
        request_id,
        account_key,
        koushi_state::IdentityResetAuthType::Uiaa,
        None,
    );
    assert_eq!(
        actions,
        vec![AppAction::ResetIdentityAuthRequired {
            request_id: request_id.sequence,
            auth_type: koushi_state::IdentityResetAuthType::Uiaa,
            approval_url: None,
        }]
    );
    assert!(matches!(
        events.as_slice(),
        [CoreEvent::E2eeTrust(
            koushi_protocol::event::E2eeTrustEvent::IdentityResetChanged {
                state: koushi_state::IdentityResetState::AwaitingAuth {
                    auth_type: koushi_state::IdentityResetAuthType::Uiaa,
                    ..
                },
                ..
            }
        )]
    ));

    let debug = format!("{events:?}");
    assert!(!debug.contains("@alice:example.test"));
}

fn is_blocked_failed_timeout(gate: &koushi_state::SecureBackupGateState) -> bool {
    matches!(
        gate,
        koushi_state::SecureBackupGateState::BlockedFailed {
            failure: koushi_state::SecureBackupGateFailureKind::Timeout,
            ..
        }
    )
}

/// #860 regression: a deferred (connectivity-unproven) inspection must own a
/// deadline; expiry leaves Checking for a retryable BlockedFailed{Timeout}
/// even when no connectivity notification ever arrives, and a stale replay of
/// the expiry must not project a second terminal.
#[tokio::test]
async fn deferred_inspection_deadline_exits_checking_without_connectivity() {
    let (handle, mut action_rx) =
        verified_actor_with_short_deadline(Duration::from_millis(50)).await;
    // Paused time: the deadline fires only once the actor is idle, never
    // between the defer and the owner snapshot below (#1674).
    tokio::time::pause();
    handle.send(AccountMessage::InspectSecureBackup).await;
    let owners = inspect_secure_backup_owners(&handle).await;
    assert!(owners.inspection_pending, "defer must set pending");
    assert!(!owners.has_inspection_task);
    assert!(owners.has_defer_deadline, "defer must arm a deadline task");
    let armed_serial = owners.defer_serial;
    let gate = recv_gate_action_matching(&handle, &mut action_rx, is_blocked_failed_timeout).await;
    assert!(is_blocked_failed_timeout(&gate));
    let owners = inspect_secure_backup_owners(&handle).await;
    assert!(!owners.inspection_pending);
    assert!(
        !owners.has_defer_deadline,
        "fired deadline must be released"
    );
    // Stale replay: same generation/serial must not project a second terminal.
    let generation = owners.trust_generation;
    assert!(
        handle
            .send(AccountMessage::SecureBackupDeferredDeadlineExpired {
                generation,
                deadline_serial: armed_serial,
            })
            .await
    );
    assert_no_gate_action_within(&mut action_rx, Duration::from_millis(300)).await;
    shutdown_and_ack(&handle).await;
}

fn blocking_server_response_failure() -> koushi_state::SecureBackupInspectionFailure {
    koushi_state::SecureBackupInspectionFailure {
        kind: koushi_state::SecureBackupGateFailureKind::ServerResponse,
        detail: Some(koushi_state::SecureBackupFailureDetail {
            stage: koushi_state::SecureBackupFailureStage::InspectServerTrust,
            transport: koushi_state::SecureBackupFailureTransport::HttpResponse,
            http_status: Some(503),
            matrix_error_kind: None,
            retryable: true,
        }),
    }
}

fn blocking_unauthorized_failure() -> koushi_state::SecureBackupInspectionFailure {
    koushi_state::SecureBackupInspectionFailure {
        kind: koushi_state::SecureBackupGateFailureKind::Unauthorized,
        detail: Some(koushi_state::SecureBackupFailureDetail {
            stage: koushi_state::SecureBackupFailureStage::InspectServerTrust,
            transport: koushi_state::SecureBackupFailureTransport::HttpResponse,
            http_status: Some(401),
            matrix_error_kind: None,
            retryable: false,
        }),
    }
}

/// #2086: a retryable failure before this session ever confirmed the backup
/// leaves sending closed, and nothing used to look again — the composer stayed
/// read-only after the endpoint recovered. The blocking state must own a
/// bounded backoff retry, and the lock must lift on its own only once a later
/// inspection positively reports a ready backup.
#[tokio::test]
async fn a_retryable_blocking_failure_retries_with_backoff_and_clears_the_lock_when_ready() {
    let control = Arc::new(KeyQueryControl {
        existing_identity: true,
        ..KeyQueryControl::default()
    });
    let (handle, mut action_rx, control) = promoted_actor_with_control(control).await;
    // Long enough that the owners round trip below cannot overtake the first
    // retry, short enough that the probe poll sees the retry happen.
    handle
        .send(AccountMessage::ConfigureSecureBackupRetryBase {
            base: Duration::from_secs(1),
        })
        .await;
    // Proven connectivity admits this session's first inspection. Let it
    // settle on the fixture's conclusive "no server backup" answer so the
    // injected failure below is the only gate event in play.
    handle
        .send(AccountMessage::SyncConnectivityChanged { proven: true })
        .await;
    recv_gate_action_matching(&handle, &mut action_rx, |gate| {
        !matches!(gate, koushi_state::SecureBackupGateState::Checking)
    })
    .await;
    let generation = inspect_secure_backup_owners(&handle).await.trust_generation;
    let probes_before = control
        .backup_probe_count
        .load(std::sync::atomic::Ordering::SeqCst);

    // The startup failure: the endpoint answered 503 before this session ever
    // confirmed the backup.
    handle
        .send(AccountMessage::SecureBackupInspectionFinished {
            generation,
            started_at: std::time::Instant::now(),
            result: Err(blocking_server_response_failure()),
        })
        .await;
    let gate = recv_gate_action_matching(&handle, &mut action_rx, |gate| {
        matches!(
            gate,
            koushi_state::SecureBackupGateState::BlockedFailed { .. }
        )
    })
    .await;
    assert!(
        !gate.backup_is_ready(),
        "a retryable failure before initial authority still blocks sending"
    );
    let owners = inspect_secure_backup_owners(&handle).await;
    assert!(!owners.send_admitted, "sending must stay closed");
    assert!(
        owners.has_monitor_task,
        "a retryable blocking failure must own a retry, not wait for a click"
    );

    // The retry runs on its own: no command is issued here. This fixture's
    // homeserver reports no server backup, which is a conclusive answer that
    // still leaves sending closed.
    executor::timeout(Duration::from_secs(5), async {
        while control
            .backup_probe_count
            .load(std::sync::atomic::Ordering::SeqCst)
            == probes_before
        {
            executor::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the blocking retry re-inspects the endpoint by itself");
    // The probe count rises when the retry's request reaches the endpoint,
    // before its result is applied. Wait for that result: applied after the
    // ready inspection below, it would close sending again.
    let owners = executor::timeout(Duration::from_secs(5), async {
        loop {
            let owners = inspect_secure_backup_owners(&handle).await;
            if !owners.has_inspection_task {
                return owners;
            }
            executor::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the blocking retry's inspection settles");
    assert!(
        !owners.send_admitted,
        "a retry that does not confirm a ready backup must not open sending"
    );

    // A later inspection that positively reports a ready backup lifts the lock.
    handle
        .send(AccountMessage::SecureBackupInspectionFinished {
            generation,
            started_at: std::time::Instant::now(),
            result: Ok(ready_secure_backup_inspection()),
        })
        .await;
    let gate = recv_gate_action_matching(&handle, &mut action_rx, |gate| {
        matches!(gate, koushi_state::SecureBackupGateState::Ready)
    })
    .await;
    assert!(gate.backup_is_ready());
    let owners = inspect_secure_backup_owners(&handle).await;
    assert!(owners.send_admitted, "a ready inspection lifts the lock");
    shutdown_and_ack(&handle).await;
}

/// #2086: only a retryable failure retries. A rejected credential must not
/// loop, and a blocking gate must not lift without a ready inspection.
#[tokio::test]
async fn a_non_retryable_blocking_failure_arms_no_retry() {
    let control = Arc::new(KeyQueryControl {
        existing_identity: true,
        ..KeyQueryControl::default()
    });
    let (handle, mut action_rx, _control) = promoted_actor_with_control(control).await;
    handle
        .send(AccountMessage::ConfigureSecureBackupRetryBase {
            base: Duration::from_millis(20),
        })
        .await;
    let generation = inspect_secure_backup_owners(&handle).await.trust_generation;
    handle
        .send(AccountMessage::SecureBackupInspectionFinished {
            generation,
            started_at: std::time::Instant::now(),
            result: Err(blocking_unauthorized_failure()),
        })
        .await;
    let gate = recv_gate_action_matching(&handle, &mut action_rx, |gate| {
        matches!(
            gate,
            koushi_state::SecureBackupGateState::BlockedFailed {
                failure: koushi_state::SecureBackupGateFailureKind::Unauthorized,
                ..
            }
        )
    })
    .await;
    assert!(!gate.backup_is_ready());
    tokio::time::sleep(Duration::from_millis(200)).await;
    let owners = inspect_secure_backup_owners(&handle).await;
    assert!(
        !owners.has_monitor_task,
        "a rejected credential must not be retried on a timer"
    );
    assert!(!owners.send_admitted);
    shutdown_and_ack(&handle).await;
}

/// Repeated InspectSecureBackup requests while deferred must coalesce onto the
/// original deadline instead of extending the wait indefinitely.
#[tokio::test]
async fn repeated_defers_coalesce_onto_one_deadline() {
    let (handle, mut action_rx) =
        verified_actor_with_short_deadline(Duration::from_millis(120)).await;
    tokio::time::pause();
    handle.send(AccountMessage::InspectSecureBackup).await;
    // second defer before expiry must keep the original deadline task
    handle.send(AccountMessage::InspectSecureBackup).await;
    let owners = inspect_secure_backup_owners(&handle).await;
    assert!(owners.inspection_pending && owners.has_defer_deadline);
    assert!(is_blocked_failed_timeout(
        &recv_gate_action_matching(&handle, &mut action_rx, is_blocked_failed_timeout).await
    ));
    assert_no_gate_action_within(&mut action_rx, Duration::from_millis(300)).await;
    shutdown_and_ack(&handle).await;
}

/// Proven connectivity before the deadline disarms it and admits the
/// inspection instead of failing the gate.
#[tokio::test]
async fn proven_connectivity_before_deadline_disarms_deadline_and_starts_inspection() {
    let (handle, _action_rx) = verified_actor_with_short_deadline(Duration::from_secs(30)).await;
    handle.send(AccountMessage::InspectSecureBackup).await;
    let owners = inspect_secure_backup_owners(&handle).await;
    assert!(owners.has_defer_deadline);
    handle
        .send(AccountMessage::SyncConnectivityChanged { proven: true })
        .await;
    let owners = inspect_secure_backup_owners(&handle).await;
    assert!(
        !owners.has_defer_deadline,
        "proven must disarm the deadline"
    );
    assert!(!owners.inspection_pending);
    assert!(
        owners.has_inspection_task,
        "proven must admit the inspection"
    );
    shutdown_and_ack(&handle).await;
}

/// #1361 regression: with two restored accounts the proven connectivity edge
/// can beat the actor's session promotion by a few hundred milliseconds. The
/// edge is retained as a boolean, but its inspection side effects used to be
/// skipped while the session was unpromoted, so the deferred request kept its
/// deadline and expired into a retryable `BlockedFailed{Timeout}` even though
/// sync was running. Promotion must replay the owed admission exactly once.
#[tokio::test]
async fn proven_connectivity_before_promotion_starts_the_pending_inspection_on_promotion() {
    let (handle, mut action_rx) = login_gated_actor().await;
    handle
        .send(AccountMessage::ConfigureSecureBackupDeferWait {
            wait: Duration::from_secs(30),
        })
        .await;
    consume_initial_unknown_trust_projection(&mut action_rx).await;

    // The initial inspection request lands before promotion and while sync
    // connectivity is still unproven, so it defers behind the deadline.
    handle.send(AccountMessage::InspectSecureBackup).await;
    let owners = inspect_secure_backup_owners(&handle).await;
    assert!(owners.inspection_pending, "defer must leave work pending");
    assert!(owners.has_defer_deadline, "defer must arm a deadline task");
    assert!(!owners.has_inspection_task, "defer must not spawn yet");

    // The proven edge arrives first. It cannot spawn the inspection yet, but
    // it must not be forgotten once the session is promoted.
    handle
        .send(AccountMessage::SyncConnectivityChanged { proven: true })
        .await;
    assert!(
        handle
            .send(AccountMessage::CurrentDeviceTrustChanged {
                generation: 2,
                trust: koushi_state::CurrentDeviceTrustState::Verified,
            })
            .await
    );
    acknowledge_next_verified_projection(&handle, &mut action_rx).await;

    let owners = inspect_secure_backup_owners(&handle).await;
    assert!(
        owners.has_inspection_task,
        "promotion after proven connectivity must start the pending inspection"
    );
    assert!(
        !owners.has_defer_deadline,
        "promotion must retire the deferred deadline"
    );
    assert!(
        !owners.inspection_pending,
        "the replayed inspection consumes the pending request"
    );
    shutdown_and_ack(&handle).await;
}

/// #1361: a proven edge recorded before the inspection request is processed
/// must not let the unpromoted admission drop that request. It stays owed and
/// starts at promotion instead of leaving `Checking` with no task, deadline,
/// or monitor.
#[tokio::test]
async fn proven_connectivity_before_the_request_keeps_it_pending_until_promotion() {
    let (handle, mut action_rx) = login_gated_actor().await;
    handle
        .send(AccountMessage::ConfigureSecureBackupDeferWait {
            wait: Duration::from_secs(30),
        })
        .await;
    consume_initial_unknown_trust_projection(&mut action_rx).await;
    handle
        .send(AccountMessage::SyncConnectivityChanged { proven: true })
        .await;
    handle.send(AccountMessage::InspectSecureBackup).await;
    let owners = inspect_secure_backup_owners(&handle).await;
    assert!(
        owners.inspection_pending,
        "an unpromoted admitted request must stay owed"
    );
    assert!(!owners.has_inspection_task);

    assert!(
        handle
            .send(AccountMessage::CurrentDeviceTrustChanged {
                generation: 2,
                trust: koushi_state::CurrentDeviceTrustState::Verified,
            })
            .await
    );
    acknowledge_next_verified_projection(&handle, &mut action_rx).await;
    let owners = inspect_secure_backup_owners(&handle).await;
    assert!(
        owners.has_inspection_task,
        "promotion must start the retained request"
    );
    assert!(!owners.inspection_pending);
    shutdown_and_ack(&handle).await;
}

/// #1361: the deferred wait can expire before the session is promoted. Its
/// expiry cannot gate an unpromoted session, so it must release its handle and
/// let promotion re-arm a fresh bounded wait instead of leaving `Checking`
/// forever with no deadline and no terminal (#860).
#[tokio::test]
async fn deferred_deadline_expiring_before_promotion_is_rearmed_on_promotion() {
    let (handle, mut action_rx) = login_gated_actor().await;
    handle
        .send(AccountMessage::ConfigureSecureBackupDeferWait {
            wait: Duration::from_millis(300),
        })
        .await;
    consume_initial_unknown_trust_projection(&mut action_rx).await;
    handle.send(AccountMessage::InspectSecureBackup).await;
    let owners = inspect_secure_backup_owners(&handle).await;
    assert!(owners.inspection_pending && owners.has_defer_deadline);

    // The deadline fires while the session is still unpromoted: it must not
    // project a terminal, but it must release its handle.
    executor::sleep(Duration::from_millis(700)).await;
    let owners = inspect_secure_backup_owners(&handle).await;
    assert!(owners.inspection_pending, "the request is still owed");
    assert!(!owners.has_inspection_task);
    assert!(
        !owners.has_defer_deadline,
        "an unpromoted expiry must release its handle"
    );

    assert!(
        handle
            .send(AccountMessage::CurrentDeviceTrustChanged {
                generation: 2,
                trust: koushi_state::CurrentDeviceTrustState::Verified,
            })
            .await
    );
    acknowledge_next_verified_projection(&handle, &mut action_rx).await;
    let owners = inspect_secure_backup_owners(&handle).await;
    assert!(
        owners.has_defer_deadline,
        "promotion with unproven connectivity must re-arm the bounded wait"
    );

    // The re-armed bounded wait still settles as a retryable failure.
    assert!(is_blocked_failed_timeout(
        &recv_gate_action_matching(&handle, &mut action_rx, is_blocked_failed_timeout).await
    ));
    shutdown_and_ack(&handle).await;
}

/// Retry must ask the sync owner to re-project its current status when
/// connectivity is still unproven, instead of only re-running admission
/// against a possibly stale proven flag.
#[tokio::test]
async fn retry_when_unproven_requests_sync_status_reprojection() {
    let (handle, mut action_rx) =
        verified_actor_with_short_deadline(Duration::from_millis(50)).await;
    handle
        .send(AccountMessage::Command(
            AccountCommand::RetrySecureBackupInspection {
                request_id: test_request_id(),
            },
        ))
        .await;
    // SyncCommand::Start re-projection: the sync owner projects its status.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let remaining = deadline
            .checked_duration_since(tokio::time::Instant::now())
            .expect("sync status reprojection timeout");
        let actions = tokio::time::timeout(remaining, action_rx.recv())
            .await
            .expect("account action deadline")
            .expect("account action channel");
        if actions
            .iter()
            .any(|action| matches!(action, AppAction::SyncStatusChanged { .. }))
        {
            break;
        }
    }
    // The retry deferred (still unproven) and the deadline still fires.
    assert!(is_blocked_failed_timeout(
        &recv_gate_action_matching(&handle, &mut action_rx, is_blocked_failed_timeout).await
    ));
    shutdown_and_ack(&handle).await;
}

fn revealed_key(reveal_request_id: u64) -> super::RevealedRecoveryKey {
    super::RevealedRecoveryKey {
        reveal_request_id,
        source: super::RecoveryKeyRevealSource::Setup,
        key: koushi_state::RecoveryKeyMaterial::new("synthetic-actor-held-key"),
        delivery: koushi_state::RecoveryKeyDeliveryState::NotWritten,
    }
}

#[test]
fn saving_a_revealed_key_writes_the_held_copy_and_keeps_it_revealed() {
    let dir = tempdir().expect("tempdir");
    let path = dir.path().join("koushi-recovery-key.txt");
    let revealed = revealed_key(7);

    assert_eq!(
        super::save_revealed_recovery_key(Some(&revealed), 7, Some(path.clone())),
        Some(true)
    );
    assert_eq!(
        std::fs::read_to_string(&path).expect("read saved key"),
        "synthetic-actor-held-key"
    );
    // A second save to the same (now existing) path fails closed without
    // overwriting, and without consuming the revealed key.
    assert_eq!(
        super::save_revealed_recovery_key(Some(&revealed), 7, Some(path)),
        Some(false)
    );
    assert_eq!(
        super::save_revealed_recovery_key(Some(&revealed), 7, None),
        Some(false)
    );
    assert_eq!(revealed.key.expose_secret(), "synthetic-actor-held-key");
}

#[test]
fn stale_save_is_rejected_without_writing() {
    let dir = tempdir().expect("tempdir");
    let path = dir.path().join("stale.txt");

    assert_eq!(
        super::save_revealed_recovery_key(Some(&revealed_key(7)), 8, Some(path.clone())),
        None
    );
    assert_eq!(
        super::save_revealed_recovery_key(None, 7, Some(path.clone())),
        None
    );
    assert!(!path.exists());
}

#[tokio::test]
async fn saved_confirmation_clears_the_marker_before_dropping_the_matching_key() {
    let mut slot = Some(revealed_key(7));

    assert!(matches!(
        super::confirm_revealed_recovery_key(
            &mut slot,
            8,
            super::RecoveryKeyConfirmation::SecureBackup,
            async { panic!("a stale confirmation must not touch the marker") }
        )
        .await,
        super::RecoveryKeyConfirmOutcome::Stale
    ));
    assert!(slot.is_some(), "a stale confirmation must keep the key");

    let cleared = std::cell::Cell::new(false);
    assert!(matches!(
        super::confirm_revealed_recovery_key(
            &mut slot,
            7,
            super::RecoveryKeyConfirmation::SecureBackup,
            async {
                cleared.set(true);
                Ok(())
            }
        )
        .await,
        super::RecoveryKeyConfirmOutcome::MarkerCleared
    ));
    assert!(cleared.get(), "setup confirmation must clear the marker");
    assert!(slot.is_none(), "confirmation must drop the held key");
}

#[tokio::test]
async fn a_failed_marker_clear_keeps_the_key_and_restores_the_reveal() {
    let mut held = revealed_key(7);
    held.delivery = koushi_state::RecoveryKeyDeliveryState::Written;
    let mut slot = Some(held);

    let outcome = super::confirm_revealed_recovery_key(
        &mut slot,
        7,
        super::RecoveryKeyConfirmation::SecureBackup,
        async { Err(koushi_sdk::E2eeTrustError::SecureBackupInspectionInconclusive) },
    )
    .await;

    let super::RecoveryKeyConfirmOutcome::MarkerClearFailed { restore, .. } = outcome else {
        panic!("expected a restored reveal, got {outcome:?}");
    };
    let AppAction::SecureBackupRecoveryKeyConfirmFailed {
        reveal_request_id,
        recovery_key,
        delivery,
    } = *restore
    else {
        panic!("expected SecureBackupRecoveryKeyConfirmFailed");
    };
    assert_eq!(reveal_request_id, 7);
    assert_eq!(recovery_key.expose_secret(), "synthetic-actor-held-key");
    assert_eq!(delivery, koushi_state::RecoveryKeyDeliveryState::Written);
    assert_eq!(
        slot.as_ref().map(|held| held.key.expose_secret()),
        Some("synthetic-actor-held-key"),
        "the saved key must stay held so the user is not forced to reset it"
    );
}

#[tokio::test]
async fn passphrase_change_confirmation_drops_the_key_without_the_marker() {
    let mut held = revealed_key(11);
    held.source = super::RecoveryKeyRevealSource::PassphraseChange;
    let mut slot = Some(held);

    assert!(matches!(
        super::confirm_revealed_recovery_key(
            &mut slot,
            11,
            super::RecoveryKeyConfirmation::SecureBackup,
            async { panic!("passphrase change never owns the setup delivery marker") }
        )
        .await,
        super::RecoveryKeyConfirmOutcome::Dismissed
    ));
    assert!(slot.is_none());
}

#[test]
fn setup_success_holds_the_key_and_keeps_the_delivery_marker_pending() {
    let mut slot = None;
    let mut delivery_pending = false;

    let actions = super::hold_created_setup_recovery_key(
        &mut slot,
        &mut delivery_pending,
        7,
        "synthetic-actor-held-key",
    );

    assert!(delivery_pending, "the marker stays set until confirmation");
    let held = slot.as_ref().expect("the created key is held");
    assert_eq!(held.reveal_request_id, 7);
    assert_eq!(held.source, super::RecoveryKeyRevealSource::Setup);
    assert_eq!(held.key.expose_secret(), "synthetic-actor-held-key");
    assert!(matches!(
        actions.as_slice(),
        [
            AppAction::SecureBackupRecoveryKeyReady { request_id: 7, recovery_key },
            AppAction::SecureBackupGateChanged(
                koushi_state::SecureBackupGateState::RecoveryKeyDeliveryRequired
            ),
        ] if recovery_key.expose_secret() == "synthetic-actor-held-key"
    ));
}

/// #927 audit: a failed setup/reset must not strand the gate in
/// `CreatingBackup`, which renders no controls.
#[tokio::test]
async fn failed_setup_leaves_creating_backup_and_re_inspects() {
    let (handle, mut action_rx) = verified_actor_with_short_deadline(Duration::from_secs(30)).await;
    handle
        .send(AccountMessage::Command(
            AccountCommand::BootstrapSecureBackup {
                request_id: test_request_id(),
                request: koushi_protocol::command::SecureBackupSetupRequest {
                    passphrase: None,
                    recovery_key_destination_requested: false,
                    intent: koushi_state::SecureBackupSetupIntent::InitialSetup,
                },
            },
        ))
        .await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let mut failed = false;
    let gate_after_failure = loop {
        let remaining = deadline
            .checked_duration_since(tokio::time::Instant::now())
            .expect("setup failure projection timeout");
        let actions = tokio::time::timeout(remaining, action_rx.recv())
            .await
            .expect("setup failure projection deadline")
            .expect("account action channel");
        crate::account::test_support::route_sliding_sync_effects(&handle, &actions).await;
        let mut found = None;
        for action in actions {
            match action {
                AppAction::SecureBackupSetupFailed { .. } => failed = true,
                AppAction::SecureBackupGateChanged(gate) if failed => {
                    found = Some(gate);
                    break;
                }
                _ => {}
            }
        }
        if let Some(gate) = found {
            break gate;
        }
    };
    assert_eq!(
        gate_after_failure,
        koushi_state::SecureBackupGateState::Checking
    );
    let owners = inspect_secure_backup_owners(&handle).await;
    assert!(
        owners.inspection_pending || owners.has_inspection_task,
        "a failed setup must re-inspect the gate"
    );
    shutdown_and_ack(&handle).await;
}

#[tokio::test]
async fn session_teardown_drops_the_held_recovery_key() {
    let (handle, _action_rx) = verified_actor_with_short_deadline(Duration::from_secs(30)).await;
    assert!(
        handle
            .send(AccountMessage::SeedRevealedRecoveryKey {
                revealed: revealed_key(7),
            })
            .await
    );
    assert!(
        inspect_secure_backup_owners(&handle)
            .await
            .holds_revealed_recovery_key
    );

    handle
        .send(AccountMessage::Command(AccountCommand::Logout {
            request_id: test_request_id(),
        }))
        .await;

    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while inspect_secure_backup_owners(&handle)
        .await
        .holds_revealed_recovery_key
    {
        assert!(
            tokio::time::Instant::now() < deadline,
            "logout must drop the held recovery key"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    shutdown_and_ack(&handle).await;
}

#[test]
fn revealed_key_debug_is_redacted() {
    let debug = format!("{:?}", revealed_key(7));
    assert!(!debug.contains("synthetic-actor-held-key"), "{debug}");
}

#[test]
fn session_bootstrap_holds_the_key_and_keeps_the_delivery_marker_pending() {
    // #1049: the identity bootstrap reveals its key without a destination.
    let mut slot = None;
    let mut delivery_pending = false;

    let actions = super::hold_session_bootstrap_recovery_key(
        &mut slot,
        &mut delivery_pending,
        41,
        "synthetic-bootstrap-held-key",
    );

    assert!(delivery_pending, "the marker stays set until confirmation");
    let held = slot.as_ref().expect("the created key is held");
    assert_eq!(held.reveal_request_id, 41);
    assert_eq!(
        held.source,
        super::RecoveryKeyRevealSource::SessionBootstrap
    );
    assert!(matches!(
        actions.as_slice(),
        [AppAction::BootstrapRecoveryKeyReady { flow_id: 41, recovery_key }]
            if recovery_key.expose_secret() == "synthetic-bootstrap-held-key"
    ));
}

#[tokio::test]
async fn session_bootstrap_and_secure_backup_confirmations_never_cross() {
    let mut bootstrap = revealed_key(41);
    bootstrap.source = super::RecoveryKeyRevealSource::SessionBootstrap;
    let mut slot = Some(bootstrap);
    assert!(matches!(
        super::confirm_revealed_recovery_key(
            &mut slot,
            41,
            super::RecoveryKeyConfirmation::SecureBackup,
            async { panic!("a Secure Backup confirmation must not settle the bootstrap reveal") }
        )
        .await,
        super::RecoveryKeyConfirmOutcome::Stale
    ));
    assert!(slot.is_some());

    let mut setup_slot = Some(revealed_key(7));
    assert!(matches!(
        super::confirm_revealed_recovery_key(
            &mut setup_slot,
            7,
            super::RecoveryKeyConfirmation::SessionBootstrap,
            async { panic!("a bootstrap confirmation must not settle a setup reveal") }
        )
        .await,
        super::RecoveryKeyConfirmOutcome::Stale
    ));
    assert!(setup_slot.is_some());

    let cleared = std::cell::Cell::new(false);
    assert!(matches!(
        super::confirm_revealed_recovery_key(
            &mut slot,
            41,
            super::RecoveryKeyConfirmation::SessionBootstrap,
            async {
                cleared.set(true);
                Ok(())
            }
        )
        .await,
        super::RecoveryKeyConfirmOutcome::MarkerCleared
    ));
    assert!(
        cleared.get(),
        "bootstrap confirmation must clear the marker"
    );
    assert!(slot.is_none(), "confirmation must drop the held key");
}

#[tokio::test]
async fn a_failed_bootstrap_marker_clear_keeps_the_key_and_the_reveal() {
    let mut bootstrap = revealed_key(41);
    bootstrap.source = super::RecoveryKeyRevealSource::SessionBootstrap;
    let mut slot = Some(bootstrap);

    let outcome = super::confirm_revealed_recovery_key(
        &mut slot,
        41,
        super::RecoveryKeyConfirmation::SessionBootstrap,
        async { Err(koushi_sdk::E2eeTrustError::SecureBackupInspectionInconclusive) },
    )
    .await;

    let super::RecoveryKeyConfirmOutcome::MarkerClearFailed { restore, .. } = outcome else {
        panic!("expected a kept reveal, got {outcome:?}");
    };
    assert_eq!(
        *restore,
        AppAction::BootstrapRecoverySavedConfirmFailed { flow_id: 41 }
    );
    assert!(slot.is_some(), "the saved key must stay held");
}
