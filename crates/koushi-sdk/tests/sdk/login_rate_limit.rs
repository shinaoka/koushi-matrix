//! A rate-limited password login must reach the caller as a typed failure
//! instead of a silent SDK retry loop that the caller can only see as a
//! timeout (#2226). The fixture forces a server refusal with a long
//! `retry_after_ms`, which the stock login builder otherwise sleeps through.
use std::time::{Duration, Instant};

use koushi_sdk::PasswordLoginError;
use koushi_state::{AuthFailureTransport, AuthMatrixErrorKind, AuthSecret, LoginRequest};
use wiremock::{
    Mock, MockServer, ResponseTemplate,
    matchers::{method, path, path_regex},
};

/// The retry budget must stay well below the caller's own deadline: the SDK
/// default retries for minutes when the server asks it to.
const CALLER_DEADLINE: Duration = Duration::from_secs(5);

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
async fn rate_limited_password_login_fails_typed_instead_of_retrying_to_timeout() {
    let server = homeserver().await;
    Mock::given(method("POST"))
        .and(path_regex("/_matrix/client/.*/login"))
        .respond_with(ResponseTemplate::new(429).set_body_json(serde_json::json!({
            "errcode": "M_LIMIT_EXCEEDED",
            "error": "Too many login attempts",
            "retry_after_ms": 334_000
        })))
        .mount(&server)
        .await;

    let request = LoginRequest {
        homeserver: server.uri(),
        username: "fixture-user".to_owned(),
        password: AuthSecret::new("synthetic-password"),
        device_display_name: None,
    };

    let started = Instant::now();
    let outcome = tokio::time::timeout(CALLER_DEADLINE, koushi_sdk::login_with_password(&request))
        .await
        .unwrap_or_else(|_| {
            panic!(
                "rate-limited login was still retrying after {CALLER_DEADLINE:?}: \
                 the caller only ever sees a timeout"
            )
        });
    let error = outcome.expect_err("a refused login must not report success");
    assert!(
        started.elapsed() < CALLER_DEADLINE,
        "rate-limited login took {:?}",
        started.elapsed()
    );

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
        serialized["retryAfterSecs"], 334,
        "the typed failure must carry the server's retry hint: {serialized}"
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
        "the refused login must not be retried silently"
    );
}
