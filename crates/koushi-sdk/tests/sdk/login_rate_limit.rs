//! A rate-limited password login must reach the caller as a typed failure
//! instead of a silent SDK retry loop (#2226). The fixture forces a server
//! refusal with a `retry_after` hint, which the stock login builder otherwise
//! sleeps through and retries.
//!
//! The assertions are the observables only: exactly one login request reached
//! the homeserver, and the caller got the server's refusal as a typed
//! `AuthFailureDetail` carrying the retry hint. Nothing here measures how long
//! the call took — a wall-clock bound on a retry loop is flaky on a loaded
//! machine and hides which of those two facts actually broke.
use koushi_sdk::PasswordLoginError;
use koushi_state::{AuthFailureTransport, AuthMatrixErrorKind, AuthSecret, LoginRequest};
use wiremock::{
    Mock, MockServer, ResponseTemplate,
    matchers::{method, path, path_regex},
};

/// The server's refusal carries a 6.5 s hint, so the typed failure must report
/// it as whole seconds (6). A retrying client would sleep through three of
/// those hints before it returned, so the count assertion below is what
/// distinguishes the fix from the retry loop.
const RETRY_AFTER_MS: u64 = 6_500;

async fn homeserver() -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/_matrix/client/versions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "versions": ["v1.11"],
            "unstable_features": {"org.matrix.simplified_msc3575": true}
        })))
        .mount(&server)
        .await;
    server
}

#[tokio::test]
async fn rate_limited_password_login_fails_typed_instead_of_retrying() {
    let server = homeserver().await;
    Mock::given(method("POST"))
        .and(path_regex("/_matrix/client/.*/login"))
        .respond_with(ResponseTemplate::new(429).set_body_json(serde_json::json!({
            "errcode": "M_LIMIT_EXCEEDED",
            "error": "Too many login attempts",
            "retry_after_ms": RETRY_AFTER_MS
        })))
        .mount(&server)
        .await;

    let request = LoginRequest {
        homeserver: server.uri(),
        username: "fixture-user".to_owned(),
        password: AuthSecret::new("synthetic-password"),
        device_display_name: None,
    };

    let outcome = koushi_sdk::login_with_password(&request).await;
    let error = outcome.expect_err("a refused login must not report success");

    let detail = match &error {
        PasswordLoginError::Auth(detail) => *detail,
        other => panic!("expected a typed auth failure, got {other:?}"),
    };
    assert_eq!(detail.transport, AuthFailureTransport::HttpResponse);
    assert_eq!(detail.http_status, Some(429));
    assert_eq!(
        detail.matrix_error_kind,
        Some(AuthMatrixErrorKind::LimitExceeded)
    );
    assert!(detail.retryable, "a rate limit is retryable later");
    let serialized = serde_json::to_value(detail).expect("typed detail serializes");
    assert_eq!(
        serialized["retryAfterSecs"], 6,
        "the typed failure must carry the server's retry hint as whole seconds: {serialized}"
    );

    let login_attempts = server
        .received_requests()
        .await
        .expect("mock server records requests")
        .iter()
        .filter(|received| received.url.path().ends_with("/login"))
        .count();
    assert_eq!(
        login_attempts, 1,
        "the refused login must reach the homeserver once, not be retried silently"
    );
}
