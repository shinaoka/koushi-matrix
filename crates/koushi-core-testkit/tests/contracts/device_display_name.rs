//! #2158: chosen device display name at sign-in (password and OIDC) with
//! platform default fallback, verified through `GET /_matrix/client/v3/devices`.

#[path = "../support/mod.rs"]
#[expect(
    clippy::duplicate_mod,
    reason = "suite aggregation preserves feature-local fixture scopes and registered helper tests"
)]
mod support;

use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    sync::{Arc, Mutex},
    time::Duration,
};

use koushi_core::runtime::{CoreConnection, CoreRuntime};
use koushi_core::{AccountCommand, CoreCommand, CoreEvent};
use koushi_protocol::event::AccountEvent;
use koushi_state::{AuthSecret, DelegatedAuthMethod, DisplayPlatform, LoginRequest, SessionState};
use support::oauth_fixture::{OAUTH_USER_ID, OauthFixture};

const PASSWORD_USER_ID: &str = "@fixture-device-name:example.invalid";

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("runtime should build")
}

struct PasswordDeviceFixture {
    homeserver: String,
    initial_names: Arc<Mutex<Vec<Option<String>>>>,
    renames: Arc<Mutex<Vec<(String, String)>>>,
}

impl PasswordDeviceFixture {
    fn start() -> Self {
        let initial_names = Arc::new(Mutex::new(Vec::<Option<String>>::new()));
        let renames = Arc::new(Mutex::new(Vec::<(String, String)>::new()));
        let device_id = Arc::new(Mutex::new("FIXTUREDEVICE".to_owned()));
        let display_name = Arc::new(Mutex::new(None::<String>));

        let initial_writer = Arc::clone(&initial_names);
        let rename_writer = Arc::clone(&renames);
        let device_writer = Arc::clone(&device_id);
        let name_writer = Arc::clone(&display_name);

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind password fixture");
        let addr = listener.local_addr().expect("password fixture addr");

        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                let initial_writer = Arc::clone(&initial_writer);
                let rename_writer = Arc::clone(&rename_writer);
                let device_writer = Arc::clone(&device_writer);
                let name_writer = Arc::clone(&name_writer);
                std::thread::spawn(move || {
                    let Some(request) = read_http_request(&mut stream) else {
                        return;
                    };
                    let mut first_line = request
                        .lines()
                        .next()
                        .unwrap_or_default()
                        .split_whitespace();
                    let method = first_line.next().unwrap_or_default();
                    let target = first_line.next().unwrap_or_default();
                    let path = target.split('?').next().unwrap_or(target);
                    let req_body = request
                        .split_once("\r\n\r\n")
                        .map(|(_, body)| body)
                        .unwrap_or("");

                    let body = if path == "/_matrix/client/versions" {
                        r#"{"versions":["v1.7"],"unstable_features":{"org.matrix.simplified_msc3575":true}}"#
                            .to_owned()
                    } else if method == "POST" && path == "/_matrix/client/v3/login" {
                        let parsed =
                            serde_json::from_str::<serde_json::Value>(req_body).unwrap_or_default();
                        let requested_name = parsed
                            .get("initial_device_display_name")
                            .and_then(|value| value.as_str())
                            .map(str::to_owned);
                        initial_writer
                            .lock()
                            .unwrap_or_else(|p| p.into_inner())
                            .push(requested_name.clone());
                        if let Some(name) = requested_name {
                            *name_writer.lock().unwrap_or_else(|p| p.into_inner()) = Some(name);
                        }
                        let id = parsed
                            .get("device_id")
                            .and_then(|value| value.as_str())
                            .map(str::to_owned)
                            .unwrap_or_else(|| "FIXTUREDEVICE".to_owned());
                        *device_writer.lock().unwrap_or_else(|p| p.into_inner()) = id.clone();
                        serde_json::json!({
                            "access_token": "synthetic-password-token",
                            "device_id": id,
                            "user_id": PASSWORD_USER_ID,
                        })
                        .to_string()
                    } else if method == "GET" && path == "/_matrix/client/v3/devices" {
                        let id = device_writer
                            .lock()
                            .unwrap_or_else(|p| p.into_inner())
                            .clone();
                        let name = name_writer
                            .lock()
                            .unwrap_or_else(|p| p.into_inner())
                            .clone();
                        serde_json::json!({
                            "devices": [{
                                "device_id": id,
                                "display_name": name,
                            }]
                        })
                        .to_string()
                    } else if method == "PUT" && path.starts_with("/_matrix/client/v3/devices/") {
                        let id = path
                            .trim_start_matches("/_matrix/client/v3/devices/")
                            .to_owned();
                        let parsed =
                            serde_json::from_str::<serde_json::Value>(req_body).unwrap_or_default();
                        let name = parsed["display_name"]
                            .as_str()
                            .unwrap_or_default()
                            .to_owned();
                        if *device_writer.lock().unwrap_or_else(|p| p.into_inner()) == id {
                            *name_writer.lock().unwrap_or_else(|p| p.into_inner()) =
                                Some(name.clone());
                        }
                        rename_writer
                            .lock()
                            .unwrap_or_else(|p| p.into_inner())
                            .push((id, name));
                        "{}".to_owned()
                    } else if path.contains("/keys/upload") {
                        r#"{"one_time_key_counts":{}}"#.to_owned()
                    } else if path.contains("/keys/query") {
                        r#"{"device_keys":{},"failures":{}}"#.to_owned()
                    } else if path.contains("/sync") {
                        r#"{"next_batch":"batch","pos":"batch","rooms":{},"lists":{},"extensions":{"to_device":{"events":[]}},"device_one_time_keys_count":{}}"#
                            .to_owned()
                    } else {
                        r#"{"errcode":"M_NOT_FOUND","error":"not found"}"#.to_owned()
                    };

                    let response = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    let _ = stream.write_all(response.as_bytes());
                    let _ = stream.flush();
                });
            }
        });

        Self {
            homeserver: format!("http://{addr}"),
            initial_names,
            renames,
        }
    }

    fn get_devices(&self) -> serde_json::Value {
        let rest = self
            .homeserver
            .strip_prefix("http://")
            .expect("http homeserver");
        let mut stream = TcpStream::connect(rest).expect("connect to fixture");
        let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
        let req = format!(
            "GET /_matrix/client/v3/devices HTTP/1.1\r\nHost: {rest}\r\nConnection: close\r\n\r\n"
        );
        stream.write_all(req.as_bytes()).expect("write GET devices");
        let mut raw = String::new();
        let _ = stream.read_to_string(&mut raw);
        let (_, body) = raw
            .split_once("\r\n\r\n")
            .expect("HTTP response body separator");
        serde_json::from_str(body.trim()).expect("devices JSON")
    }
}

fn read_http_request(stream: &mut TcpStream) -> Option<String> {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let mut buffer = Vec::new();
    let mut chunk = [0_u8; 4096];
    loop {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(count) => buffer.extend_from_slice(&chunk[..count]),
            Err(_) => break,
        }
        let text = String::from_utf8_lossy(&buffer);
        if let Some(end) = text.find("\r\n\r\n") {
            let length = text[..end]
                .lines()
                .filter_map(|line| line.split_once(':'))
                .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
                .and_then(|(_, value)| value.trim().parse::<usize>().ok())
                .unwrap_or(0);
            if buffer.len() >= end + 4 + length {
                break;
            }
        }
    }
    (!buffer.is_empty()).then(|| String::from_utf8_lossy(&buffer).into_owned())
}

async fn start_verified_runtime(
    data_dir: std::path::PathBuf,
    cred_dir: std::path::PathBuf,
) -> (CoreRuntime, CoreConnection) {
    let runtime = CoreRuntime::start_with_data_dir_and_file_credentials(data_dir, cred_dir);
    assert!(
        runtime
            .configure_trust_observation_for_testing(koushi_sdk::CurrentDeviceTrustObservation {
                current: koushi_state::CurrentDeviceTrustState::Verified,
                updates: Box::pin(futures_util::stream::pending()),
            })
            .await
    );
    let connection = runtime.attach();
    (runtime, connection)
}

async fn wait_for_ready_device_id(
    connection: &mut CoreConnection,
    expected_user_id: &str,
) -> String {
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            let state = connection.snapshot();
            if let SessionState::Ready(info) = &state.session
                && info.user_id == expected_user_id
            {
                return info.device_id.clone();
            }
            connection
                .recv_event()
                .await
                .expect("core event stream must remain open");
        }
    })
    .await
    .expect("session should reach Ready")
}

fn device_display_name_from_devices_json(
    devices_json: &serde_json::Value,
    device_id: &str,
) -> Option<String> {
    devices_json["devices"]
        .as_array()
        .expect("devices array")
        .iter()
        .find(|device| device["device_id"].as_str() == Some(device_id))
        .expect("signed-in device must appear in GET /_matrix/client/v3/devices")
        .get("display_name")
        .and_then(|value| value.as_str())
        .map(str::to_owned)
}

async fn complete_oidc_with_device_name(
    fixture: &OauthFixture,
    chosen_device_name: Option<&str>,
    platform: DisplayPlatform,
) -> String {
    let data_dir = tempfile::tempdir().expect("data dir");
    let cred_dir = tempfile::tempdir().expect("cred dir");
    let (core, mut connection) =
        start_verified_runtime(data_dir.path().to_path_buf(), cred_dir.path().to_path_buf()).await;

    let start_request_id = connection.next_request_id();
    connection
        .command(CoreCommand::Account(AccountCommand::StartOidcLogin {
            request_id: start_request_id,
            homeserver: fixture.homeserver.clone(),
            method: DelegatedAuthMethod::OAuth,
            redirect_uri: "com.github.shinaoka.koushi-matrix:/auth/callback".to_owned(),
            create_account: false,
            device_display_name: chosen_device_name.map(str::to_owned),
        }))
        .await
        .expect("submit StartOidcLogin");

    let authorization_url = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            match connection.recv_event().await.expect("core event stream") {
                CoreEvent::Account(AccountEvent::OidcAuthorizationCreated {
                    request_id,
                    authorization_url,
                    ..
                }) if request_id == start_request_id => return authorization_url,
                CoreEvent::OperationFailed {
                    request_id,
                    failure,
                } if request_id == start_request_id => {
                    panic!("StartOidcLogin failed: {failure:?}");
                }
                _ => {}
            }
        }
    })
    .await
    .expect("OidcAuthorizationCreated");

    let callback_url = fixture
        .authorize(&authorization_url)
        .expect("OAuth authorize redirect");

    let complete_request_id = connection.next_request_id();
    connection
        .command(CoreCommand::Account(AccountCommand::CompleteOidcLogin {
            request_id: complete_request_id,
            callback_url,
            platform,
        }))
        .await
        .expect("submit CompleteOidcLogin");

    let device_id = wait_for_ready_device_id(&mut connection, OAUTH_USER_ID).await;
    drop(connection);
    core.shutdown().await;
    device_id
}

#[test]
fn password_sign_in_with_chosen_device_display_name_shows_in_devices() {
    let rt = runtime();
    rt.block_on(async {
        let fixture = PasswordDeviceFixture::start();
        let data_dir = tempfile::tempdir().expect("data dir");
        let cred_dir = tempfile::tempdir().expect("cred dir");
        let (core, mut connection) =
            start_verified_runtime(data_dir.path().to_path_buf(), cred_dir.path().to_path_buf())
                .await;

        let request_id = connection.next_request_id();
        connection
            .command(CoreCommand::Account(AccountCommand::LoginPassword {
                request_id,
                request: LoginRequest {
                    homeserver: fixture.homeserver.clone(),
                    username: "fixture-device-name".to_owned(),
                    password: AuthSecret::new("synthetic-password"),
                    device_display_name: Some("  swarm:host-a:bot  ".to_owned()),
                },
                platform: DisplayPlatform::Linux,
            }))
            .await
            .expect("submit LoginPassword");

        let device_id = wait_for_ready_device_id(&mut connection, PASSWORD_USER_ID).await;
        drop(connection);
        core.shutdown().await;

        let initial_names = fixture.initial_names.lock().unwrap().clone();
        assert_eq!(
            initial_names,
            vec![Some("swarm:host-a:bot".to_owned())],
            "password login must send trimmed initial_device_display_name"
        );
        let devices = fixture.get_devices();
        assert_eq!(
            device_display_name_from_devices_json(&devices, &device_id).as_deref(),
            Some("swarm:host-a:bot"),
            "GET /_matrix/client/v3/devices must report the chosen device display name"
        );
        assert!(
            fixture.renames.lock().unwrap().is_empty(),
            "no redundant rename PUT when the homeserver honored initial_device_display_name"
        );
    });
}

#[test]
fn password_sign_in_without_chosen_name_uses_platform_default_in_devices() {
    let rt = runtime();
    rt.block_on(async {
        for input in [None, Some("   ".to_owned())] {
            let fixture = PasswordDeviceFixture::start();
            let data_dir = tempfile::tempdir().expect("data dir");
            let cred_dir = tempfile::tempdir().expect("cred dir");
            let (core, mut connection) = start_verified_runtime(
                data_dir.path().to_path_buf(),
                cred_dir.path().to_path_buf(),
            )
            .await;

            let request_id = connection.next_request_id();
            connection
                .command(CoreCommand::Account(AccountCommand::LoginPassword {
                    request_id,
                    request: LoginRequest {
                        homeserver: fixture.homeserver.clone(),
                        username: "fixture-device-name".to_owned(),
                        password: AuthSecret::new("synthetic-password"),
                        device_display_name: input.clone(),
                    },
                    platform: DisplayPlatform::Linux,
                }))
                .await
                .expect("submit LoginPassword");

            let device_id = wait_for_ready_device_id(&mut connection, PASSWORD_USER_ID).await;
            drop(connection);
            core.shutdown().await;

            let initial_names = fixture.initial_names.lock().unwrap().clone();
            assert_eq!(
                initial_names,
                vec![None],
                "absent or blank device name must not send initial_device_display_name for input {input:?}"
            );
            let devices = fixture.get_devices();
            assert_eq!(
                device_display_name_from_devices_json(&devices, &device_id).as_deref(),
                Some(DisplayPlatform::Linux.oauth_device_display_name()),
                "GET /_matrix/client/v3/devices must report the platform default for input {input:?}"
            );
        }
    });
}

#[test]
fn oidc_sign_in_with_chosen_device_display_name_shows_in_devices() {
    let rt = runtime();
    rt.block_on(async {
        // Both an initially unnamed device and a server-defaulted device ("Koushi")
        // must end up with the user-chosen device display name.
        for initial_server_name in [Some(""), Some("Koushi")] {
            let fixture = OauthFixture::start_with_initial_device_display_name(initial_server_name);
            let device_id = complete_oidc_with_device_name(
                &fixture,
                Some("  swarm:host-a:oidc  "),
                DisplayPlatform::Linux,
            )
            .await;

            let devices = fixture.get_devices();
            assert_eq!(
                device_display_name_from_devices_json(&devices, &device_id).as_deref(),
                Some("swarm:host-a:oidc"),
                "GET /_matrix/client/v3/devices must report the chosen name for initial={initial_server_name:?}"
            );
        }
    });
}

#[test]
fn oidc_sign_in_without_chosen_name_uses_platform_default_in_devices() {
    let rt = runtime();
    rt.block_on(async {
        for input in [None, Some("   ")] {
            let fixture = OauthFixture::start();
            let device_id =
                complete_oidc_with_device_name(&fixture, input, DisplayPlatform::Linux).await;

            let devices = fixture.get_devices();
            assert_eq!(
                device_display_name_from_devices_json(&devices, &device_id).as_deref(),
                Some(DisplayPlatform::Linux.oauth_device_display_name()),
                "GET /_matrix/client/v3/devices must report the platform default for input {input:?}"
            );
        }
    });
}
