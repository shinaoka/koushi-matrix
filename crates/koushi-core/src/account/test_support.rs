//! Shared cfg(test)-only AccountActor fixtures used by multiple owner suites.

use std::{sync::Arc, time::Duration};

use koushi_state::{
    AppAction, LoginRequest, SlidingSyncAdmissionSource, SlidingSyncCapabilityResult,
};
use tokio::sync::{broadcast, mpsc, oneshot};

use crate::account::actor::{AccountActor, AccountActorHandle, AccountMessage};
use crate::composer_draft_lifecycle::ComposerDraftLeaseRegistry;
use crate::link_preview::LinkPreviewContext;
use crate::store::StoreActor;
use koushi_protocol::command::AccountCommand;
use koushi_protocol::event::CoreEvent;
use koushi_protocol::ids::RequestId;
use koushi_store::CredentialStoreBackend;
use tempfile::tempdir;

pub(super) fn test_request_id() -> RequestId {
    RequestId {
        connection_id: koushi_protocol::ids::RuntimeConnectionId(1),
        sequence: 1,
    }
}

pub(super) async fn login_gated_actor() -> (AccountActorHandle, mpsc::Receiver<Vec<AppAction>>) {
    login_gated_actor_at(spawn_quarantine_password_server()).await
}

/// A session logged in through legacy Matrix SSO (no password in the session).
pub(super) async fn sso_login_gated_actor() -> (AccountActorHandle, mpsc::Receiver<Vec<AppAction>>)
{
    let homeserver = spawn_quarantine_password_server();
    let cred_dir = tempdir().expect("tempdir").keep();
    let data_dir = tempdir().expect("tempdir").keep();
    let (handle, mut action_rx, _event_rx) = spawn_actor_with_dirs(&cred_dir, &data_dir);
    handle
        .send(AccountMessage::DisableSecureBackupObserver)
        .await;
    let updates = futures_util::stream::pending();
    handle
        .send(AccountMessage::ConfigureTrustObservation {
            observation: koushi_sdk::CurrentDeviceTrustObservation {
                current: koushi_state::CurrentDeviceTrustState::Unknown,
                updates: Box::pin(updates),
            },
        })
        .await;
    handle
        .send(AccountMessage::Command(AccountCommand::StartOidcLogin {
            request_id: test_request_id(),
            homeserver,
            method: koushi_state::DelegatedAuthMethod::Sso,
            redirect_uri: "com.github.shinaoka.koushi-matrix:/auth/callback".to_owned(),
            create_account: false,
            device_display_name: None,
        }))
        .await;
    handle
        .send(AccountMessage::Command(AccountCommand::CompleteOidcLogin {
            request_id: RequestId {
                connection_id: koushi_protocol::ids::RuntimeConnectionId(1),
                sequence: 2,
            },
            callback_url:
                "com.github.shinaoka.koushi-matrix:/auth/callback?loginToken=fixture-sso-token"
                    .to_owned(),
            platform: koushi_state::DisplayPlatform::Linux,
        }))
        .await;
    while !matches!(
        recv_account_action_with_sliding_sync_effects(&handle, &mut action_rx)
            .await
            .as_slice(),
        [AppAction::LoginSucceeded { .. }]
    ) {}
    (handle, action_rx)
}

pub(super) async fn login_gated_actor_at(
    homeserver: String,
) -> (AccountActorHandle, mpsc::Receiver<Vec<AppAction>>) {
    let cred_dir = tempdir().expect("tempdir").keep();
    let data_dir = tempdir().expect("tempdir").keep();
    login_gated_actor_in(homeserver, &cred_dir, &data_dir).await
}

/// [`login_gated_actor_at`] over directories the test can reach.
pub(super) async fn login_gated_actor_in(
    homeserver: String,
    cred_dir: &std::path::Path,
    data_dir: &std::path::Path,
) -> (AccountActorHandle, mpsc::Receiver<Vec<AppAction>>) {
    let (handle, mut action_rx, _event_rx) = spawn_actor_with_dirs(cred_dir, data_dir);
    // The SDK settles its recovery state asynchronously after login; on a
    // loaded host that lands after promotion and starts a gate check and an
    // inspection mid-test (#1674). Actor tests drive Secure Backup through
    // explicit messages, so promotion never starts the SDK observer.
    handle
        .send(AccountMessage::DisableSecureBackupObserver)
        .await;
    let updates = futures_util::stream::pending();
    handle
        .send(AccountMessage::ConfigureTrustObservation {
            observation: koushi_sdk::CurrentDeviceTrustObservation {
                current: koushi_state::CurrentDeviceTrustState::Unknown,
                updates: Box::pin(updates),
            },
        })
        .await;
    handle
        .send(AccountMessage::Command(AccountCommand::LoginPassword {
            request_id: test_request_id(),
            request: LoginRequest {
                homeserver,
                username: "fixture-user".to_owned(),
                password: koushi_state::AuthSecret::new("synthetic-password"),
                device_display_name: None,
            },
            platform: koushi_state::DisplayPlatform::Linux,
        }))
        .await;
    while !matches!(
        recv_account_action_with_sliding_sync_effects(&handle, &mut action_rx)
            .await
            .as_slice(),
        [AppAction::LoginSucceeded { .. }]
    ) {}
    (handle, action_rx)
}

pub(super) async fn consume_initial_unknown_trust_projection(
    action_rx: &mut mpsc::Receiver<Vec<AppAction>>,
) {
    while !matches!(
        action_rx.recv().await.as_deref(),
        Some([AppAction::AuthoritativeDeviceTrustChanged {
            trust: koushi_state::CurrentDeviceTrustState::Unknown,
            ..
        }])
    ) {}
}

pub(super) async fn inspect_session_runtime(
    handle: &AccountActorHandle,
) -> (bool, bool, bool, bool) {
    let (response, result) = oneshot::channel();
    assert!(
        handle
            .send(AccountMessage::InspectSessionRuntime { response })
            .await
    );
    result.await.expect("runtime inspection")
}

pub(super) async fn inspect_key_upload_observer(handle: &AccountActorHandle) -> bool {
    let (response, result) = oneshot::channel();
    assert!(
        handle
            .send(AccountMessage::InspectKeyUploadObserver { response })
            .await
    );
    result.await.expect("key upload observer inspection")
}

pub(super) async fn inspect_sync_owners(handle: &AccountActorHandle) -> (bool, bool, bool) {
    let (response, result) = oneshot::channel();
    assert!(
        handle
            .send(AccountMessage::InspectSyncOwners { response })
            .await
    );
    result.await.expect("sync owner inspection")
}

pub(super) async fn inspect_secure_backup_owners(
    handle: &AccountActorHandle,
) -> crate::account::actor::SecureBackupOwnersSnapshot {
    let (response, result) = oneshot::channel();
    assert!(
        handle
            .send(AccountMessage::InspectSecureBackupOwners { response })
            .await
    );
    result.await.expect("secure backup owner inspection")
}

pub(super) async fn shutdown_and_ack(handle: &AccountActorHandle) {
    let (acknowledged, ack) = oneshot::channel();
    assert!(
        handle
            .send(AccountMessage::ShutdownWithAck { acknowledged })
            .await
    );
    ack.await.expect("account shutdown acknowledgement");
}

pub(super) async fn configure_verified_trust(handle: &AccountActorHandle) {
    let updates = futures_util::stream::pending();
    assert!(
        handle
            .send(AccountMessage::ConfigureTrustObservation {
                observation: koushi_sdk::CurrentDeviceTrustObservation {
                    current: koushi_state::CurrentDeviceTrustState::Verified,
                    updates: Box::pin(updates),
                },
            })
            .await
    );
}

pub(super) async fn acknowledge_next_verified_projection(
    handle: &AccountActorHandle,
    action_rx: &mut mpsc::Receiver<Vec<AppAction>>,
) {
    let generation = loop {
        let actions = recv_account_action_with_sliding_sync_effects(handle, action_rx).await;
        if let [
            AppAction::AuthoritativeDeviceTrustChanged {
                generation,
                transition_id,
                trust: koushi_state::CurrentDeviceTrustState::Verified,
            },
        ] = actions.as_slice()
        {
            break (*generation, *transition_id);
        }
    };
    let (generation, transition_id) = generation;
    assert!(
        handle
            .send(AccountMessage::TrustProjectionApplied {
                generation,
                transition_id,
                ready: true,
                locked: false,
            })
            .await
    );
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if inspect_session_runtime(handle).await == (true, true, true, true) {
                break;
            }
            crate::executor::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("verified runtime children should start");
}

pub(super) fn assert_no_logout_finished(action_rx: &mut mpsc::Receiver<Vec<AppAction>>) {
    while let Ok(actions) = action_rx.try_recv() {
        assert!(
            !matches!(actions.as_slice(), [AppAction::LogoutFinished]),
            "teardown acknowledged logout before close barrier"
        );
    }
}

pub(super) async fn recv_account_action_with_sliding_sync_effects(
    handle: &AccountActorHandle,
    action_rx: &mut mpsc::Receiver<Vec<AppAction>>,
) -> Vec<AppAction> {
    let actions = action_rx.recv().await.expect("account action channel");
    route_sliding_sync_effects(handle, &actions).await;
    actions
}

pub(super) async fn route_sliding_sync_effects(handle: &AccountActorHandle, actions: &[AppAction]) {
    for action in actions {
        match action {
            AppAction::SlidingSyncCapabilityCheckCompleted {
                account_epoch,
                request_id,
                result,
            } => {
                let source = match result {
                    SlidingSyncCapabilityResult::Supported { .. } => {
                        Some(SlidingSyncAdmissionSource::Network)
                    }
                    SlidingSyncCapabilityResult::Unreachable
                    | SlidingSyncCapabilityResult::InvalidResponse => None,
                    SlidingSyncCapabilityResult::Unsupported => None,
                };
                if let Some(source) = source {
                    handle
                        .send(AccountMessage::ContinueSlidingSyncAdmission {
                            account_epoch: *account_epoch,
                            request_id: *request_id,
                            source,
                        })
                        .await;
                }
            }
            AppAction::SlidingSyncCapabilityRetryAccepted {
                account_epoch,
                blocked_request_id,
                request_id,
            } => {
                handle
                    .send(AccountMessage::RetrySlidingSyncCapabilityDiscovery {
                        account_epoch: *account_epoch,
                        blocked_request_id: *blocked_request_id,
                        request_id: *request_id,
                    })
                    .await;
            }
            _ => {}
        }
    }
}

pub(super) async fn recv_probe_with_sliding_sync_effects(
    handle: &AccountActorHandle,
    action_rx: &mut mpsc::Receiver<Vec<AppAction>>,
    probe_rx: &mut mpsc::UnboundedReceiver<&'static str>,
    expected: &'static str,
) {
    loop {
        tokio::select! {
            token = probe_rx.recv() => {
                if token == Some(expected) {
                    return;
                }
            }
            actions = action_rx.recv() => {
                let actions = actions.expect("account action channel");
                route_sliding_sync_effects(handle, &actions).await;
            }
        }
    }
}

/// #2304: every `/delete_devices` request body seen by the fixture servers of
/// this test process. Tests use unique Device IDs and inspect only their own.
pub(super) static DELETE_DEVICES_BODIES: std::sync::Mutex<Vec<serde_json::Value>> =
    std::sync::Mutex::new(Vec::new());

/// The recorded `/delete_devices` bodies that name `device_id`.
pub(super) fn delete_devices_bodies_naming(device_id: &str) -> Vec<serde_json::Value> {
    DELETE_DEVICES_BODIES
        .lock()
        .expect("delete_devices log")
        .iter()
        .filter(|body| {
            body["devices"]
                .as_array()
                .is_some_and(|devices| devices.iter().any(|id| id == device_id))
        })
        .cloned()
        .collect()
}

pub(super) fn spawn_quarantine_password_server() -> String {
    spawn_named_quarantine_password_server("@fixture-user:example.invalid", "FIXTUREDEVICE")
}

#[derive(Default)]
pub(super) struct KeyQueryControl {
    /// Model an existing, locally unverified cross-signing identity.
    pub(super) existing_identity: bool,
    pub(super) count: std::sync::atomic::AtomicUsize,
    pub(super) hold: std::sync::atomic::AtomicBool,
    /// Answer `/keys/query` with an undecodable body (a failed query).
    pub(super) fail: std::sync::atomic::AtomicBool,
    /// Account device-list requests (one per full current-session inspection).
    pub(super) devices_count: std::sync::atomic::AtomicUsize,
    /// Server key-backup version probes (after the inspection's identity step).
    pub(super) backup_probe_count: std::sync::atomic::AtomicUsize,
    /// Hold the key-backup version probe until cleared.
    pub(super) backup_hold: std::sync::atomic::AtomicBool,
}

pub(super) fn spawn_named_quarantine_password_server(
    user_id: &'static str,
    device_id: &'static str,
) -> String {
    spawn_named_quarantine_password_server_with_offline(user_id, device_id, None)
}

pub(super) fn spawn_named_quarantine_password_server_with_offline(
    user_id: &'static str,
    device_id: &'static str,
    offline: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
) -> String {
    spawn_named_quarantine_password_server_with_controls(
        user_id,
        device_id,
        offline,
        None,
        std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true)),
    )
}

pub(super) fn spawn_named_quarantine_password_server_with_controls(
    user_id: &'static str,
    device_id: &'static str,
    offline: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    key_query_control: Option<std::sync::Arc<KeyQueryControl>>,
    sliding_sync_supported: std::sync::Arc<std::sync::atomic::AtomicBool>,
) -> String {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let addr = listener.local_addr().expect("address");
    let identity = key_query_control
        .as_ref()
        .filter(|control| control.existing_identity)
        .map(|_| {
            matrix_sdk_test::test_json::keys_query_sets::KeyQueryResponseTemplate::new(
                user_id.try_into().expect("fixture user"),
            )
            .with_cross_signing_keys(
                vodozemac::Ed25519SecretKey::from_slice(&[1; 32]),
                vodozemac::Ed25519SecretKey::from_slice(&[2; 32]),
                vodozemac::Ed25519SecretKey::from_slice(&[3; 32]),
            )
            .build_response()
        });
    let uploaded_device_keys = std::sync::Arc::new(std::sync::Mutex::new(None));
    let uploaded_device_keys_for_server = uploaded_device_keys.clone();
    let mut login_device_id: Option<String> = None;
    std::thread::spawn(move || {
        'accept: while let Ok((mut stream, _)) = listener.accept() {
            let mut request = Vec::new();
            let mut buffer = [0_u8; 4096];
            loop {
                let count = match stream.read(&mut buffer) {
                    Ok(0) => continue 'accept,
                    Ok(count) => count,
                    Err(error)
                        if matches!(
                            error.kind(),
                            std::io::ErrorKind::ConnectionReset
                                | std::io::ErrorKind::BrokenPipe
                                | std::io::ErrorKind::UnexpectedEof
                        ) =>
                    {
                        continue 'accept;
                    }
                    Err(error) => panic!("read: {error}"),
                };
                request.extend_from_slice(&buffer[..count]);
                let text = String::from_utf8_lossy(&request);
                let Some(end) = text.find("\r\n\r\n") else {
                    continue;
                };
                let length = text
                    .lines()
                    .find_map(|line| line.strip_prefix("Content-Length: "))
                    .and_then(|value| value.parse::<usize>().ok())
                    .unwrap_or(0);
                if request.len() >= end + 4 + length {
                    break;
                }
            }
            let text = String::from_utf8_lossy(&request);
            if offline
                .as_ref()
                .is_some_and(|offline| offline.load(std::sync::atomic::Ordering::SeqCst))
            {
                continue;
            }
            if text.starts_with("POST /_matrix/client/")
                && (text.contains("/account/deactivate") || text.contains("/delete_devices"))
            {
                // UIA fixture: unauthenticated → challenge; password
                // "synthetic-password" → success; any other password → challenge.
                let request_body = text
                    .split_once("\r\n\r\n")
                    .and_then(|(_, body)| serde_json::from_str::<serde_json::Value>(body).ok())
                    .unwrap_or_default();
                if text.contains("/delete_devices") {
                    DELETE_DEVICES_BODIES
                        .lock()
                        .expect("delete_devices log")
                        .push(request_body.clone());
                }
                // A target named SSOONLY models a server whose challenge
                // offers no password-only flow. A target named DIRECT models a
                // server that accepts `/delete_devices` without UIA (e.g. an
                // SSO/token-only session).
                let sso_only = text.contains("/delete_devices") && text.contains("SSOONLY");
                let direct_no_uia = text.contains("/delete_devices") && text.contains("DIRECT");
                let accepted = direct_no_uia
                    || (!sso_only
                        && request_body["auth"]["type"] == "m.login.password"
                        && request_body["auth"]["password"] == "synthetic-password"
                        && request_body["auth"]["session"] == "fixture-uia-session");
                let (status, body) = if accepted {
                    if text.contains("/delete_devices") {
                        ("200 OK", "{}")
                    } else {
                        ("200 OK", r#"{"id_server_unbind_result":"no-support"}"#)
                    }
                } else if sso_only {
                    (
                        "401 Unauthorized",
                        r#"{"session":"fixture-uia-session","flows":[{"stages":["m.login.sso"]}],"params":{}}"#,
                    )
                } else {
                    (
                        "401 Unauthorized",
                        r#"{"session":"fixture-uia-session","flows":[{"stages":["m.login.password"]}],"params":{}}"#,
                    )
                };
                let response = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(response.as_bytes());
                continue 'accept;
            }
            let body = if text.starts_with("GET /_matrix/client/versions ") {
                let sliding_sync_supported =
                    sliding_sync_supported.load(std::sync::atomic::Ordering::SeqCst);
                format!(
                    r#"{{"versions":["v1.7"],"unstable_features":{{"org.matrix.simplified_msc3575":{sliding_sync_supported}}}}}"#
                )
            } else if text.contains("/_matrix/client/") && text.contains("login") {
                let requested_device_id = text
                    .split_once("\r\n\r\n")
                    .and_then(|(_, body)| serde_json::from_str::<serde_json::Value>(body).ok())
                    .and_then(|body| body["device_id"].as_str().map(str::to_owned))
                    .unwrap_or_else(|| device_id.to_owned());
                let body = format!(
                    r#"{{"access_token":"fixture-token","device_id":"{requested_device_id}","user_id":"{user_id}"}}"#
                );
                login_device_id = Some(requested_device_id);
                body
            } else if text.contains("/_matrix/client/") && text.contains("/keys/upload") {
                if let Some((_, request_body)) = text.split_once("\r\n\r\n")
                    && let Ok(request) = serde_json::from_str::<serde_json::Value>(request_body)
                    && !request["device_keys"].is_null()
                {
                    *uploaded_device_keys_for_server
                        .lock()
                        .expect("uploaded device keys lock") = Some(request["device_keys"].clone());
                }
                r#"{"one_time_key_counts":{}}"#.to_owned()
            } else if text.contains("/_matrix/client/") && text.contains("/keys/query") {
                if let Some(control) = key_query_control.as_ref() {
                    control
                        .count
                        .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    while control.hold.load(std::sync::atomic::Ordering::SeqCst) {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                }
                let failing = key_query_control
                    .as_ref()
                    .is_some_and(|control| control.fail.load(std::sync::atomic::Ordering::SeqCst));
                let uploaded = uploaded_device_keys_for_server
                    .lock()
                    .expect("uploaded device keys lock")
                    .clone();
                if failing {
                    "not json".to_owned()
                } else {
                    let mut response = serde_json::json!({"device_keys": {}, "failures": {}});
                    if let Some(keys) = uploaded {
                        let user = keys["user_id"].as_str().unwrap_or(user_id).to_owned();
                        let device = keys["device_id"].as_str().unwrap_or(device_id).to_owned();
                        response["device_keys"] = serde_json::json!({user: {device: keys}});
                    }
                    if let Some(identity) = identity.as_ref() {
                        // The SDK refreshes trust only for an own-user device entry.
                        if response["device_keys"].get(user_id).is_none() {
                            response["device_keys"][user_id] = serde_json::json!({});
                        }
                        response["master_keys"] = serde_json::json!(identity.master_keys);
                        response["self_signing_keys"] =
                            serde_json::json!(identity.self_signing_keys);
                        response["user_signing_keys"] =
                            serde_json::json!(identity.user_signing_keys);
                    }
                    response.to_string()
                }
            } else if text.starts_with("GET /_matrix/client/")
                && text.contains("/room_keys/version")
                && let Some(control) = key_query_control.as_ref()
            {
                control
                    .backup_probe_count
                    .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let body = r#"{"errcode":"M_NOT_FOUND","error":"No current backup version"}"#;
                if control
                    .backup_hold
                    .load(std::sync::atomic::Ordering::SeqCst)
                {
                    // Answer from a side thread so other requests keep flowing
                    // while this probe is held.
                    let control = std::sync::Arc::clone(control);
                    std::thread::spawn(move || {
                        while control
                            .backup_hold
                            .load(std::sync::atomic::Ordering::SeqCst)
                        {
                            std::thread::sleep(Duration::from_millis(5));
                        }
                        let response = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            body.len(),
                            body
                        );
                        let _ = stream.write_all(response.as_bytes());
                    });
                    continue 'accept;
                }
                body.to_owned()
            } else if text.starts_with("GET /_matrix/client/") && text.contains("/devices HTTP/1.1")
            {
                // Account device list for the current-session inspection.
                if let Some(control) = key_query_control.as_ref() {
                    control
                        .devices_count
                        .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                }
                let current_device_id = login_device_id
                    .clone()
                    .unwrap_or_else(|| device_id.to_owned());
                format!(
                    r#"{{"devices":[{{"device_id":"{current_device_id}","display_name":"Fixture"}}]}}"#
                )
            } else if text.contains("/_matrix/client/") && text.contains("/sync") {
                std::thread::sleep(Duration::from_millis(20));
                r#"{"next_batch":"batch","device_lists":{"changed":[],"left":[]},"rooms":{"invite":{},"join":{},"leave":{},"knock":{}},"to_device":{"events":[]},"presence":{"events":[]},"account_data":{"events":[]},"device_one_time_keys_count":{}}"#.to_owned()
            } else {
                r#"{"errcode":"M_NOT_FOUND","error":"not found"}"#.to_owned()
            };
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            stream.write_all(response.as_bytes()).expect("write");
        }
    });
    format!("http://{addr}")
}

const PROMOTION_LIVENESS: Duration = Duration::from_secs(60);

/// Verified-promoted actor on a homeserver whose behaviour `control` owns.
///
/// Promotion needs an existing-but-unverified cross-signing identity and an
/// SDK trust reading that is no longer `Unknown`, so both settle here before
/// the actor is handed out (#1674).
pub(super) async fn promoted_actor_with_control(
    control: Arc<KeyQueryControl>,
) -> (
    AccountActorHandle,
    mpsc::Receiver<Vec<AppAction>>,
    Arc<KeyQueryControl>,
) {
    let homeserver = spawn_named_quarantine_password_server_with_controls(
        "@fixture-user:example.invalid",
        "FIXTUREDEVICE",
        None,
        Some(Arc::clone(&control)),
        Arc::new(std::sync::atomic::AtomicBool::new(true)),
    );
    let (handle, mut action_rx) = login_gated_actor_at(homeserver).await;
    consume_initial_unknown_trust_projection(&mut action_rx).await;
    handle.send(AccountMessage::CheckCurrentDeviceTrust).await;
    crate::executor::timeout(PROMOTION_LIVENESS, async {
        loop {
            let batch = action_rx
                .recv()
                .await
                .expect("existing identity trust result");
            if batch.iter().any(|action| {
                matches!(
                    action,
                    AppAction::AuthoritativeDeviceTrustChanged {
                        trust: koushi_state::CurrentDeviceTrustState::Unverified,
                        ..
                    }
                )
            }) {
                break;
            }
        }
    })
    .await
    .expect("existing unverified identity is fetched before promotion");
    handle
        .send(AccountMessage::CurrentDeviceTrustChanged {
            generation: 2,
            trust: koushi_state::CurrentDeviceTrustState::Verified,
        })
        .await;
    acknowledge_next_verified_projection(&handle, &mut action_rx).await;
    crate::executor::timeout(PROMOTION_LIVENESS, async {
        loop {
            let (response, trust) = oneshot::channel();
            assert!(
                handle
                    .send(AccountMessage::InspectSdkDeviceTrust { response })
                    .await
            );
            if trust.await.expect("SDK trust probe")
                != Some(koushi_state::CurrentDeviceTrustState::Unknown)
            {
                return;
            }
            crate::executor::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("SDK device trust settles");
    (handle, action_rx, control)
}

pub(crate) fn spawn_actor_with_dirs(
    cred_dir: &std::path::Path,
    data_dir: &std::path::Path,
) -> (
    AccountActorHandle,
    mpsc::Receiver<Vec<AppAction>>,
    broadcast::Receiver<CoreEvent>,
) {
    spawn_actor_with_dirs_and_registry(
        cred_dir,
        data_dir,
        Arc::new(ComposerDraftLeaseRegistry::new()),
    )
}

pub(super) fn spawn_actor_with_dirs_and_registry(
    cred_dir: &std::path::Path,
    data_dir: &std::path::Path,
    composer_draft_leases: Arc<ComposerDraftLeaseRegistry>,
) -> (
    AccountActorHandle,
    mpsc::Receiver<Vec<AppAction>>,
    broadcast::Receiver<CoreEvent>,
) {
    let store = StoreActor::with_backend(
        CredentialStoreBackend::FileDir(koushi_store::FileCredentialStore::new(cred_dir)),
        data_dir,
    );
    let (action_tx, action_rx) = mpsc::channel(16);
    let (event_tx, event_rx) = broadcast::channel(16);
    let handle = AccountActor::spawn(
        store,
        action_tx,
        event_tx,
        LinkPreviewContext::default(),
        composer_draft_leases,
    );
    (handle, action_rx, event_rx)
}

/// Like [`spawn_actor_with_dirs_and_registry`], also returning the AppState
/// snapshot sender so a test can publish reducer state the actor reads (#2560).
pub(super) fn spawn_actor_with_dirs_registry_and_snapshot(
    cred_dir: &std::path::Path,
    data_dir: &std::path::Path,
    composer_draft_leases: Arc<ComposerDraftLeaseRegistry>,
) -> (
    AccountActorHandle,
    mpsc::Receiver<Vec<AppAction>>,
    broadcast::Receiver<CoreEvent>,
    tokio::sync::watch::Sender<koushi_protocol::state_update::VersionedAppStateSnapshot>,
) {
    let store = StoreActor::with_backend(
        CredentialStoreBackend::FileDir(koushi_store::FileCredentialStore::new(cred_dir)),
        data_dir,
    );
    let (action_tx, action_rx) = mpsc::channel(16);
    let (event_tx, event_rx) = broadcast::channel(16);
    let (snapshot_tx, snapshot_rx) =
        tokio::sync::watch::channel(koushi_protocol::state_update::VersionedAppStateSnapshot {
            generation: 0,
            state: koushi_state::AppState::default(),
        });
    let handle = AccountActor::spawn_with_diagnostics_and_native_artifacts(
        store,
        action_tx,
        event_tx,
        LinkPreviewContext::default(),
        composer_draft_leases,
        true,
        crate::SlidingSyncDiagnostics::default(),
        Arc::new(crate::native_artifact::RejectingNativeArtifactPort),
        crate::account_work::AccountWorkScheduler::default(),
        snapshot_rx,
    );
    (handle, action_rx, event_rx, snapshot_tx)
}

/// Like [`spawn_actor_with_dirs`], with a caller-owned native artifact port.
pub(crate) fn spawn_actor_with_native_artifacts(
    cred_dir: &std::path::Path,
    data_dir: &std::path::Path,
    native_artifacts: Arc<dyn crate::native_artifact::NativeArtifactPort>,
) -> (
    AccountActorHandle,
    mpsc::Receiver<Vec<AppAction>>,
    broadcast::Receiver<CoreEvent>,
) {
    let store = StoreActor::with_backend(
        CredentialStoreBackend::FileDir(koushi_store::FileCredentialStore::new(cred_dir)),
        data_dir,
    );
    let (action_tx, action_rx) = mpsc::channel(16);
    let (event_tx, event_rx) = broadcast::channel(16);
    let (_snapshot_tx, snapshot_rx) =
        tokio::sync::watch::channel(koushi_protocol::state_update::VersionedAppStateSnapshot {
            generation: 0,
            state: koushi_state::AppState::default(),
        });
    let handle = AccountActor::spawn_with_diagnostics_and_native_artifacts(
        store,
        action_tx,
        event_tx,
        LinkPreviewContext::default(),
        Arc::new(ComposerDraftLeaseRegistry::new()),
        true,
        crate::SlidingSyncDiagnostics::default(),
        native_artifacts,
        crate::account_work::AccountWorkScheduler::default(),
        snapshot_rx,
    );
    (handle, action_rx, event_rx)
}
