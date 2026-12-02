//! #2165: a failed send never puts a Rust `Debug` rendering into the reply.

use koushi_core::{CoreFailure, TimelineFailureKind};

use super::*;

#[test]
fn the_admission_lock_is_the_documented_refusal() {
    let error = send_failure(CoreFailure::TimelineOperationFailed {
        kind: TimelineFailureKind::SecureBackupRequired,
    });
    assert_eq!(error.code, ErrorCode::NotPermitted);
    assert_eq!(error.reason.as_deref(), Some("send_not_admitted"));
    assert_eq!(
        error.message,
        "sending is unavailable until Secure Backup is ready"
    );
}

#[test]
fn a_homeserver_refusal_is_not_a_timeout_and_names_itself() {
    let error = send_failure(CoreFailure::TimelineOperationFailed {
        kind: TimelineFailureKind::Forbidden,
    });
    assert_eq!(error.code, ErrorCode::NotPermitted);
    assert_eq!(error.reason.as_deref(), Some("homeserver_refused"));
    assert!(error.message.contains("403"), "{}", error.message);
    assert!(!error.message.contains("timed out"), "{}", error.message);
}

#[test]
fn other_failures_read_as_a_sentence_without_type_names() {
    for kind in [
        TimelineFailureKind::Network,
        TimelineFailureKind::Sdk,
        TimelineFailureKind::Timeout,
        TimelineFailureKind::QueueOverflow,
    ] {
        let error = send_failure(CoreFailure::TimelineOperationFailed { kind });
        assert_eq!(error.code, ErrorCode::Internal);
        assert_eq!(error.message, "the message could not be sent");
    }
    let error = send_failure(CoreFailure::SessionRequired);
    assert_eq!(error.message, "the message could not be sent");
    for error in [
        send_failure(CoreFailure::SessionRequired),
        send_failure(CoreFailure::TimelineOperationFailed {
            kind: TimelineFailureKind::Sdk,
        }),
    ] {
        assert!(!error.message.contains('{') && !error.message.contains("Failed"));
    }
}

#[test]
fn a_refused_send_returns_at_once_with_the_permission_code() {
    use koushi_protocol::ids::{AccountKey, RequestId, RuntimeConnectionId};

    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    runtime.block_on(async {
        let (mut connection, control) = koushi_core::CoreConnection::new_for_testing(8);
        let request_id = RequestId {
            connection_id: RuntimeConnectionId(41),
            sequence: 2194,
        };
        let key = TimelineKey::room(
            AccountKey("@member1:example.invalid".to_owned()),
            "!refused:example.invalid",
        );
        control.send_event(CoreEvent::OperationFailed {
            request_id,
            failure: CoreFailure::TimelineOperationFailed {
                kind: TimelineFailureKind::Forbidden,
            },
        });
        let started = tokio::time::Instant::now();
        let error = wait_send_completed(
            &mut connection,
            request_id,
            &key,
            started + std::time::Duration::from_secs(60),
        )
        .await
        .expect_err("a refusal is not a completed send");
        assert!(started.elapsed() < std::time::Duration::from_secs(1));
        assert_eq!(error.code, ErrorCode::NotPermitted);
        assert_eq!(error.reason.as_deref(), Some("homeserver_refused"));
    });
}

#[test]
fn an_unanswered_send_times_out_with_the_timeout_code() {
    use koushi_protocol::ids::{AccountKey, RequestId, RuntimeConnectionId};

    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    runtime.block_on(async {
        let (mut connection, _control) = koushi_core::CoreConnection::new_for_testing(8);
        let request_id = RequestId {
            connection_id: RuntimeConnectionId(41),
            sequence: 2195,
        };
        let key = TimelineKey::room(
            AccountKey("@member1:example.invalid".to_owned()),
            "!silent:example.invalid",
        );
        let error = wait_send_completed(
            &mut connection,
            request_id,
            &key,
            tokio::time::Instant::now() + std::time::Duration::from_millis(50),
        )
        .await
        .expect_err("an unanswered send is not a completed send");
        assert_eq!(error.code, ErrorCode::Timeout);
        assert_eq!(error.reason.as_deref(), Some("send_unanswered"));
    });
}
