use super::{pin_event_with_retry, room_management_forbidden_recorded};
use crate::contracts::{FirstEventThenTerminalLagSource, ScriptedQaEventSource};
use crate::registry::{QaScenario, QaStage, final_tokens_for_scenario};
use crate::{
    AppState, CoreEvent, CoreFailure, OperationFailureKind, RequestId, RoomEvent, RoomFailureKind,
    RoomManagementOperationKind, RoomManagementOperationState,
};
use std::collections::VecDeque;

#[test]
fn room_management_scenario_runs_after_room_space_and_reports_private_tokens() {
    assert!(QaScenario::RoomManagement.should_run_stage(QaStage::Safety));
    assert!(QaScenario::RoomManagement.should_run_stage(QaStage::LoginSync));
    assert!(QaScenario::RoomManagement.should_run_stage(QaStage::RoomSpace));
    assert!(QaScenario::RoomManagement.should_run_stage(QaStage::RoomManagement));
    assert!(!QaScenario::RoomManagement.should_run_stage(QaStage::Timeline));
    assert!(QaScenario::RoomManagement.suppress_matrix_identifiers());

    assert_eq!(
        final_tokens_for_scenario(QaScenario::RoomManagement),
        [
            "safety=ok",
            "login_sync=ok",
            "room_space=ok",
            "room_settings=ok",
            "moderation=ok",
            "permission_guard=ok",
            "space_access_create_membership=ok",
            "space_access_target_without_permission=ok",
            "space_access_history=ok",
            "space_access_history_values=ok",
            "space_access_second_client=ok",
            "space_access_restricted_restore=ok",
            "space_access_two_parent=ok",
            "space_access=ok",
            "space_topic=ok",
            "space_add_existing=ok",
            "space_leave_children=ok",
            "restore_cleanup=ok",
        ]
    );
}

#[test]
fn room_management_forbidden_predicate_requires_matching_failed_moderation_state() {
    let request_id = RequestId {
        connection_id: koushi_protocol::ids::RuntimeConnectionId(1),
        sequence: 42,
    };
    let mut state = AppState::default();

    assert!(!room_management_forbidden_recorded(
        &state,
        request_id,
        RoomManagementOperationKind::Moderation
    ));

    state.room_management.operation = RoomManagementOperationState::Failed {
        request_id: 41,
        room_id: "!redacted:example.invalid".to_owned(),
        operation: RoomManagementOperationKind::Moderation,
        kind: OperationFailureKind::Forbidden,
    };
    assert!(!room_management_forbidden_recorded(
        &state,
        request_id,
        RoomManagementOperationKind::Moderation
    ));

    state.room_management.operation = RoomManagementOperationState::Failed {
        request_id: 42,
        room_id: "!redacted:example.invalid".to_owned(),
        operation: RoomManagementOperationKind::Moderation,
        kind: OperationFailureKind::Forbidden,
    };
    assert!(room_management_forbidden_recorded(
        &state,
        request_id,
        RoomManagementOperationKind::Moderation
    ));
}

#[test]
fn room_management_forbidden_predicate_distinguishes_the_operation() {
    let request_id = RequestId {
        connection_id: koushi_protocol::ids::RuntimeConnectionId(1),
        sequence: 42,
    };
    let mut state = AppState::default();
    state.room_management.operation = RoomManagementOperationState::Failed {
        request_id: 42,
        room_id: "!redacted:example.invalid".to_owned(),
        operation: RoomManagementOperationKind::Settings,
        kind: OperationFailureKind::Forbidden,
    };

    assert!(room_management_forbidden_recorded(
        &state,
        request_id,
        RoomManagementOperationKind::Settings
    ));
    assert!(!room_management_forbidden_recorded(
        &state,
        request_id,
        RoomManagementOperationKind::Moderation
    ));
}

fn pin_request_id(sequence: u64) -> RequestId {
    RequestId {
        connection_id: koushi_protocol::ids::RuntimeConnectionId(1),
        sequence,
    }
}

fn pin_operation_failed(request_id: RequestId, kind: RoomFailureKind) -> CoreEvent {
    CoreEvent::OperationFailed {
        request_id,
        failure: CoreFailure::RoomOperationFailed { kind },
    }
}

fn pin_completed(request_id: RequestId) -> CoreEvent {
    CoreEvent::Room(RoomEvent::PinEventCompleted {
        request_id,
        room_id: "!room:example.invalid".to_owned(),
        event_id: "$event:example.invalid".to_owned(),
    })
}

#[tokio::test]
async fn pin_event_retry_recovers_from_one_transient_operation_failed() {
    for kind in [RoomFailureKind::Network, RoomFailureKind::Sdk] {
        let mut source = ScriptedQaEventSource {
            events: VecDeque::from([
                pin_operation_failed(pin_request_id(1), kind),
                pin_completed(pin_request_id(2)),
            ]),
        };
        let mut submissions = 0_u64;

        pin_event_with_retry(
            &mut source,
            async |_source| {
                submissions += 1;
                Ok(pin_request_id(submissions))
            },
            "pin event completed",
        )
        .await
        .expect("a single transient OperationFailed must be retried");

        assert_eq!(submissions, 2);
    }
}

#[tokio::test]
async fn pin_event_retry_fails_after_second_transient_operation_failed() {
    let mut source = ScriptedQaEventSource {
        events: VecDeque::from([
            pin_operation_failed(pin_request_id(1), RoomFailureKind::Network),
            pin_operation_failed(pin_request_id(2), RoomFailureKind::Network),
        ]),
    };
    let mut submissions = 0_u64;

    let error = pin_event_with_retry(
        &mut source,
        async |_source| {
            submissions += 1;
            Ok(pin_request_id(submissions))
        },
        "pin event completed",
    )
    .await
    .expect_err("a persistent OperationFailed must fail the stage");

    assert_eq!(submissions, 2);
    assert_eq!(
        error,
        "pin event completed failed: RoomOperationFailed { kind: Network }; retry: pin event completed failed: RoomOperationFailed { kind: Network }"
    );
}

#[tokio::test]
async fn pin_event_retry_does_not_retry_permanent_operation_failed() {
    let mut source = ScriptedQaEventSource {
        events: VecDeque::from([pin_operation_failed(
            pin_request_id(1),
            RoomFailureKind::Forbidden,
        )]),
    };
    let mut submissions = 0_u64;

    let error = pin_event_with_retry(
        &mut source,
        async |_source| {
            submissions += 1;
            Ok(pin_request_id(submissions))
        },
        "pin event completed",
    )
    .await
    .expect_err("a Forbidden OperationFailed must fail immediately");

    assert_eq!(submissions, 1);
    assert_eq!(
        error,
        "pin event completed failed: RoomOperationFailed { kind: Forbidden }"
    );
}

#[tokio::test(start_paused = true)]
async fn pin_event_retry_does_not_retry_a_lagged_stream() {
    let mut source = FirstEventThenTerminalLagSource {
        first_event: None,
        snapshot: AppState::default(),
        skipped: 7,
    };
    let mut submissions = 0_u64;

    let error = pin_event_with_retry(
        &mut source,
        async |_source| {
            submissions += 1;
            Ok(pin_request_id(submissions))
        },
        "pin event completed",
    )
    .await
    .expect_err("a lagged event stream must fail the stage");

    assert_eq!(submissions, 1);
    assert_eq!(
        error,
        "pin event completed: event stream lagged (skipped=7)"
    );
}

#[tokio::test(start_paused = true)]
async fn pin_event_retry_does_not_retry_a_timeout() {
    let mut source = ScriptedQaEventSource {
        events: VecDeque::new(),
    };
    let mut submissions = 0_u64;

    let error = pin_event_with_retry(
        &mut source,
        async |_source| {
            submissions += 1;
            Ok(pin_request_id(submissions))
        },
        "pin event completed",
    )
    .await
    .expect_err("a timed-out pin wait must fail the stage");

    assert_eq!(submissions, 1);
    assert_eq!(
        error,
        "pin event completed: timed out waiting for RoomEvent::PinEventCompleted"
    );
}

#[tokio::test(start_paused = true)]
async fn pin_event_retry_reports_first_failure_when_retry_times_out() {
    let mut source = ScriptedQaEventSource {
        events: VecDeque::from([pin_operation_failed(
            pin_request_id(1),
            RoomFailureKind::Network,
        )]),
    };
    let mut submissions = 0_u64;

    let error = pin_event_with_retry(
        &mut source,
        async |_source| {
            submissions += 1;
            Ok(pin_request_id(submissions))
        },
        "pin event completed",
    )
    .await
    .expect_err("a retry timeout must fail the stage");

    assert_eq!(submissions, 2);
    assert_eq!(
        error,
        "pin event completed failed: RoomOperationFailed { kind: Network }; retry: pin event completed: timed out waiting for RoomEvent::PinEventCompleted"
    );
}
