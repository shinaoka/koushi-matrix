#![cfg(feature = "qa-bin")]

//! Live-Tuwunel verification harness for issue #2307 item 4
//! (`AccountCommand::SignOutOtherSessions` against a real Tuwunel server).
//!
//! Invoked by `node scripts/qa-2307-signout-other-sessions.mjs`, which starts
//! a disposable local Tuwunel binary behind a wire-recording HTTP proxy and
//! passes the proxy URL plus disposable throwaway account credentials via
//! environment variables. Kept `#[ignore]` so ordinary `cargo test` runs never
//! require a live homeserver.

use std::fs;
use std::path::Path;
use std::time::Duration;

use koushi_core::runtime::{CoreConnection, CoreRuntime};
use koushi_protocol::command::{AccountCommand, CoreCommand, SyncCommand};
use koushi_state::{
    AccountManagementOperation, AccountManagementState, AppState, AuthFailureKind, AuthSecret,
    DisplayPlatform, IdentityResetAuthRequest, LoginRequest, OtherSessionsSignOutAuth,
    OtherSessionsSignOutCapability, SecureBackupSetupState, SessionState, SyncState,
    VerificationAccountKind,
};
use matrix_sdk::Client;
use matrix_sdk::authentication::matrix::MatrixSession;
use matrix_sdk::ruma::api::client::uiaa::{
    AuthData, MatrixUserIdentifier, Password, UserIdentifier,
};
use matrix_sdk::ruma::{OwnedDeviceId, OwnedUserId};
use matrix_sdk::{SessionMeta, SessionTokens};
use serde_json::{Value, json};
use tempfile::TempDir;

const STEP_TIMEOUT: Duration = Duration::from_secs(60);

fn required_env(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("missing required env var {name}"))
}

async fn wait_for_state(
    conn: &mut CoreConnection,
    label: &str,
    predicate: impl Fn(&AppState) -> bool,
) -> AppState {
    let deadline = tokio::time::Instant::now() + STEP_TIMEOUT;
    loop {
        let snapshot = conn.snapshot();
        if predicate(&snapshot) {
            return snapshot;
        }
        tokio::time::timeout_at(deadline, conn.recv_event())
            .await
            .unwrap_or_else(|_| panic!("timed out waiting for {label}"))
            .unwrap_or_else(|error| {
                panic!("event stream failed while waiting for {label}: {error:?}")
            });
    }
}

async fn complete_new_identity_bootstrap(conn: &mut CoreConnection, password: &str) {
    let deadline = tokio::time::Instant::now() + STEP_TIMEOUT;
    loop {
        match &conn.snapshot().session {
            SessionState::AwaitingVerification { gate, .. }
                if gate.account_kind == VerificationAccountKind::NewIdentity =>
            {
                break;
            }
            SessionState::Ready(_) => return,
            SessionState::Rejecting { .. } => panic!("new identity gate rejected"),
            _ => {}
        }
        tokio::time::timeout_at(deadline, conn.recv_event())
            .await
            .expect("timed out waiting for new identity gate")
            .expect("event stream closed waiting for new identity gate");
    }

    let request_id = conn.next_request_id();
    let flow_id = request_id.sequence;
    conn.command(CoreCommand::Account(
        AccountCommand::StartSessionBootstrap {
            request_id,
            flow_id,
            auth: Some(AuthSecret::new(password.to_owned())),
            passphrase: Some(AuthSecret::new(password.to_owned())),
        },
    ))
    .await
    .expect("submit StartSessionBootstrap");

    wait_for_state(conn, "bootstrap recovery key reveal", |state| {
        if let SessionState::AwaitingVerification { gate, .. } = &state.session
            && let Some(failure) = gate.failure
        {
            panic!("new identity bootstrap failed: {failure:?}");
        }
        matches!(
            (
                &state.session,
                &state.e2ee_trust.key_management.secure_backup_setup,
            ),
            (
                SessionState::AwaitingBootstrapConfirmation {
                    flow_id: active,
                    ..
                },
                SecureBackupSetupState::RecoveryKeyReady {
                    request_id: reveal_id,
                    ..
                },
            ) if *active == flow_id && *reveal_id == flow_id
        )
    })
    .await;

    let confirm_id = conn.next_request_id();
    conn.command(CoreCommand::Account(
        AccountCommand::ConfirmSessionBootstrapSaved {
            request_id: confirm_id,
            flow_id,
        },
    ))
    .await
    .expect("submit ConfirmSessionBootstrapSaved");

    wait_for_state(conn, "SessionState::Ready after bootstrap", |state| {
        matches!(state.session, SessionState::Ready(_))
    })
    .await;
}

async fn start_sync(conn: &mut CoreConnection) {
    let request_id = conn.next_request_id();
    conn.command(CoreCommand::Sync(SyncCommand::Start { request_id }))
        .await
        .expect("submit SyncCommand::Start");

    wait_for_state(conn, "SyncState::Running", |state| {
        matches!(state.sync, SyncState::Running)
    })
    .await;
}

async fn login_password_runtime(
    homeserver: &str,
    username: &str,
    password: &str,
    device_display_name: &str,
    data_dir: &Path,
    cred_dir: &Path,
    start_sync_after: bool,
) -> (CoreRuntime, CoreConnection, String, String) {
    let runtime = CoreRuntime::start_with_data_dir_and_file_credentials(
        data_dir.to_path_buf(),
        cred_dir.to_path_buf(),
    );
    let mut conn = runtime.attach();
    let request_id = conn.next_request_id();
    conn.command(CoreCommand::Account(AccountCommand::LoginPassword {
        request_id,
        request: LoginRequest {
            homeserver: homeserver.to_owned(),
            username: username.to_owned(),
            password: AuthSecret::new(password.to_owned()),
            device_display_name: Some(device_display_name.to_owned()),
        },
        platform: DisplayPlatform::Linux,
    }))
    .await
    .expect("submit LoginPassword");

    complete_new_identity_bootstrap(&mut conn, password).await;
    let ready = conn.snapshot();
    let (user_id, device_id) = match &ready.session {
        SessionState::Ready(info) => (info.user_id.clone(), info.device_id.clone()),
        other => panic!("expected SessionState::Ready, got {other:?}"),
    };
    if start_sync_after {
        start_sync(&mut conn).await;
    }
    (runtime, conn, user_id, device_id)
}

async fn build_restored_sdk_client(
    homeserver: &str,
    user_id: &str,
    device_id: &str,
    access_token: &str,
) -> Client {
    let client = Client::builder()
        .homeserver_url(homeserver)
        .build()
        .await
        .expect("build matrix-sdk client");
    client
        .matrix_auth()
        .restore_session(
            MatrixSession {
                meta: SessionMeta {
                    user_id: OwnedUserId::try_from(user_id).expect("valid user_id"),
                    device_id: OwnedDeviceId::from(device_id),
                },
                tokens: SessionTokens {
                    access_token: access_token.to_owned(),
                    refresh_token: None,
                },
            },
            matrix_sdk_base::store::RoomLoadSettings::default(),
        )
        .await
        .expect("restore matrix-sdk client");
    client
}

async fn login_password_sdk_client(
    homeserver: &str,
    username: &str,
    password: &str,
    device_display_name: &str,
) -> (Client, String) {
    let client = Client::builder()
        .homeserver_url(homeserver)
        .build()
        .await
        .expect("build second-session matrix-sdk client");
    let response = client
        .matrix_auth()
        .login_username(username, password)
        .initial_device_display_name(device_display_name)
        .await
        .expect("second-session password login");
    (client, response.device_id.to_string())
}

async fn mint_login_token_with_password(client: &Client, user_id: &str, password: &str) -> String {
    use matrix_sdk::ruma::api::client::session::get_login_token;
    let first = client.send(get_login_token::v1::Request::new()).await;
    let uiaa = match first {
        Ok(ok) => return ok.login_token,
        Err(error) => error
            .as_uiaa_response()
            .cloned()
            .expect("expected UIAA challenge on get_login_token"),
    };
    let mut pw = Password::new(
        UserIdentifier::Matrix(MatrixUserIdentifier::new(user_id.to_owned())),
        password.to_owned(),
    );
    pw.session = uiaa.session;
    let mut req = get_login_token::v1::Request::new();
    req.auth = Some(AuthData::Password(pw));
    let response = client
        .send(req)
        .await
        .expect("get_login_token with password UIAA");
    response.login_token
}

async fn login_with_token_sdk(
    homeserver: &str,
    login_token: &str,
    device_id: Option<&str>,
    device_display_name: &str,
) -> (Client, String, String, String) {
    let client = Client::builder()
        .homeserver_url(homeserver)
        .build()
        .await
        .expect("build token-login matrix-sdk client");
    let mut builder = client
        .matrix_auth()
        .login_token(login_token)
        .initial_device_display_name(device_display_name);
    if let Some(id) = device_id {
        builder = builder.device_id(id);
    }
    let response = builder.await.expect("m.login.token login");
    let user_id = response.user_id.to_string();
    let device_id = response.device_id.to_string();
    let access_token = response.access_token;
    (client, user_id, device_id, access_token)
}

fn rewrite_saved_session_as_token(cred_dir: &Path, new_access_token: &str) {
    let mut updated = false;
    for entry in fs::read_dir(cred_dir).expect("read cred_dir") {
        let path = entry.expect("dir entry").path();
        if !path.is_file() {
            continue;
        }
        let Ok(contents) = fs::read_to_string(&path) else {
            continue;
        };
        let Ok(mut value) = serde_json::from_str::<Value>(&contents) else {
            continue;
        };
        if value.get("auth_kind").and_then(Value::as_str) == Some("password")
            && value.get("access_token").is_some()
        {
            value["authentication_method"] = Value::String("token".to_owned());
            value["access_token"] = Value::String(new_access_token.to_owned());
            fs::write(
                &path,
                serde_json::to_string(&value).expect("serialize rewritten session"),
            )
            .expect("write rewritten session");
            updated = true;
            break;
        }
    }
    assert!(
        updated,
        "expected to locate saved Matrix session file in credential dir"
    );
}

fn remove_file_named_recursively(dir: &Path, target_name: &str) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            remove_file_named_recursively(&path, target_name);
        } else if path.file_name().and_then(|n| n.to_str()) == Some(target_name) {
            let _ = fs::remove_file(path);
        }
    }
}

fn summarize_devices(state: &AppState) -> Vec<Value> {
    state
        .e2ee_trust
        .devices
        .iter()
        .map(|device| {
            json!({
                "device_id": device.device_id,
                "display_name": device.display_name,
                "is_current": device.is_current,
                "trust_level": format!("{:?}", device.trust_level),
            })
        })
        .collect()
}

fn format_sdk_error_summary(error: &matrix_sdk::HttpError) -> Value {
    let status = error
        .as_client_api_error()
        .map(|api| api.status_code.as_u16());
    let errcode = error
        .client_api_error_kind()
        .map(|kind| format!("{kind:?}"));
    let message = error.to_string();
    json!({
        "status": status,
        "errcode": errcode,
        "message": message,
    })
}

async fn post_marker(marker_url: &str, label: &str) {
    let client = reqwest_free_marker_via_tcp(marker_url, label);
    let _ = client;
}

fn reqwest_free_marker_via_tcp(marker_url: &str, label: &str) -> std::io::Result<()> {
    use std::io::{Read, Write};
    let stripped = marker_url
        .strip_prefix("http://")
        .expect("marker URL must be http://127.0.0.1:<port>");
    let mut stream = std::net::TcpStream::connect(stripped)?;
    let req = format!(
        "POST /__qa_marker/{label} HTTP/1.1\r\nHost: {stripped}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    );
    stream.write_all(req.as_bytes())?;
    let mut buf = [0u8; 256];
    let _ = stream.read(&mut buf);
    Ok(())
}

#[tokio::test]
#[ignore = "requires live local Tuwunel via scripts/qa-2307-signout-other-sessions.mjs"]
async fn live_tuwunel_signout_other_sessions() {
    let homeserver = required_env("KOUSHI_2307_HOMESERVER");
    let marker_url = required_env("KOUSHI_2307_MARKER_URL");
    let report_path = required_env("KOUSHI_2307_REPORT_PATH");

    let pw_user = required_env("KOUSHI_2307_PW_USER");
    let pw_pass = required_env("KOUSHI_2307_PW_PASSWORD");

    let uia_user = required_env("KOUSHI_2307_UIA_USER");
    let uia_pass = required_env("KOUSHI_2307_UIA_PASSWORD");

    let tok_user = required_env("KOUSHI_2307_TOK_USER");
    let tok_pass = required_env("KOUSHI_2307_TOK_PASSWORD");

    // -------------------------------------------------------------------------
    // Scenario 1: Password session -> SignOutOtherSessions with up-front password
    // -------------------------------------------------------------------------
    post_marker(&marker_url, "scenario_1_setup").await;
    let s1_dir = TempDir::new().expect("tempdir s1");
    let (s1_second_client, s1_second_device_id) =
        login_password_sdk_client(&homeserver, &pw_user, &pw_pass, "Koushi QA Session 2").await;
    let s1_before_whoami = s1_second_client
        .whoami()
        .await
        .expect("Session 2 whoami before sign-out");
    assert_eq!(
        s1_before_whoami.device_id.as_deref().map(|d| d.as_str()),
        Some(s1_second_device_id.as_str())
    );

    let (s1_runtime, mut s1_conn, s1_user_id, s1_device_id) = login_password_runtime(
        &homeserver,
        &pw_user,
        &pw_pass,
        "Koushi QA Session 1",
        &s1_dir.path().join("data"),
        &s1_dir.path().join("creds"),
        true,
    )
    .await;

    let s1_ready = wait_for_state(&mut s1_conn, "scenario 1 capability + inventory", |state| {
        state
            .account_management_capabilities
            .sign_out_other_sessions
            == OtherSessionsSignOutCapability::Enabled {
                auth: OtherSessionsSignOutAuth::Password,
            }
            && state
                .e2ee_trust
                .devices
                .iter()
                .any(|d| d.device_id == s1_second_device_id)
            && state
                .e2ee_trust
                .devices
                .iter()
                .any(|d| d.device_id == s1_device_id && d.is_current)
    })
    .await;
    let s1_inventory_before = summarize_devices(&s1_ready);

    post_marker(&marker_url, "scenario_1_sign_out_upfront_password").await;
    let s1_req_id = s1_conn.next_request_id();
    s1_conn
        .command(CoreCommand::Account(AccountCommand::SignOutOtherSessions {
            request_id: s1_req_id,
            device_ids: vec![s1_second_device_id.clone()],
            password: Some(AuthSecret::new(pw_pass.clone())),
        }))
        .await
        .expect("submit SignOutOtherSessions (scenario 1)");

    let s1_after_cmd = wait_for_state(&mut s1_conn, "scenario 1 sign-out succeeded", |state| {
        matches!(
            state.account_management,
            AccountManagementState::Succeeded {
                request_id,
                operation: AccountManagementOperation::SignOutOtherSessions,
            } if request_id == s1_req_id.sequence
        )
    })
    .await;
    assert!(matches!(
        s1_after_cmd.account_management,
        AccountManagementState::Succeeded {
            operation: AccountManagementOperation::SignOutOtherSessions,
            ..
        }
    ));

    let s1_after_refresh = wait_for_state(
        &mut s1_conn,
        "scenario 1 inventory refresh removes Session 2",
        |state| {
            !state.e2ee_trust.devices.is_empty()
                && !state
                    .e2ee_trust
                    .devices
                    .iter()
                    .any(|d| d.device_id == s1_second_device_id)
                && state
                    .e2ee_trust
                    .devices
                    .iter()
                    .any(|d| d.device_id == s1_device_id && d.is_current)
        },
    )
    .await;
    let s1_inventory_after = summarize_devices(&s1_after_refresh);

    post_marker(&marker_url, "scenario_1_second_session_observation").await;
    let s1_second_whoami_err = s1_second_client
        .whoami()
        .await
        .expect_err("Session 2 whoami must fail after SignOutOtherSessions");
    let s1_second_devices_err = s1_second_client
        .devices()
        .await
        .expect_err("Session 2 devices() must fail after SignOutOtherSessions");

    drop(s1_conn);
    s1_runtime.shutdown().await;

    // -------------------------------------------------------------------------
    // Scenario 2: Wrong password -> Forbidden; then deferred UIA -> Succeeded
    // -------------------------------------------------------------------------
    post_marker(&marker_url, "scenario_2_setup").await;
    let s2_dir = TempDir::new().expect("tempdir s2");
    let (s2_second_client, s2_second_device_id) =
        login_password_sdk_client(&homeserver, &uia_user, &uia_pass, "Koushi QA UIA Session 2")
            .await;
    s2_second_client
        .whoami()
        .await
        .expect("Scenario 2 Session 2 whoami before sign-out");

    let (s2_runtime, mut s2_conn, s2_user_id, s2_device_id) = login_password_runtime(
        &homeserver,
        &uia_user,
        &uia_pass,
        "Koushi QA UIA Session 1",
        &s2_dir.path().join("data"),
        &s2_dir.path().join("creds"),
        true,
    )
    .await;

    let s2_ready = wait_for_state(&mut s2_conn, "scenario 2 capability + inventory", |state| {
        state
            .account_management_capabilities
            .sign_out_other_sessions
            == OtherSessionsSignOutCapability::Enabled {
                auth: OtherSessionsSignOutAuth::Password,
            }
            && state
                .e2ee_trust
                .devices
                .iter()
                .any(|d| d.device_id == s2_second_device_id)
    })
    .await;
    let s2_inventory_before = summarize_devices(&s2_ready);

    // 2a: Wrong password -> AuthFailureKind::Forbidden; Session 2 stays valid.
    post_marker(&marker_url, "scenario_2a_wrong_password").await;
    let s2_wrong_id = s2_conn.next_request_id();
    s2_conn
        .command(CoreCommand::Account(AccountCommand::SignOutOtherSessions {
            request_id: s2_wrong_id,
            device_ids: vec![s2_second_device_id.clone()],
            password: Some(AuthSecret::new(format!("wrong-{uia_pass}"))),
        }))
        .await
        .expect("submit SignOutOtherSessions wrong password");

    wait_for_state(
        &mut s2_conn,
        "scenario 2a wrong password -> Forbidden",
        |state| {
            matches!(
                state.account_management,
                AccountManagementState::Failed {
                    request_id,
                    operation: AccountManagementOperation::SignOutOtherSessions,
                    kind: AuthFailureKind::Forbidden,
                } if request_id == s2_wrong_id.sequence
            )
        },
    )
    .await;
    s2_second_client
        .whoami()
        .await
        .expect("Scenario 2 Session 2 must still be valid after wrong password");

    // 2b: Deferred UIA (password: None -> AwaitingUia -> SubmitAccountManagementUia).
    post_marker(&marker_url, "scenario_2b_deferred_uia").await;
    let s2_uia_req_id = s2_conn.next_request_id();
    s2_conn
        .command(CoreCommand::Account(AccountCommand::SignOutOtherSessions {
            request_id: s2_uia_req_id,
            device_ids: vec![s2_second_device_id.clone()],
            password: None,
        }))
        .await
        .expect("submit SignOutOtherSessions without password");

    let s2_awaiting = wait_for_state(&mut s2_conn, "scenario 2b AwaitingUia", |state| {
        matches!(
            state.account_management,
            AccountManagementState::AwaitingUia {
                request_id,
                operation: AccountManagementOperation::SignOutOtherSessions,
                ..
            } if request_id == s2_uia_req_id.sequence
        )
    })
    .await;
    let flow_id = match s2_awaiting.account_management {
        AccountManagementState::AwaitingUia { flow_id, .. } => flow_id,
        other => panic!("expected AwaitingUia, got {other:?}"),
    };

    let s2_submit_uia_id = s2_conn.next_request_id();
    s2_conn
        .command(CoreCommand::Account(
            AccountCommand::SubmitAccountManagementUia {
                request_id: s2_submit_uia_id,
                flow_id,
                auth: IdentityResetAuthRequest::UiaaPassword {
                    password: AuthSecret::new(uia_pass.clone()),
                },
            },
        ))
        .await
        .expect("submit SubmitAccountManagementUia");

    wait_for_state(
        &mut s2_conn,
        "scenario 2b deferred UIA succeeded",
        |state| {
            matches!(
                state.account_management,
                AccountManagementState::Succeeded {
                    request_id,
                    operation: AccountManagementOperation::SignOutOtherSessions,
                } if request_id == flow_id
            )
        },
    )
    .await;

    let s2_after_refresh = wait_for_state(
        &mut s2_conn,
        "scenario 2b inventory refresh removes Session 2",
        |state| {
            !state.e2ee_trust.devices.is_empty()
                && !state
                    .e2ee_trust
                    .devices
                    .iter()
                    .any(|d| d.device_id == s2_second_device_id)
                && state
                    .e2ee_trust
                    .devices
                    .iter()
                    .any(|d| d.device_id == s2_device_id && d.is_current)
        },
    )
    .await;
    let s2_inventory_after = summarize_devices(&s2_after_refresh);

    post_marker(&marker_url, "scenario_2b_second_session_observation").await;
    let s2_second_whoami_err = s2_second_client
        .whoami()
        .await
        .expect_err("Scenario 2 Session 2 whoami must fail after deferred UIA sign-out");

    drop(s2_conn);
    s2_runtime.shutdown().await;

    // -------------------------------------------------------------------------
    // Scenario 3: Two independent m.login.token sessions -> NoPassword route
    // -------------------------------------------------------------------------
    post_marker(&marker_url, "scenario_3_setup").await;
    let s3_dir = TempDir::new().expect("tempdir s3");
    let s3_data_dir = s3_dir.path().join("data");
    let s3_cred_dir = s3_dir.path().join("creds");

    // Bootstrap the account's device and encrypted store once (without starting sync
    // so own_session_last_checked_at remains unset for the restored token session).
    let (s3_setup_rt, s3_setup_conn, s3_user_id, s3_token1_device_id) = login_password_runtime(
        &homeserver,
        &tok_user,
        &tok_pass,
        "Koushi QA Token Bootstrap",
        &s3_data_dir,
        &s3_cred_dir,
        false,
    )
    .await;
    drop(s3_setup_conn);
    s3_setup_rt.shutdown().await;

    // Mint two independent login tokens via POST /_matrix/client/v1/login/get_token
    // and create two independent m.login.token sessions on live Tuwunel.
    let (s3_minter_client, s3_minter_device_id) =
        login_password_sdk_client(&homeserver, &tok_user, &tok_pass, "Koushi QA Token Minter")
            .await;
    let login_token_1 =
        mint_login_token_with_password(&s3_minter_client, &s3_user_id, &tok_pass).await;
    let login_token_2 =
        mint_login_token_with_password(&s3_minter_client, &s3_user_id, &tok_pass).await;

    post_marker(&marker_url, "scenario_3_token_logins").await;
    let (_s3_tok1_sdk, _tok1_uid, tok1_dev_id, tok1_access_token) = login_with_token_sdk(
        &homeserver,
        &login_token_1,
        Some(&s3_token1_device_id),
        "Koushi QA Token Session 1",
    )
    .await;
    assert_eq!(tok1_dev_id, s3_token1_device_id);
    let (s3_tok2_client, _tok2_uid, s3_token2_device_id, s3_tok2_access_token) =
        login_with_token_sdk(
            &homeserver,
            &login_token_2,
            None,
            "Koushi QA Token Session 2",
        )
        .await;
    s3_tok2_client
        .whoami()
        .await
        .expect("Token Session 2 whoami before sign-out");
    // Verify the access token also works on a fresh restored SDK client.
    let s3_tok2_check = build_restored_sdk_client(
        &homeserver,
        &s3_user_id,
        &s3_token2_device_id,
        &s3_tok2_access_token,
    )
    .await;
    s3_tok2_check
        .whoami()
        .await
        .expect("Token Session 2 restored client whoami");

    // Persist Token Session 1's real m.login.token access token with
    // authentication_method = "token" and clear any persisted check timestamp
    // so the restored token session runs inspect_own_sessions immediately.
    rewrite_saved_session_as_token(&s3_cred_dir, &tok1_access_token);
    remove_file_named_recursively(&s3_data_dir, "check.v1.enc");
    let s3_runtime =
        CoreRuntime::start_with_data_dir_and_file_credentials(s3_data_dir, s3_cred_dir);
    let mut s3_conn = s3_runtime.attach();
    let restore_id = s3_conn.next_request_id();
    s3_conn
        .command(CoreCommand::Account(AccountCommand::RestoreLastSession {
            request_id: restore_id,
        }))
        .await
        .expect("submit RestoreLastSession for token session");

    wait_for_state(&mut s3_conn, "scenario 3 token session Ready", |state| {
        matches!(
            &state.session,
            SessionState::Ready(info)
                if info.device_id == s3_token1_device_id
                    && info.authentication_method
                        == koushi_state::SessionAuthenticationMethod::Token
        )
    })
    .await;
    start_sync(&mut s3_conn).await;

    let s3_ready = wait_for_state(
        &mut s3_conn,
        "scenario 3 NoPassword capability + inventory",
        |state| {
            state
                .account_management_capabilities
                .sign_out_other_sessions
                == OtherSessionsSignOutCapability::Enabled {
                    auth: OtherSessionsSignOutAuth::NoPassword,
                }
                && state
                    .e2ee_trust
                    .devices
                    .iter()
                    .any(|d| d.device_id == s3_token2_device_id)
                && state
                    .e2ee_trust
                    .devices
                    .iter()
                    .any(|d| d.device_id == s3_token1_device_id && d.is_current)
        },
    )
    .await;
    let s3_inventory_before = summarize_devices(&s3_ready);

    // Exercise SignOutOtherSessions from the Token (NoPassword) session.
    // Must send ONE unauthenticated /delete_devices request, NEVER emit
    // AwaitingUia, and report Forbidden when Tuwunel 2.0.0 responds with a
    // password challenge; a second command then carries the password (#2634).
    post_marker(&marker_url, "scenario_3_token_session_sign_out").await;
    let s3_signout_id = s3_conn.next_request_id();
    s3_conn
        .command(CoreCommand::Account(AccountCommand::SignOutOtherSessions {
            request_id: s3_signout_id,
            device_ids: vec![s3_token2_device_id.clone()],
            password: None,
        }))
        .await
        .expect("submit SignOutOtherSessions from token session");

    let mut saw_uia_prompt = false;
    let deadline = tokio::time::Instant::now() + STEP_TIMEOUT;
    loop {
        let snapshot = s3_conn.snapshot();
        if matches!(
            snapshot.account_management,
            AccountManagementState::AwaitingUia { .. }
        ) {
            saw_uia_prompt = true;
        }
        if matches!(
            snapshot.account_management,
            AccountManagementState::Failed {
                request_id,
                operation: AccountManagementOperation::SignOutOtherSessions,
                kind: AuthFailureKind::Forbidden,
            } if request_id == s3_signout_id.sequence
        ) {
            break;
        }
        if matches!(
            snapshot.account_management,
            AccountManagementState::Succeeded { request_id, .. } if request_id == s3_signout_id.sequence
        ) {
            panic!("unexpected Succeeded on Tuwunel 2.0.0 unauthenticated /delete_devices");
        }
        tokio::time::timeout_at(deadline, s3_conn.recv_event())
            .await
            .expect("timed out waiting for scenario 3 Forbidden outcome")
            .expect("event stream closed during scenario 3");
    }
    assert!(
        !saw_uia_prompt,
        "NoPassword token session must never enter AwaitingUia"
    );

    s3_tok2_client
        .whoami()
        .await
        .expect("Token Session 2 remains valid after the bare /delete_devices");

    post_marker(&marker_url, "scenario_3_token_session_password_retry").await;
    let s3_retry_id = s3_conn.next_request_id();
    s3_conn
        .command(CoreCommand::Account(AccountCommand::SignOutOtherSessions {
            request_id: s3_retry_id,
            device_ids: vec![s3_token2_device_id.clone()],
            password: Some(AuthSecret::new(tok_pass.clone())),
        }))
        .await
        .expect("resubmit SignOutOtherSessions with the password");
    wait_for_state(
        &mut s3_conn,
        "scenario 3 password retry Succeeded",
        |state| {
            matches!(
                state.account_management,
                AccountManagementState::Succeeded { request_id, .. }
                    if request_id == s3_retry_id.sequence
            ) && !state
                .e2ee_trust
                .devices
                .iter()
                .any(|d| d.device_id == s3_token2_device_id)
        },
    )
    .await;

    post_marker(&marker_url, "scenario_3_token_session2_observation").await;
    let s3_tok2_after = s3_tok2_client
        .whoami()
        .await
        .expect_err("Token Session 2 is signed out after the password retry");

    drop(s3_conn);
    s3_runtime.shutdown().await;

    let report = json!({
        "scenario_1_upfront_password": {
            "user_id": s1_user_id,
            "session_1_device_id": s1_device_id,
            "session_2_device_id": s1_second_device_id,
            "capability_resolved": "Enabled(Password)",
            "outcome": "Succeeded(SignOutOtherSessions)",
            "inventory_before": s1_inventory_before,
            "inventory_after": s1_inventory_after,
            "session_2_whoami_after": format_sdk_error_summary(&s1_second_whoami_err),
            "session_2_devices_after": format_sdk_error_summary(&s1_second_devices_err),
        },
        "scenario_2_wrong_password_and_deferred_uia": {
            "user_id": s2_user_id,
            "session_1_device_id": s2_device_id,
            "session_2_device_id": s2_second_device_id,
            "capability_resolved": "Enabled(Password)",
            "wrong_password_outcome": "Failed(SignOutOtherSessions, Forbidden)",
            "deferred_uia_outcome": "AwaitingUia -> SubmitAccountManagementUia -> Succeeded(SignOutOtherSessions)",
            "inventory_before": s2_inventory_before,
            "inventory_after": s2_inventory_after,
            "session_2_whoami_after": format_sdk_error_summary(&s2_second_whoami_err),
        },
        "scenario_3_token_session_no_password": {
            "user_id": s3_user_id,
            "minter_device_id": s3_minter_device_id,
            "token_session_1_device_id": s3_token1_device_id,
            "token_session_2_device_id": s3_token2_device_id,
            "session_1_authentication_method": "Token",
            "capability_resolved": "Enabled(NoPassword)",
            "saw_uia_prompt": saw_uia_prompt,
            "outcome": "Failed(SignOutOtherSessions, Forbidden) -> password retry -> Succeeded",
            "inventory_before": s3_inventory_before,
            "token_session_2_whoami_after": format_sdk_error_summary(&s3_tok2_after),
        },
    });

    fs::write(
        &report_path,
        serde_json::to_string_pretty(&report).expect("serialize report"),
    )
    .expect("write report");
}
