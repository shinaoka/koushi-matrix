//! Unit tests for `CoreRuntime::project_secure_backup_gate_for_testing`.
//!
//! Callers rely on the fixture hook returning only after `AccountActor` has
//! applied send admission and `AppActor` has reduced and published the
//! resulting `SecureBackupGateState` snapshot, so an immediate send cannot
//! race ahead of `send_admitted = true` and fail with `send_not_admitted`.

use super::*;
use crate::direct_operations::{DirectMessageFailure, DirectMessageRequest};

async fn ready_runtime() -> (CoreRuntime, IsolatedStores, CoreConnection) {
    let (runtime, stores) = CoreRuntime::start_isolated_with_event_capacity(64);
    let mut connection = runtime.attach();
    runtime
        .inject_actions(vec![
            AppAction::AppStarted,
            AppAction::RestoreSessionSucceeded(SessionInfo {
                homeserver: "https://example.invalid".into(),
                user_id: "@me:example.invalid".into(),
                device_id: "SYNTHETIC".into(),
                authentication_method: Default::default(),
            }),
            AppAction::CurrentDeviceTrustChanged(koushi_state::CurrentDeviceTrustState::Verified),
        ])
        .await;
    wait_for_runtime_snapshot(&mut connection, |state| {
        matches!(state.session, SessionState::Ready(_))
    })
    .await;
    (runtime, stores, connection)
}

#[tokio::test]
async fn project_secure_backup_gate_for_testing_awaits_published_snapshot() {
    let (runtime, _stores, connection) = ready_runtime().await;
    assert!(
        !connection.snapshot().conversation_access().send_admitted,
        "ready session must start with send admission closed before projection"
    );

    assert!(
        runtime
            .project_secure_backup_gate_for_testing(koushi_state::SecureBackupGateState::Ready)
            .await,
        "project_secure_backup_gate_for_testing must succeed on a live runtime"
    );

    // Immediately on return (no sleep, no poll, no yield), the published
    // snapshot must already carry the Ready gate and admit sends.
    let snapshot = connection.snapshot();
    assert_eq!(
        snapshot.secure_backup_gate,
        koushi_state::SecureBackupGateState::Ready,
        "published snapshot must carry Ready before the helper returns"
    );
    assert!(
        snapshot.conversation_access().send_admitted,
        "published snapshot must admit sends before the helper returns"
    );

    // Repeating the projection when the gate is already Ready must settle
    // cleanly without waiting for a second snapshot delta.
    let repeated = tokio::time::timeout(
        Duration::from_secs(2),
        runtime.project_secure_backup_gate_for_testing(koushi_state::SecureBackupGateState::Ready),
    )
    .await
    .expect("repeated projection must not hang");
    assert!(repeated);

    drop(connection);
    runtime.shutdown().await;
}

#[tokio::test]
async fn project_secure_backup_gate_for_testing_admits_immediate_direct_write() {
    let (runtime, _stores, connection) = ready_runtime().await;
    let react = DirectMessageRequest::React {
        room_id: "!synthetic-room:example.invalid".to_owned(),
        event_id: "$synthetic-event:example.invalid".to_owned(),
        key: "👍".to_owned(),
    };

    assert_eq!(
        connection
            .direct_message_action(react.clone())
            .await
            .expect_err("writes must be refused before Secure Backup admission is projected"),
        DirectMessageFailure::SendNotAdmitted,
    );

    assert!(
        runtime
            .project_secure_backup_gate_for_testing(koushi_state::SecureBackupGateState::Ready)
            .await
    );

    // Without waiting for any extra event, the next write must clear the
    // runtime's send-admission gate (here reaching AccountActor, which answers
    // AccountInactive because no SDK session is installed).
    let failure = connection
        .direct_message_action(react)
        .await
        .expect_err("no SDK session is installed");
    assert_ne!(
        failure,
        DirectMessageFailure::SendNotAdmitted,
        "immediate write after projection must not race send admission"
    );
    assert_eq!(failure, DirectMessageFailure::AccountInactive);

    drop(connection);
    runtime.shutdown().await;
}

#[tokio::test]
async fn project_secure_backup_gate_for_testing_does_not_hang_when_signed_out() {
    let (runtime, _stores) = CoreRuntime::start_isolated_with_event_capacity(64);
    let connection = runtime.attach();
    assert!(matches!(
        connection.snapshot().session,
        SessionState::SignedOut
    ));

    let projected = tokio::time::timeout(
        Duration::from_secs(2),
        runtime.project_secure_backup_gate_for_testing(koushi_state::SecureBackupGateState::Ready),
    )
    .await
    .expect("projection on a signed-out runtime must not hang");
    assert!(projected);
    assert!(!connection.snapshot().conversation_access().send_admitted);

    drop(connection);
    runtime.shutdown().await;
}
