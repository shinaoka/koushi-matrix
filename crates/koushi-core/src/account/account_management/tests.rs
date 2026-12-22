use std::time::Duration;

use koushi_state::{AppAction, CurrentDeviceTrustState, SessionAuthenticationMethod, SessionInfo};
use tokio::sync::{mpsc, oneshot};

use crate::account::{
    actor::AccountMessage,
    session_lifecycle::SessionInvalidationReason,
    test_support::{
        acknowledge_next_verified_projection, consume_initial_unknown_trust_projection,
        delete_devices_bodies_naming, inspect_session_runtime, login_gated_actor, shutdown_and_ack,
        sso_login_gated_actor, test_request_id,
    },
};

async fn promoted_actor_with_blocked_discovery() -> (
    crate::account::actor::AccountActorHandle,
    mpsc::Receiver<Vec<AppAction>>,
    oneshot::Sender<Option<String>>,
) {
    let (handle, mut action_rx) = login_gated_actor().await;
    consume_initial_unknown_trust_projection(&mut action_rx).await;
    let (release, result) = oneshot::channel();
    assert!(
        handle
            .send(AccountMessage::ConfigureAccountManagementDiscovery { result })
            .await
    );
    assert!(
        handle
            .send(AccountMessage::CurrentDeviceTrustChanged {
                generation: 2,
                trust: CurrentDeviceTrustState::Verified,
            })
            .await
    );
    acknowledge_next_verified_projection(&handle, &mut action_rx).await;
    (handle, action_rx, release)
}

#[tokio::test]
async fn promoted_restored_session_starts_active_account_management_discovery() {
    let (handle, mut action_rx) = login_gated_actor().await;
    consume_initial_unknown_trust_projection(&mut action_rx).await;
    assert!(
        handle
            .send(AccountMessage::CurrentDeviceTrustChanged {
                generation: 2,
                trust: CurrentDeviceTrustState::Verified,
            })
            .await
    );
    acknowledge_next_verified_projection(&handle, &mut action_rx).await;

    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if matches!(
                action_rx.recv().await.as_deref(),
                Some([
                    AppAction::ActiveSessionAccountManagementUrlResolved { .. },
                    ..
                ])
            ) {
                break;
            }
        }
    })
    .await
    .expect("promotion must discover an active-session destination without login discovery");
    let _ = handle.send(AccountMessage::Shutdown).await;
}

#[tokio::test]
async fn trust_quarantine_aborts_active_account_management_discovery() {
    let (handle, mut action_rx, release) = promoted_actor_with_blocked_discovery().await;
    assert!(
        handle
            .send(AccountMessage::CurrentDeviceTrustChanged {
                generation: 2,
                trust: CurrentDeviceTrustState::Unverified,
            })
            .await
    );
    let (generation, transition_id) = loop {
        if let Some(
            [
                AppAction::AuthoritativeDeviceTrustChanged {
                    generation,
                    transition_id,
                    trust: CurrentDeviceTrustState::Unverified,
                },
            ],
        ) = action_rx.recv().await.as_deref()
        {
            break (*generation, *transition_id);
        }
    };
    assert!(
        handle
            .send(AccountMessage::TrustProjectionApplied {
                generation,
                transition_id,
                ready: false,
                locked: false,
            })
            .await
    );
    while inspect_session_runtime(&handle).await != (true, false, false, true) {
        crate::executor::sleep(Duration::from_millis(5)).await;
    }
    assert!(
        release
            .send(Some("https://stale.example/devices".to_owned()))
            .is_err()
    );
    let _ = handle.send(AccountMessage::Shutdown).await;
}

#[tokio::test]
async fn authentication_lock_aborts_active_account_management_discovery() {
    let (handle, _action_rx, release) = promoted_actor_with_blocked_discovery().await;
    assert!(
        handle
            .send(AccountMessage::SessionInvalidated {
                reason: SessionInvalidationReason::UnknownToken { soft_logout: true },
            })
            .await
    );
    while inspect_session_runtime(&handle).await.1 {
        crate::executor::sleep(Duration::from_millis(5)).await;
    }
    assert!(
        release
            .send(Some("https://stale.example/devices".to_owned()))
            .is_err()
    );
    let _ = handle.send(AccountMessage::Shutdown).await;
}

#[tokio::test]
async fn logout_aborts_active_account_management_discovery() {
    let (handle, _action_rx, release) = promoted_actor_with_blocked_discovery().await;
    assert!(
        handle
            .send(AccountMessage::Command(
                koushi_protocol::command::AccountCommand::ChangeHomeserver {
                    request_id: test_request_id(),
                },
            ))
            .await
    );
    tokio::time::timeout(Duration::from_secs(2), async {
        while !release.is_closed() {
            crate::executor::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("logout must abort discovery");
    let _ = handle.send(AccountMessage::Shutdown).await;
}

#[tokio::test]
async fn shutdown_aborts_active_account_management_discovery() {
    let (handle, _action_rx, release) = promoted_actor_with_blocked_discovery().await;
    shutdown_and_ack(&handle).await;
    assert!(
        release
            .send(Some("https://stale.example/devices".to_owned()))
            .is_err()
    );
}

#[tokio::test]
async fn wrong_session_destination_completion_is_ignored() {
    let (handle, mut action_rx, release) = promoted_actor_with_blocked_discovery().await;
    assert!(
        handle
            .send(AccountMessage::ActiveSessionAccountManagementUrlResolved {
                generation: 2,
                info: SessionInfo {
                    homeserver: "https://other.example".to_owned(),
                    user_id: "@other:example".to_owned(),
                    device_id: "OTHER".to_owned(),
                    authentication_method: SessionAuthenticationMethod::Password,
                },
                destination: koushi_sdk::AccountManagementDestination::Present(
                    "https://stale.example/devices".to_owned(),
                ),
            })
            .await
    );
    assert!(
        tokio::time::timeout(Duration::from_millis(100), async {
            loop {
                if matches!(
                    action_rx.recv().await.as_deref(),
                    Some([
                        AppAction::ActiveSessionAccountManagementUrlResolved { .. },
                        ..
                    ])
                ) {
                    break;
                }
            }
        })
        .await
        .is_err()
    );
    drop(release);
    let _ = handle.send(AccountMessage::Shutdown).await;
}

async fn deactivate_and_collect(password: Option<&str>) -> AppAction {
    let (handle, mut action_rx) = login_gated_actor().await;
    assert!(
        handle
            .send(AccountMessage::Command(
                koushi_protocol::command::AccountCommand::DeactivateAccount {
                    request_id: koushi_protocol::ids::RequestId {
                        connection_id: koushi_protocol::ids::RuntimeConnectionId(1),
                        sequence: 77,
                    },
                    erase_data: false,
                    password: password.map(koushi_state::AuthSecret::new),
                },
            ))
            .await
    );
    let outcome = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let actions = action_rx.recv().await.expect("actor alive");
            if let Some(action) = actions.into_iter().find(|action| {
                matches!(
                    action,
                    AppAction::AccountManagementSucceeded { .. }
                        | AppAction::AccountManagementFailed { .. }
                        | AppAction::AccountManagementUiaRequired { .. }
                )
            }) {
                break action;
            }
        }
    })
    .await
    .expect("deactivation outcome");
    let _ = handle.send(AccountMessage::Shutdown).await;
    outcome
}

#[tokio::test]
async fn deactivation_with_password_answers_the_uia_challenge_once() {
    assert!(matches!(
        deactivate_and_collect(Some("synthetic-password")).await,
        AppAction::AccountManagementSucceeded {
            request_id: 77,
            operation: koushi_state::AccountManagementOperation::DeactivateAccount,
        }
    ));
}

#[tokio::test]
async fn deactivation_with_rejected_password_fails_as_forbidden() {
    assert!(matches!(
        deactivate_and_collect(Some("not-the-password")).await,
        AppAction::AccountManagementFailed {
            request_id: 77,
            operation: koushi_state::AccountManagementOperation::DeactivateAccount,
            kind: koushi_state::AuthFailureKind::Forbidden,
        }
    ));
}

#[tokio::test]
async fn deactivation_without_password_keeps_the_uia_prompt_path() {
    assert!(matches!(
        deactivate_and_collect(None).await,
        AppAction::AccountManagementUiaRequired {
            request_id: 77,
            flow_id: 77,
            ..
        }
    ));
}

/// A promoted native session whose server settled as offering no
/// destination, with a settled inventory of the given other sessions.
async fn sign_out_ready_actor(
    inventory: &[&str],
    in_flight: Option<oneshot::Sender<()>>,
) -> (
    crate::account::actor::AccountActorHandle,
    mpsc::Receiver<Vec<AppAction>>,
) {
    let (handle, mut action_rx, release) = promoted_actor_with_blocked_discovery().await;
    release.send(None).expect("discovery waiting");
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let actions = action_rx.recv().await.expect("actor alive");
            if actions.iter().any(|action| {
                matches!(
                    action,
                    AppAction::OtherSessionsSignOutAvailabilityResolved {
                        auth: Some(koushi_state::OtherSessionsSignOutAuth::Password),
                        ..
                    }
                )
            }) {
                break;
            }
        }
    })
    .await
    .expect("sign-out availability");
    assert!(
        handle
            .send(AccountMessage::SeedOwnSessionInventory {
                other_device_ids: inventory.iter().map(|id| (*id).to_owned()).collect(),
                in_flight,
            })
            .await
    );
    (handle, action_rx)
}

async fn next_account_management_outcome(
    action_rx: &mut mpsc::Receiver<Vec<AppAction>>,
) -> AppAction {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let actions = action_rx.recv().await.expect("actor alive");
            if let Some(action) = actions.into_iter().find(|action| {
                matches!(
                    action,
                    AppAction::AccountManagementSucceeded { .. }
                        | AppAction::AccountManagementFailed { .. }
                        | AppAction::AccountManagementUiaRequired { .. }
                )
            }) {
                break action;
            }
        }
    })
    .await
    .expect("sign-out outcome")
}

fn sign_out_command(device_ids: &[&str], password: Option<&str>) -> AccountMessage {
    AccountMessage::Command(
        koushi_protocol::command::AccountCommand::SignOutOtherSessions {
            request_id: koushi_protocol::ids::RequestId {
                connection_id: koushi_protocol::ids::RuntimeConnectionId(1),
                sequence: 78,
            },
            device_ids: device_ids.iter().map(|id| (*id).to_owned()).collect(),
            password: password.map(koushi_state::AuthSecret::new),
        },
    )
}

async fn sign_out_and_collect(
    inventory: &[&str],
    device_ids: &[&str],
    password: Option<&str>,
) -> AppAction {
    let (handle, mut action_rx) = sign_out_ready_actor(inventory, None).await;
    assert!(handle.send(sign_out_command(device_ids, password)).await);
    let outcome = next_account_management_outcome(&mut action_rx).await;
    let _ = handle.send(AccountMessage::Shutdown).await;
    outcome
}

fn sign_out_failed(kind: koushi_state::AuthFailureKind) -> impl Fn(&AppAction) -> bool {
    move |action| {
        matches!(
            action,
            AppAction::AccountManagementFailed {
                request_id: 78,
                operation: koushi_state::AccountManagementOperation::SignOutOtherSessions,
                kind: failed,
            } if *failed == kind
        )
    }
}

#[tokio::test]
async fn sign_out_other_sessions_with_password_answers_the_uia_challenge_once() {
    let outcome = sign_out_and_collect(
        &["PWOK1", "PWOK2"],
        &["PWOK1", "PWOK2", "PWOK1"],
        Some("synthetic-password"),
    )
    .await;
    assert!(matches!(
        outcome,
        AppAction::AccountManagementSucceeded {
            request_id: 78,
            operation: koushi_state::AccountManagementOperation::SignOutOtherSessions,
        }
    ));
    let bodies = delete_devices_bodies_naming("PWOK1");
    assert_eq!(bodies.len(), 2, "unauthenticated attempt, then one retry");
    assert!(bodies[0].get("auth").is_none());
    assert_eq!(bodies[1]["auth"]["type"], "m.login.password");
    // Duplicates are removed before the request.
    assert_eq!(bodies[1]["devices"], serde_json::json!(["PWOK1", "PWOK2"]));
}

#[tokio::test]
async fn sign_out_other_sessions_with_rejected_password_fails_as_forbidden() {
    let outcome = sign_out_and_collect(&["PWBAD1"], &["PWBAD1"], Some("not-the-password")).await;
    assert!(sign_out_failed(koushi_state::AuthFailureKind::Forbidden)(
        &outcome
    ));
    assert_eq!(delete_devices_bodies_naming("PWBAD1").len(), 2);
}

#[tokio::test]
async fn sign_out_other_sessions_without_password_keeps_the_uia_prompt_path() {
    assert!(matches!(
        sign_out_and_collect(&["NOPW1"], &["NOPW1"], None).await,
        AppAction::AccountManagementUiaRequired {
            request_id: 78,
            flow_id: 78,
            operation: koushi_state::AccountManagementOperation::SignOutOtherSessions,
        }
    ));
}

#[tokio::test]
async fn sign_out_other_sessions_never_sends_a_password_without_a_password_flow() {
    let outcome =
        sign_out_and_collect(&["SSOONLY1"], &["SSOONLY1"], Some("synthetic-password")).await;
    assert!(sign_out_failed(koushi_state::AuthFailureKind::Unsupported)(
        &outcome
    ));
    let bodies = delete_devices_bodies_naming("SSOONLY1");
    assert_eq!(bodies.len(), 1);
    assert!(bodies[0].get("auth").is_none());
}

#[tokio::test]
async fn sign_out_other_sessions_never_targets_the_current_session() {
    let (handle, mut action_rx) = sign_out_ready_actor(&["CURRENTCASE1"], None).await;
    let (response, current) = oneshot::channel();
    assert!(
        handle
            .send(AccountMessage::InspectCurrentDeviceId { response })
            .await
    );
    let current = current.await.expect("inspection").expect("active session");
    // Even an inventory that wrongly lists the current session cannot make
    // it a target.
    assert!(
        handle
            .send(AccountMessage::SeedOwnSessionInventory {
                other_device_ids: vec!["CURRENTCASE1".to_owned(), current.clone()],
                in_flight: None,
            })
            .await
    );
    assert!(
        handle
            .send(sign_out_command(
                &["CURRENTCASE1", current.as_str()],
                Some("synthetic-password"),
            ))
            .await
    );
    assert!(sign_out_failed(koushi_state::AuthFailureKind::Unsupported)(
        &next_account_management_outcome(&mut action_rx).await
    ));
    assert!(delete_devices_bodies_naming("CURRENTCASE1").is_empty());
    let _ = handle.send(AccountMessage::Shutdown).await;
}

#[tokio::test]
async fn sign_out_other_sessions_rejects_an_empty_list() {
    assert!(sign_out_failed(koushi_state::AuthFailureKind::Unsupported)(
        &sign_out_and_collect(&["EMPTYCASE1"], &[], Some("synthetic-password")).await
    ));
}

#[tokio::test]
async fn sign_out_other_sessions_rejects_a_device_outside_the_inventory() {
    let outcome = sign_out_and_collect(
        &["LISTED1"],
        &["LISTED1", "UNLISTED1"],
        Some("synthetic-password"),
    )
    .await;
    assert!(sign_out_failed(koushi_state::AuthFailureKind::Unsupported)(
        &outcome
    ));
    assert!(delete_devices_bodies_naming("LISTED1").is_empty());
}

#[tokio::test]
async fn sign_out_other_sessions_is_refused_while_a_destination_exists() {
    let (handle, mut action_rx, release) = promoted_actor_with_blocked_discovery().await;
    release
        .send(Some("https://account.example.invalid/devices".to_owned()))
        .expect("discovery waiting");
    assert!(
        handle
            .send(AccountMessage::SeedOwnSessionInventory {
                other_device_ids: vec!["DESTCASE1".to_owned()],
                in_flight: None,
            })
            .await
    );
    assert!(
        handle
            .send(sign_out_command(&["DESTCASE1"], Some("synthetic-password")))
            .await
    );
    assert!(matches!(
        next_account_management_outcome(&mut action_rx).await,
        AppAction::AccountManagementFailed {
            kind: koushi_state::AuthFailureKind::Unsupported,
            ..
        }
    ));
    assert!(delete_devices_bodies_naming("DESTCASE1").is_empty());
    let _ = handle.send(AccountMessage::Shutdown).await;
}

#[tokio::test]
async fn sign_out_uia_submission_completes_the_pending_flow() {
    let (handle, mut action_rx) = sign_out_ready_actor(&["UIASUBMIT1"], None).await;
    assert!(handle.send(sign_out_command(&["UIASUBMIT1"], None)).await);
    let AppAction::AccountManagementUiaRequired { flow_id, .. } =
        next_account_management_outcome(&mut action_rx).await
    else {
        panic!("expected a UIA prompt");
    };
    assert!(
        handle
            .send(AccountMessage::Command(
                koushi_protocol::command::AccountCommand::SubmitAccountManagementUia {
                    request_id: test_request_id(),
                    flow_id,
                    auth: koushi_state::IdentityResetAuthRequest::UiaaPassword {
                        password: koushi_state::AuthSecret::new("synthetic-password"),
                    },
                },
            ))
            .await
    );
    assert!(matches!(
        next_account_management_outcome(&mut action_rx).await,
        AppAction::AccountManagementSucceeded {
            operation: koushi_state::AccountManagementOperation::SignOutOtherSessions,
            ..
        }
    ));
    let bodies = delete_devices_bodies_naming("UIASUBMIT1");
    assert_eq!(bodies.len(), 2);
    assert_eq!(bodies[1]["auth"]["session"], "fixture-uia-session");
    let _ = handle.send(AccountMessage::Shutdown).await;
}

#[tokio::test]
async fn another_account_management_start_is_refused_while_a_uia_continuation_is_pending() {
    let (handle, mut action_rx) = sign_out_ready_actor(&["ACTORBUSY1"], None).await;
    assert!(handle.send(sign_out_command(&["ACTORBUSY1"], None)).await);
    assert!(matches!(
        next_account_management_outcome(&mut action_rx).await,
        AppAction::AccountManagementUiaRequired { .. }
    ));
    assert!(
        handle
            .send(AccountMessage::Command(
                koushi_protocol::command::AccountCommand::SignOutOtherSessions {
                    request_id: koushi_protocol::ids::RequestId {
                        connection_id: koushi_protocol::ids::RuntimeConnectionId(1),
                        sequence: 79,
                    },
                    device_ids: vec!["ACTORBUSY1".to_owned()],
                    password: None,
                },
            ))
            .await
    );
    let outcome = next_account_management_outcome(&mut action_rx).await;
    assert!(
        matches!(
            outcome,
            AppAction::AccountManagementFailed {
                request_id: 79,
                operation: koushi_state::AccountManagementOperation::SignOutOtherSessions,
                kind: koushi_state::AuthFailureKind::Unsupported,
            }
        ),
        "expected the second start to be refused while UIA is pending, got {outcome:?}"
    );
    assert_eq!(
        delete_devices_bodies_naming("ACTORBUSY1").len(),
        1,
        "a refused start must not issue a second homeserver operation"
    );
    let _ = handle.send(AccountMessage::Shutdown).await;
}

#[tokio::test]
async fn successful_sign_out_replaces_an_in_flight_own_session_check() {
    let (in_flight, aborted) = oneshot::channel();
    let (handle, mut action_rx) = sign_out_ready_actor(&["INFLIGHT1"], Some(in_flight)).await;
    let (response, generation) = oneshot::channel();
    assert!(
        handle
            .send(AccountMessage::InspectOwnSessionCheckGeneration { response })
            .await
    );
    let before = generation.await.expect("generation");

    assert!(
        handle
            .send(sign_out_command(&["INFLIGHT1"], Some("synthetic-password")))
            .await
    );
    assert!(matches!(
        next_account_management_outcome(&mut action_rx).await,
        AppAction::AccountManagementSucceeded { .. }
    ));
    // The stale check is aborted rather than left blocking the schedule, and
    // a fresh check is armed under a new generation.
    tokio::time::timeout(Duration::from_secs(5), aborted)
        .await
        .expect("stale check aborted")
        .expect_err("stale check dropped without finishing");
    let (response, generation) = oneshot::channel();
    assert!(
        handle
            .send(AccountMessage::InspectOwnSessionCheckGeneration { response })
            .await
    );
    assert!(generation.await.expect("generation") > before);
    let _ = handle.send(AccountMessage::Shutdown).await;
}

/// A promoted SSO session (no password) whose server settled as offering no
/// destination, with a settled inventory of the given other sessions.
async fn sso_sign_out_ready_actor(
    inventory: &[&str],
) -> (
    crate::account::actor::AccountActorHandle,
    mpsc::Receiver<Vec<AppAction>>,
) {
    let (handle, mut action_rx) = sso_login_gated_actor().await;
    consume_initial_unknown_trust_projection(&mut action_rx).await;
    let (release, result) = oneshot::channel();
    assert!(
        handle
            .send(AccountMessage::ConfigureAccountManagementDiscovery { result })
            .await
    );
    assert!(
        handle
            .send(AccountMessage::CurrentDeviceTrustChanged {
                generation: 2,
                trust: CurrentDeviceTrustState::Verified,
            })
            .await
    );
    acknowledge_next_verified_projection(&handle, &mut action_rx).await;
    release.send(None).expect("discovery waiting");
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let actions = action_rx.recv().await.expect("actor alive");
            if actions.iter().any(|action| {
                matches!(
                    action,
                    AppAction::OtherSessionsSignOutAvailabilityResolved {
                        auth: Some(koushi_state::OtherSessionsSignOutAuth::NoPassword),
                        ..
                    }
                )
            }) {
                break;
            }
        }
    })
    .await
    .expect("no-password sign-out availability for SSO session");
    assert!(
        handle
            .send(AccountMessage::SeedOwnSessionInventory {
                other_device_ids: inventory.iter().map(|id| (*id).to_owned()).collect(),
                in_flight: None,
            })
            .await
    );
    (handle, action_rx)
}

#[tokio::test]
async fn sso_session_signs_out_other_sessions_without_uia_prompt() {
    let (handle, mut action_rx) = sso_sign_out_ready_actor(&["DIRECT1", "DIRECT2"]).await;
    assert!(
        handle
            .send(sign_out_command(&["DIRECT1", "DIRECT2", "DIRECT1"], None))
            .await
    );
    let outcome = next_account_management_outcome(&mut action_rx).await;
    assert!(matches!(
        outcome,
        AppAction::AccountManagementSucceeded {
            request_id: 78,
            operation: koushi_state::AccountManagementOperation::SignOutOtherSessions,
        }
    ));
    let bodies = delete_devices_bodies_naming("DIRECT1");
    assert_eq!(bodies.len(), 1, "direct /delete_devices with no UIA retry");
    assert!(bodies[0].get("auth").is_none());
    assert_eq!(
        bodies[0]["devices"],
        serde_json::json!(["DIRECT1", "DIRECT2"])
    );
    let _ = handle.send(AccountMessage::Shutdown).await;
}

/// #2634: the first request is bare; a password-only challenge is reported as
/// `Forbidden` so the dialog can ask for the password. No pending UIA entry.
#[tokio::test]
async fn sso_session_reports_forbidden_when_server_asks_for_a_password() {
    let (handle, mut action_rx) = sso_sign_out_ready_actor(&["SSOPWCHALLENGE1"]).await;
    assert!(
        handle
            .send(sign_out_command(&["SSOPWCHALLENGE1"], None))
            .await
    );
    let outcome = next_account_management_outcome(&mut action_rx).await;
    assert!(
        sign_out_failed(koushi_state::AuthFailureKind::Forbidden)(&outcome),
        "expected Forbidden without AwaitingUia, got {outcome:?}"
    );
    let bodies = delete_devices_bodies_naming("SSOPWCHALLENGE1");
    assert_eq!(bodies.len(), 1);
    assert!(bodies[0].get("auth").is_none());
    let _ = handle.send(AccountMessage::Shutdown).await;
}

/// #2634 item 5: a password-less SSO account is challenged with
/// `m.login.sso` only. That is `Unsupported`, not `Forbidden`, on the first
/// request and on a repeated one, so the dialog never asks for a password.
#[tokio::test]
async fn sso_session_reports_unsupported_for_an_sso_only_challenge() {
    let (handle, mut action_rx) = sso_sign_out_ready_actor(&["SSOONLYBARE1"]).await;
    for attempt in 1..=2 {
        assert!(
            handle
                .send(sign_out_command(&["SSOONLYBARE1"], None))
                .await
        );
        let outcome = next_account_management_outcome(&mut action_rx).await;
        assert!(
            sign_out_failed(koushi_state::AuthFailureKind::Unsupported)(&outcome),
            "attempt {attempt}: expected Unsupported, got {outcome:?}"
        );
    }
    let bodies = delete_devices_bodies_naming("SSOONLYBARE1");
    assert_eq!(bodies.len(), 2, "one bare request per submission");
    assert!(bodies.iter().all(|body| body.get("auth").is_none()));
    let _ = handle.send(AccountMessage::Shutdown).await;
}

#[tokio::test]
async fn sso_session_answers_a_password_challenge_with_the_supplied_password() {
    let (handle, mut action_rx) = sso_sign_out_ready_actor(&["SSOPWANSWER1"]).await;
    assert!(
        handle
            .send(sign_out_command(
                &["SSOPWANSWER1"],
                Some("synthetic-password")
            ))
            .await
    );
    let outcome = next_account_management_outcome(&mut action_rx).await;
    assert!(
        matches!(outcome, AppAction::AccountManagementSucceeded { .. }),
        "expected success, got {outcome:?}"
    );
    let bodies = delete_devices_bodies_naming("SSOPWANSWER1");
    assert_eq!(bodies.len(), 2, "bare attempt, then one retry");
    assert!(bodies[0].get("auth").is_none());
    assert_eq!(bodies[1]["auth"]["type"], "m.login.password");
    let _ = handle.send(AccountMessage::Shutdown).await;
}
