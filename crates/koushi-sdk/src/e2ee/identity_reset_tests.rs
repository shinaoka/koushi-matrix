//! An identity reset under OAuth waits until the user has approved it on the
//! server's page, and nothing is taken down before that.

use matrix_sdk::{config::RequestConfig, test_utils::mocks::MatrixMockServer};
use wiremock::{
    Mock, ResponseTemplate,
    matchers::{method, path_regex},
};

use super::{
    IdentityResetAuthRequest, IdentityResetOutcome, MatrixClientSession,
    MatrixIdentityResetAuthType, SessionInfo, complete_identity_reset, reset_identity,
};

const PAGE: &str = "https://account.example.invalid/reset";
const SIGNING_KEYS: &str = r"^/_matrix/client/v3/keys/device_signing/upload$";

fn approval_required() -> ResponseTemplate {
    ResponseTemplate::new(401).set_body_json(serde_json::json!({
        "session": "synthetic-session",
        "flows": [{ "stages": ["m.oauth"] }],
        "params": { "m.oauth": { "url": PAGE } },
        "msg": "Approve the reset"
    }))
}

async fn session(server: &MatrixMockServer) -> MatrixClientSession {
    let client = server
        .client_builder()
        .on_builder(|builder| builder.request_config(RequestConfig::new().disable_retry()))
        .build()
        .await;
    let info = SessionInfo {
        homeserver: server.server().uri(),
        user_id: client.user_id().expect("mock user").to_string(),
        device_id: client.device_id().expect("mock device").to_string(),
        authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
    };
    MatrixClientSession::from_client_for_testing(client, info)
}

async fn paths(server: &MatrixMockServer, wanted: &str) -> usize {
    let requests = server.server().received_requests().await.unwrap();
    requests
        .iter()
        .filter(|request| request.url.path().contains(wanted))
        .count()
}

#[tokio::test]
async fn an_oauth_reset_waits_for_the_approval_page() {
    let server = MatrixMockServer::new().await;
    server.mock_query_keys().ok().mount().await;
    server.mock_upload_keys().ok().mount().await;
    server
        .mock_upload_cross_signing_signatures()
        .ok()
        .mount()
        .await;
    Mock::given(path_regex(r"/account_data/|/room_keys/version"))
        .respond_with(ResponseTemplate::new(404).set_body_json(serde_json::json!({
            "errcode": "M_NOT_FOUND",
            "error": "Not found"
        })))
        .mount(server.server())
        .await;
    // Asked once to start, then twice more before the user has approved.
    Mock::given(method("POST"))
        .and(path_regex(SIGNING_KEYS))
        .respond_with(approval_required())
        .up_to_n_times(3)
        .with_priority(1)
        .mount(server.server())
        .await;
    Mock::given(method("POST"))
        .and(path_regex(SIGNING_KEYS))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({})))
        .with_priority(2)
        .mount(server.server())
        .await;

    let session = session(&server).await;
    let IdentityResetOutcome::AuthRequired(handle) = reset_identity(&session).await.unwrap() else {
        panic!("the server asks for approval");
    };
    assert_eq!(handle.auth_type(), MatrixIdentityResetAuthType::OAuth);
    assert_eq!(handle.approval_url().as_deref(), Some(PAGE));
    assert_eq!(
        paths(&server, "/room_keys/version").await,
        0,
        "the backup is untouched before the approval"
    );

    // The settling after the approval needs a whole server; what matters here
    // is that the wait ended because the server accepted the new keys.
    let _ =
        complete_identity_reset(&session, &handle, &IdentityResetAuthRequest::OAuthApproved).await;
    assert_eq!(paths(&server, "/keys/device_signing/upload").await, 4);
}

#[tokio::test]
async fn cancelling_ends_the_wait_for_the_approval_page() {
    let server = MatrixMockServer::new().await;
    server.mock_query_keys().ok().mount().await;
    Mock::given(method("POST"))
        .and(path_regex(SIGNING_KEYS))
        .respond_with(approval_required())
        .mount(server.server())
        .await;
    let session = session(&server).await;
    let IdentityResetOutcome::AuthRequired(handle) = reset_identity(&session).await.unwrap() else {
        panic!("the server asks for approval");
    };
    let wait = complete_identity_reset(&session, &handle, &IdentityResetAuthRequest::OAuthApproved);
    let cancel = async {
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        handle.cancel().await;
    };
    let _ = tokio::time::timeout(std::time::Duration::from_secs(20), async {
        tokio::join!(wait, cancel)
    })
    .await
    .expect("the wait ends");
    assert_eq!(paths(&server, "/room_keys/version").await, 0);
}
