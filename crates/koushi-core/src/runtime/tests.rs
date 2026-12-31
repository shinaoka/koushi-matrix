use super::*;
use crate::timeline::FocusedProjectionCommitted;
use std::collections::BTreeMap;

use koushi_protocol::event::{AccountEvent, RoomEvent, TimelineEvent};
mod state_copy_tests;

use koushi_state::{
    DisplaySettings, RoomSummary, RoomTags, SessionInfo, SettingsPatch, SpaceMemberEntry,
    SpaceMemberMembership, SpaceMembersProjection, UserProfile,
};

#[tokio::test]
async fn space_invite_explicit_id_search_settles_after_publishing_candidate() {
    let (runtime, _stores) = CoreRuntime::start_isolated_with_event_capacity(64);
    let mut connection = runtime.attach();
    let space_id = "!invite-space:example.invalid";
    runtime
        .inject_actions(vec![
            AppAction::AppStarted,
            AppAction::RestoreSessionSucceeded(SessionInfo {
                homeserver: "https://example.invalid".into(),
                user_id: "@me:example.invalid".into(),
                device_id: "DEVICE".into(),
                authentication_method: Default::default(),
            }),
            AppAction::CurrentDeviceTrustChanged(koushi_state::CurrentDeviceTrustState::Verified),
            AppAction::RoomListUpdated {
                rooms: vec![],
                spaces: vec![koushi_state::SpaceSummary {
                    space_id: space_id.into(),
                    raw_name: None,
                    display_name: "Invite test".into(),
                    avatar: None,
                    join_rule: None,
                    topic: None,
                    child_room_ids: vec![],
                    parent_side_child_room_ids: vec![],
                    order: None,
                }],
            },
        ])
        .await;
    wait_for_runtime_snapshot(&mut connection, |s| !s.spaces.is_empty()).await;
    let baseline = connection.versioned_snapshot().generation;
    let request_id = connection.next_request_id();
    let query = "@new-person:example.invalid";
    connection
        .command(CoreCommand::App(AppCommand::SearchInviteTargets {
            request_id,
            room_id: space_id.into(),
            query: query.into(),
        }))
        .await
        .unwrap();
    let outcome = connection
        .wait_for_request_outcome(
            OutcomeCorrelation::Request(request_id),
            RequestOutcomeExpectation::InviteWorkflow {
                request_id,
                account_key: AccountKey("@me:example.invalid".into()),
                room_id: space_id.into(),
                query: query.into(),
                closed: false,
            },
            baseline,
            tokio::time::Instant::now() + Duration::from_secs(1),
        )
        .await;
    assert!(outcome.is_ok(), "search must settle: {outcome:?}");
    assert_eq!(
        connection
            .snapshot()
            .invite_workflow
            .query
            .explicit_user_id
            .as_ref()
            .unwrap()
            .user_id,
        query
    );
    // Exercise the complete editing lifecycle, including an unchanged query and
    // reopening an existing query. Every adapter call waits for a terminal.
    for operation in 0..6 {
        let baseline = connection.versioned_snapshot().generation;
        let request_id = connection.next_request_id();
        let command = match operation {
            0 => AppCommand::SearchInviteTargets {
                request_id,
                room_id: space_id.into(),
                query: query.into(),
            },
            1 => AppCommand::OpenInviteWorkflow {
                request_id,
                room_id: space_id.into(),
            },
            2 => AppCommand::SetInviteScope {
                request_id,
                room_id: space_id.into(),
                scope: connection
                    .snapshot()
                    .invite_workflow
                    .selected_scope
                    .clone()
                    .unwrap(),
            },
            3 => AppCommand::SelectInviteTarget {
                request_id,
                room_id: space_id.into(),
                user_id: query.into(),
            },
            4 => AppCommand::RemoveInviteTarget {
                request_id,
                user_id: query.into(),
            },
            _ => AppCommand::CloseInviteWorkflow { request_id },
        };
        connection.command(CoreCommand::App(command)).await.unwrap();
        let outcome = connection
            .wait_for_request_outcome(
                OutcomeCorrelation::Request(request_id),
                RequestOutcomeExpectation::InviteWorkflow {
                    request_id,
                    account_key: AccountKey("@me:example.invalid".into()),
                    room_id: space_id.into(),
                    query: query.into(),
                    closed: operation == 5,
                },
                baseline,
                tokio::time::Instant::now() + Duration::from_secs(1),
            )
            .await;
        assert!(outcome.is_ok(), "edit {operation} must settle: {outcome:?}");
    }
    let baseline = connection.versioned_snapshot().generation;
    let request_id = connection.next_request_id();
    connection
        .command(CoreCommand::App(AppCommand::SearchInviteTargets {
            request_id,
            room_id: "!unknown:example.invalid".into(),
            query: query.into(),
        }))
        .await
        .unwrap();
    let outcome = connection
        .wait_for_request_outcome(
            OutcomeCorrelation::Request(request_id),
            RequestOutcomeExpectation::InviteWorkflow {
                request_id,
                account_key: AccountKey("@me:example.invalid".into()),
                room_id: "!unknown:example.invalid".into(),
                query: query.into(),
                closed: false,
            },
            baseline,
            tokio::time::Instant::now() + Duration::from_secs(1),
        )
        .await;
    runtime.shutdown_handle().abort();
    assert!(outcome.is_err());
    assert!(!matches!(outcome, Err(RequestOutcomeError::TimedOut)));
    assert_eq!(connection.snapshot().invite_workflow, Default::default());
}

#[test]
fn persisted_read_receipt_policy_seeds_account_runtime_before_session_spawn() {
    let mut state = AppState::default();
    state.settings.values.notifications.send_read_receipts = false;
    assert!(!initial_send_read_receipts(&state));
    state.settings.values.notifications.send_read_receipts = true;
    assert!(initial_send_read_receipts(&state));
}

fn closed_forward_space_member_entry(
    user_id: &str,
    membership: SpaceMemberMembership,
) -> SpaceMemberEntry {
    SpaceMemberEntry {
        user_id: user_id.to_owned(),
        display_name: Some("Closed forward test user".to_owned()),
        display_label: "Closed forward test user".to_owned(),
        original_display_label: "Closed forward test user".to_owned(),
        avatar_url: None,
        power_level: Some(0),
        role: koushi_state::RoomMemberRole::User,
        membership,
        child_room_ids: Vec::new(),
        invite_pending: false,
        role_options: if matches!(membership, SpaceMemberMembership::SpaceJoined) {
            vec![koushi_state::SpaceMemberRoleOption {
                power_level: 50,
                role: koushi_state::RoomMemberRole::Moderator,
                requires_confirmation: false,
            }]
        } else {
            Vec::new()
        },
    }
}

fn closed_forward_space_member_fixture(
    space_id: &str,
    generation: u64,
    user_id: &str,
    membership: SpaceMemberMembership,
) -> Vec<AppAction> {
    let entry = closed_forward_space_member_entry(user_id, membership);
    let (space_joined, space_invited, child_room_only) = match membership {
        SpaceMemberMembership::SpaceJoined => (vec![entry], Vec::new(), Vec::new()),
        SpaceMemberMembership::SpaceInvited => (Vec::new(), vec![entry], Vec::new()),
        SpaceMemberMembership::ChildRoomOnly => (Vec::new(), Vec::new(), vec![entry]),
    };
    vec![
        AppAction::AppStarted,
        AppAction::RestoreSessionSucceeded(SessionInfo {
            homeserver: "https://example.invalid".to_owned(),
            user_id: "@closed-forward-self:example.invalid".to_owned(),
            device_id: "DEVICE".to_owned(),
            authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
        }),
        AppAction::CurrentDeviceTrustChanged(koushi_state::CurrentDeviceTrustState::Verified),
        AppAction::NavigationLoaded {
            navigation: NavigationState {
                active_space_id: Some(space_id.to_owned()),
                ..NavigationState::default()
            },
        },
        AppAction::SpaceMembersLoadRequested {
            request_id: 1,
            space_id: space_id.to_owned(),
            generation,
        },
        AppAction::SpaceMembersLoaded {
            request_id: 1,
            projection: SpaceMembersProjection {
                space_id: space_id.to_owned(),
                generation,
                space_joined,
                space_invited,
                child_room_only,
                child_room_count: 0,
                complete_child_room_count: 0,
                incomplete_child_room_count: 0,
                power_levels_revision: None,
                can_edit_roles: matches!(membership, SpaceMemberMembership::SpaceJoined),
            },
        },
    ]
}

/// Deadlock watchdog for waits that must succeed: scheduler load alone must
/// never reach it.
const RUNTIME_LIVENESS: Duration = Duration::from_secs(60);

pub(super) async fn wait_for_runtime_snapshot(
    connection: &mut CoreConnection,
    predicate: impl Fn(&AppState) -> bool,
) -> AppState {
    // Content/events are the causal barrier; this timeout is only a deadlock watchdog.
    tokio::time::timeout(RUNTIME_LIVENESS, async {
        loop {
            let snapshot = connection.snapshot();
            if predicate(&snapshot) {
                return snapshot;
            }
            connection
                .next_versioned_snapshot()
                .await
                .expect("runtime snapshot stream should remain open");
        }
    })
    .await
    .expect("runtime state should reach the expected operation boundary")
}

#[tokio::test]
async fn action_batch_channel_closure_keeps_the_other_lane_alive() {
    let (actor_tx, mut actor_rx) = mpsc::channel(1);
    let (injected_tx, injected_rx) = mpsc::channel(1);
    let mut injected_rx = Some(injected_rx);
    drop(actor_tx);
    injected_tx
        .send(Vec::new())
        .await
        .expect("injected lane remains usable after actor lane closes");
    assert!(matches!(
        receive_action_batch(&mut actor_rx, &mut injected_rx)
            .await
            .expect("injected lane batch"),
        (actions, ActionBatchOrigin::TestInjected) if actions.is_empty()
    ));
    drop(injected_tx);
    assert!(
        receive_action_batch(&mut actor_rx, &mut injected_rx)
            .await
            .is_none()
    );

    let (actor_tx, mut actor_rx) = mpsc::channel(1);
    let (_injected_tx, injected_rx) = mpsc::channel(1);
    let mut injected_rx = Some(injected_rx);
    actor_tx
        .send(Vec::new())
        .await
        .expect("actor lane remains usable after injected lane closes");
    drop(actor_tx);
    assert!(matches!(
        receive_action_batch(&mut actor_rx, &mut injected_rx)
            .await
            .expect("actor lane batch"),
        (actions, ActionBatchOrigin::Actor) if actions.is_empty()
    ));
}

async fn close_account_actor_for_runtime_test(runtime: &CoreRuntime) {
    let (acknowledged_tx, acknowledged_rx) = oneshot::channel();
    assert!(
        runtime
            .account_actor_test_handle
            .send(AccountMessage::ShutdownWithAck {
                acknowledged: acknowledged_tx,
            })
            .await
    );
    acknowledged_rx
        .await
        .expect("AccountActor closed-channel test acknowledgement");
}

async fn run_closed_space_member_forwarding_case(
    membership: SpaceMemberMembership,
    command: impl FnOnce(RequestId) -> koushi_protocol::command::RoomCommand,
) -> (AppState, CoreFailure, u64) {
    let _diagnostic_lock = koushi_diagnostics::test_support::lock_async().await;
    // The post-commit navigation load reads this session's persisted view; a
    // data dir shared with concurrent test processes can replace the fixture
    // Space selection and clear its member projection.
    let (runtime, _stores) = CoreRuntime::start_isolated_with_event_capacity(64);
    let mut connection = runtime.attach();
    let space_id = "!closed-forward-space:example.invalid";
    let user_id = "@closed-forward-user:example.invalid";
    let generation = 9;

    runtime
        .inject_actions(closed_forward_space_member_fixture(
            space_id, generation, user_id, membership,
        ))
        .await;
    wait_for_runtime_snapshot(&mut connection, |snapshot| {
        snapshot.space_members.selected_space_id.as_deref() == Some(space_id)
            && snapshot.space_members.generation == generation
            && matches!(
                snapshot.space_members.operation,
                koushi_state::SpaceMembersOperationState::Idle
            )
    })
    .await;
    // Phase C publishes state before post-commit work. Queue an existing
    // test-hook mutation behind the fixture batch and await its completion
    // before deliberately closing the AccountActor transport.
    runtime
        .inject_composer_drafts_and_wait_for_testing(connection.snapshot().composer_drafts.clone())
        .await;
    // Re-apply the explicit fixture navigation after the real persisted-load
    // stage so command admission observes the intended selected Space.
    runtime
        .inject_actions(vec![AppAction::NavigationLoaded {
            navigation: NavigationState {
                active_space_id: Some(space_id.to_owned()),
                ..NavigationState::default()
            },
        }])
        .await;
    wait_for_runtime_snapshot(&mut connection, |snapshot| {
        snapshot.space_members.selected_space_id.as_deref() == Some(space_id)
            && matches!(
                snapshot.space_members.operation,
                koushi_state::SpaceMembersOperationState::Idle
            )
    })
    .await;

    close_account_actor_for_runtime_test(&runtime).await;
    let request_id = connection.next_request_id();
    connection
        .command(CoreCommand::Room(command(request_id)))
        .await
        .expect("closed-channel command should enter AppActor");

    let failure = tokio::time::timeout(RUNTIME_LIVENESS, async {
        loop {
            match connection
                .recv_event()
                .await
                .expect("runtime event stream should remain open")
            {
                CoreEvent::OperationFailed {
                    request_id: failed_request_id,
                    failure,
                } if failed_request_id == request_id => break failure,
                _ => {}
            }
        }
    })
    .await
    .expect("closed actor forwarding should emit a correlated failure");
    let final_state = wait_for_runtime_snapshot(&mut connection, |snapshot| {
        match snapshot.space_members.operation {
            koushi_state::SpaceMembersOperationState::Failed {
                request_id: failed_request_id,
                ..
            }
            | koushi_state::SpaceMembersOperationState::RoleUpdateFailed {
                request_id: failed_request_id,
                ..
            } => failed_request_id == request_id.sequence,
            _ => false,
        }
    })
    .await;

    let debug = format!("{:?}", final_state.space_members);
    let diagnostics = serde_json::to_string(&koushi_diagnostics::snapshot())
        .expect("diagnostics should serialize");
    for private_value in [space_id, user_id] {
        assert!(!debug.contains(private_value), "{debug}");
        assert!(!diagnostics.contains(private_value), "{diagnostics}");
    }

    runtime.shutdown_handle().abort();
    runtime.media_lifecycle.abort();
    (final_state, failure, request_id.sequence)
}

#[tokio::test]
async fn closed_account_forwarding_rolls_back_space_member_load() {
    let (state, failure, request_id) =
        run_closed_space_member_forwarding_case(SpaceMemberMembership::SpaceJoined, |request_id| {
            koushi_protocol::command::RoomCommand::LoadSpaceMembers {
                request_id,
                space_id: "!closed-forward-space:example.invalid".to_owned(),
                generation: 9,
            }
        })
        .await;

    assert_eq!(
        failure,
        CoreFailure::RoomOperationFailed {
            kind: RoomFailureKind::Sdk
        }
    );
    assert!(matches!(
        state.space_members.operation,
        koushi_state::SpaceMembersOperationState::Failed {
            request_id: failed_request_id,
            user_id: None,
            kind: OperationFailureKind::Sdk,
            ..
        } if failed_request_id == request_id
    ));
}

#[tokio::test]
async fn closed_account_forwarding_rolls_back_optimistic_space_invite() {
    let (state, failure, request_id) = run_closed_space_member_forwarding_case(
        SpaceMemberMembership::ChildRoomOnly,
        |request_id| koushi_protocol::command::RoomCommand::InviteUserToSpace {
            request_id,
            space_id: "!closed-forward-space:example.invalid".to_owned(),
            user_id: "@closed-forward-user:example.invalid".to_owned(),
            generation: 9,
        },
    )
    .await;

    assert_eq!(
        failure,
        CoreFailure::RoomOperationFailed {
            kind: RoomFailureKind::Sdk
        }
    );
    assert!(
        state
            .space_members
            .child_room_only
            .iter()
            .any(|entry| entry.user_id == "@closed-forward-user:example.invalid")
    );
    assert!(state.space_members.space_invited.is_empty());
    assert!(matches!(
        state.space_members.operation,
        koushi_state::SpaceMembersOperationState::Failed {
            request_id: failed_request_id,
            user_id: Some(ref failed_user_id),
            kind: OperationFailureKind::Sdk,
            ..
        } if failed_request_id == request_id
            && failed_user_id == "@closed-forward-user:example.invalid"
    ));
}

#[tokio::test]
async fn closed_account_forwarding_retains_invited_row_for_cancellation_retry() {
    let (state, failure, request_id) = run_closed_space_member_forwarding_case(
        SpaceMemberMembership::SpaceInvited,
        |request_id| koushi_protocol::command::RoomCommand::CancelSpaceInvite {
            request_id,
            space_id: "!closed-forward-space:example.invalid".to_owned(),
            user_id: "@closed-forward-user:example.invalid".to_owned(),
            generation: 9,
        },
    )
    .await;

    assert_eq!(
        failure,
        CoreFailure::RoomOperationFailed {
            kind: RoomFailureKind::Sdk
        }
    );
    assert!(
        state
            .space_members
            .space_invited
            .iter()
            .any(|entry| entry.user_id == "@closed-forward-user:example.invalid")
    );
    assert!(matches!(
        state.space_members.operation,
        koushi_state::SpaceMembersOperationState::Failed {
            request_id: failed_request_id,
            user_id: Some(ref failed_user_id),
            kind: OperationFailureKind::Sdk,
            ..
        } if failed_request_id == request_id
            && failed_user_id == "@closed-forward-user:example.invalid"
    ));
}

#[tokio::test]
async fn closed_account_forwarding_rolls_back_space_member_role_once() {
    let (state, failure, request_id) =
        run_closed_space_member_forwarding_case(SpaceMemberMembership::SpaceJoined, |request_id| {
            koushi_protocol::command::RoomCommand::UpdateSpaceMemberRole {
                request_id,
                space_id: "!closed-forward-space:example.invalid".to_owned(),
                user_id: "@closed-forward-user:example.invalid".to_owned(),
                generation: 9,
                expected_power_levels_revision: None,
                expected_power_level: 0,
                power_level: 50,
                confirmed: false,
            }
        })
        .await;

    assert_eq!(
        failure,
        CoreFailure::RoomOperationFailed {
            kind: RoomFailureKind::Sdk
        }
    );
    assert_eq!(
        state
            .space_members
            .space_joined
            .iter()
            .find(|entry| entry.user_id == "@closed-forward-user:example.invalid")
            .and_then(|entry| entry.power_level),
        Some(0)
    );
    assert!(matches!(
        state.space_members.operation,
        koushi_state::SpaceMembersOperationState::RoleUpdateFailed {
            request_id: failed_request_id,
            kind: koushi_state::SpaceMemberRoleFailureKind::Sdk,
            ..
        } if failed_request_id == request_id
    ));
}

pub(super) fn unread_diagnostic_room(room_id: &str) -> RoomSummary {
    RoomSummary {
        display_name_placeholder: None,
        display_label_placeholder: None,
        room_id: room_id.to_owned(),
        display_name: "Synthetic room".to_owned(),
        display_label: "Synthetic room".to_owned(),
        original_display_label: "Synthetic room".to_owned(),
        avatar: None,
        is_dm: false,
        dm_user_ids: Vec::new(),
        tags: RoomTags::default(),
        unread_count: 3,
        notification_count: 2,
        highlight_count: 1,
        thread_unread_count: 0,
        thread_highlight_count: 0,
        marked_unread: true,
        recency_stamp: Some(42),
        conversation_activity: None,
        latest_event: None,
        parent_space_ids: Vec::new(),
        dm_space_ids: Vec::new(),
        is_encrypted: false,
        joined_members: 2,
    }
}

#[test]
fn app_loop_trace_ignores_subthreshold_iterations() {
    let _diagnostic_lock = koushi_diagnostics::test_support::lock();
    let before = koushi_diagnostics::test_support::detail_cursor();
    app_loop_trace("test_boundary", 1, Duration::from_millis(99));
    assert!(
        !koushi_diagnostics::test_support::detail_records_since(before)
            .iter()
            .any(is_test_boundary_app_loop_record)
    );
}

/// This test's own `app_loop` record: real AppActors in concurrent tests emit
/// `core.runtime/app_loop` too, but never with the `test_boundary` arm.
fn is_test_boundary_app_loop_record(record: &koushi_diagnostics::DiagnosticRecord) -> bool {
    record.event.source == "core.runtime"
        && record.event.stage == "app_loop"
        && record.event.fields.iter().any(|field| {
            field.key == "arm"
                && field.value == koushi_diagnostics::DiagnosticValue::Token("test_boundary")
        })
}

#[test]
fn app_loop_trace_records_at_threshold_without_environment_switch() {
    let _diagnostic_lock = koushi_diagnostics::test_support::lock();
    let before = koushi_diagnostics::test_support::detail_cursor();
    app_loop_trace("test_boundary", 3, Duration::from_millis(100));
    let records = koushi_diagnostics::test_support::detail_records_since(before);
    let record = records
        .iter()
        .find(|record| is_test_boundary_app_loop_record(record))
        .expect("threshold iteration should be collected");
    assert!(record.event.fields.iter().any(|field| field.key == "count"));
}

#[test]
fn search_scope_round_trips_non_all_scope_kinds() {
    let scopes = [
        SearchScope::AllRooms,
        SearchScope::CurrentRoom {
            room_id: "!room:example.invalid".to_owned(),
        },
        SearchScope::CurrentSpace {
            space_id: "!space:example.invalid".to_owned(),
        },
    ];

    for scope in scopes {
        assert_eq!(
            map_state_search_scope_to_core(search_scope_to_state(&scope)),
            scope
        );
    }
}

#[tokio::test]
async fn versioned_snapshot_generation_matches_state_delta_generation() {
    let (runtime, _stores) = CoreRuntime::start_isolated_with_event_capacity(8);
    let mut connection = runtime.attach();

    runtime
        .inject_actions(vec![
            AppAction::AppStarted,
            AppAction::RestoreSessionSucceeded(SessionInfo {
                homeserver: "https://example.invalid".to_owned(),
                user_id: "@me:example.invalid".to_owned(),
                device_id: "DEVICE".to_owned(),
                authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
            }),
            AppAction::CurrentDeviceTrustChanged(koushi_state::CurrentDeviceTrustState::Verified),
        ])
        .await;

    let mut delta = None;
    for _ in 0..8 {
        let event =
            tokio::time::timeout(std::time::Duration::from_secs(1), connection.recv_event())
                .await
                .expect("runtime should emit state delta")
                .expect("event stream should stay open");
        if let CoreEvent::StateDelta(next) = event {
            delta = Some(next);
            break;
        }
    }
    let delta = delta.expect("expected state delta event");

    let snapshot = connection.versioned_snapshot();
    assert_eq!(snapshot.generation, delta.generation);
    assert_eq!(snapshot.generation, 1);
    assert!(matches!(
        snapshot.state.session,
        koushi_state::SessionState::Ready(_)
    ));
    runtime.shutdown_handle().abort();
}

#[tokio::test]
async fn rejected_space_invites_are_fenced_before_room_actor_route() {
    // Isolated stores: the default data dir resolves to the real user store,
    // whose account-settings load races the expected-state capture under load.
    let data_dir = tempfile::tempdir().expect("data tempdir");
    let credential_dir = tempfile::tempdir().expect("credential tempdir");
    let runtime = CoreRuntime::start_with_data_dir_and_file_credentials(
        data_dir.path().to_path_buf(),
        credential_dir.path().to_path_buf(),
    );
    let mut connection = runtime.attach();
    let space_id = "!space-a:example.invalid".to_owned();
    let duplicate_user_id = "@duplicate:example.invalid".to_owned();
    let generation = 7;

    runtime
        .inject_actions(vec![
            AppAction::AppStarted,
            AppAction::RestoreSessionSucceeded(SessionInfo {
                homeserver: "https://example.invalid".to_owned(),
                user_id: "@me:example.invalid".to_owned(),
                device_id: "DEVICE".to_owned(),
                authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
            }),
            AppAction::CurrentDeviceTrustChanged(koushi_state::CurrentDeviceTrustState::Verified),
            AppAction::SpaceMembersLoadRequested {
                request_id: 1,
                space_id: space_id.clone(),
                generation,
            },
            AppAction::SpaceMembersLoaded {
                request_id: 1,
                projection: SpaceMembersProjection {
                    space_id: space_id.clone(),
                    generation,
                    space_joined: Vec::new(),
                    space_invited: vec![SpaceMemberEntry {
                        user_id: duplicate_user_id.clone(),
                        display_name: None,
                        display_label: "Unknown user".to_owned(),
                        original_display_label: "Unknown user".to_owned(),
                        avatar_url: None,
                        power_level: None,
                        role: koushi_state::RoomMemberRole::User,
                        membership: SpaceMemberMembership::SpaceInvited,
                        child_room_ids: Vec::new(),
                        invite_pending: false,
                        role_options: Vec::new(),
                    }],
                    child_room_only: Vec::new(),
                    child_room_count: 0,
                    complete_child_room_count: 0,
                    incomplete_child_room_count: 0,
                    power_levels_revision: None,
                    can_edit_roles: false,
                },
            },
        ])
        .await;

    let expected_state = tokio::time::timeout(Duration::from_secs(1), async {
        loop {
            let snapshot = connection.snapshot();
            if snapshot.space_members.selected_space_id.as_deref() == Some(space_id.as_str())
                && snapshot.space_members.generation == generation
                && snapshot.space_members.space_invited.len() == 1
            {
                break snapshot;
            }
            let _ = connection.recv_event().await.expect("runtime event stream");
        }
    })
    .await
    .expect("injected Space member state should settle");

    let rejected_commands = [
        (
            "wrong_space",
            "!space-b:example.invalid".to_owned(),
            generation,
        ),
        ("stale_generation", space_id.clone(), generation + 1),
        ("duplicate", space_id.clone(), generation),
    ];
    for (reason, target_space_id, target_generation) in rejected_commands {
        let request_id = connection.next_request_id();
        connection
            .command(CoreCommand::Room(
                koushi_protocol::command::RoomCommand::InviteUserToSpace {
                    request_id,
                    space_id: target_space_id,
                    user_id: duplicate_user_id.clone(),
                    generation: target_generation,
                },
            ))
            .await
            .expect("rejected invite command should enter the runtime");

        let failure = tokio::time::timeout(Duration::from_secs(1), async {
            loop {
                match connection.recv_event().await.expect("runtime event stream") {
                    CoreEvent::OperationFailed {
                        request_id: failed_request_id,
                        failure,
                    } if failed_request_id == request_id => break failure,
                    CoreEvent::Room(RoomEvent::SpaceMemberInviteSettled { .. }) => {
                        panic!("{reason} invite reached RoomActor settlement route")
                    }
                    _ => {}
                }
            }
        })
        .await
        .expect("rejected invite should emit a correlated failure");
        assert_eq!(
            failure,
            CoreFailure::RoomOperationFailed {
                kind: koushi_protocol::failure::RoomFailureKind::Sdk,
            }
        );
        assert_eq!(connection.snapshot(), expected_state);
    }

    let no_settlement = tokio::time::timeout(Duration::from_millis(100), async {
        loop {
            if let CoreEvent::Room(RoomEvent::SpaceMemberInviteSettled { .. }) =
                connection.recv_event().await.expect("runtime event stream")
            {
                return true;
            }
        }
    })
    .await;
    assert!(
        no_settlement.is_err(),
        "no rejected invite should reach the RoomActor/SDK settlement path"
    );
    runtime.shutdown_handle().abort();
}

#[tokio::test]
async fn projection_rejected_restore_emits_one_correlated_failure_without_routing() {
    let (runtime, _stores) = CoreRuntime::start_isolated_with_event_capacity(16);
    let mut connection = runtime.attach();
    runtime
        .inject_actions(vec![AppAction::LogoutRequested])
        .await;

    loop {
        let event = tokio::time::timeout(Duration::from_secs(1), connection.recv_event())
            .await
            .expect("logout projection should be published")
            .expect("event stream should remain open");
        if matches!(
            event,
            CoreEvent::StateDelta(delta)
                if matches!(delta.changed.session, Some(SessionState::LoggingOut))
        ) {
            break;
        }
    }

    let restore_request_id = connection.next_request_id();
    connection
        .command(CoreCommand::Account(AccountCommand::RestoreSession {
            request_id: restore_request_id,
            account_key: AccountKey("@restore-rejected:example.invalid".to_owned()),
        }))
        .await
        .expect("restore command should enter the bounded runtime inbox");
    let marker_request_id = connection.next_request_id();
    connection
        .command(CoreCommand::Account(AccountCommand::QuerySavedSessions {
            request_id: marker_request_id,
        }))
        .await
        .expect("ordered marker should enter the bounded runtime inbox");

    let mut restore_failure_count = 0;
    loop {
        let event = tokio::time::timeout(Duration::from_secs(1), connection.recv_event())
            .await
            .expect("projection rejection should settle before the ordered marker")
            .expect("event stream should remain open");
        match event {
            CoreEvent::OperationFailed {
                request_id,
                failure: CoreFailure::SessionRequired,
            } if request_id == restore_request_id => {
                restore_failure_count += 1;
            }
            CoreEvent::OperationFailed { request_id, .. } if request_id == restore_request_id => {
                panic!("projection rejection emitted the wrong failure kind")
            }
            CoreEvent::Account(AccountEvent::SessionRestored { request_id, .. })
                if request_id == restore_request_id =>
            {
                panic!("projection-rejected restore was routed to AccountActor")
            }
            CoreEvent::Account(AccountEvent::SavedSessionsListed { request_id, .. })
                if request_id == marker_request_id =>
            {
                break;
            }
            _ => {}
        }
    }

    assert_eq!(
        restore_failure_count, 1,
        "a projection-rejected command must have exactly one terminal failure"
    );
    assert!(matches!(
        connection.snapshot().session,
        SessionState::LoggingOut
    ));
    runtime.shutdown_handle().abort();
}

#[tokio::test]
async fn projection_rejected_account_management_commands_emit_one_failure_without_routing() {
    use koushi_state::{AccountManagementOperation, AccountManagementState};

    // Each command variant is refused by the reducer projection: starts while
    // another operation is active, and a UIA submission for a flow that is not
    // the pending one.
    for command_index in 0..4 {
        let (runtime, _stores) = CoreRuntime::start_isolated_with_event_capacity(16);
        let mut connection = runtime.attach();
        let (initial_actions, expected_account_management) = match command_index {
            3 => (
                vec![
                    AppAction::AccountManagementRequested {
                        request_id: 1,
                        operation: AccountManagementOperation::ChangePassword,
                    },
                    AppAction::AccountManagementUiaRequired {
                        request_id: 1,
                        flow_id: 7,
                        operation: AccountManagementOperation::ChangePassword,
                    },
                ],
                AccountManagementState::AwaitingUia {
                    request_id: 1,
                    flow_id: 7,
                    operation: AccountManagementOperation::ChangePassword,
                },
            ),
            _ => (
                vec![AppAction::AccountManagementRequested {
                    request_id: 1,
                    operation: AccountManagementOperation::ChangePassword,
                }],
                AccountManagementState::Working {
                    request_id: 1,
                    operation: AccountManagementOperation::ChangePassword,
                },
            ),
        };
        runtime
            .inject_actions(vec![
                AppAction::AppStarted,
                AppAction::RestoreSessionSucceeded(SessionInfo {
                    homeserver: "https://example.invalid".to_owned(),
                    user_id: "@me:example.invalid".to_owned(),
                    device_id: "DEVICE".to_owned(),
                    authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
                }),
                AppAction::CurrentDeviceTrustChanged(
                    koushi_state::CurrentDeviceTrustState::Verified,
                ),
            ])
            .await;
        wait_for_runtime_snapshot(&mut connection, |state| {
            matches!(state.session, SessionState::Ready(_))
        })
        .await;
        runtime.inject_actions(initial_actions).await;
        wait_for_runtime_snapshot(&mut connection, |state| {
            state.account_management == expected_account_management
        })
        .await;

        let request_id = connection.next_request_id();
        let command = match command_index {
            0 => AccountCommand::ChangePassword {
                request_id,
                new_password: koushi_state::AuthSecret::new("synthetic-new-password"),
            },
            1 => AccountCommand::DeactivateAccount {
                request_id,
                erase_data: false,
                password: None,
            },
            2 => AccountCommand::SignOutOtherSessions {
                request_id,
                device_ids: vec!["OTHERDEVICE".to_owned()],
                password: None,
            },
            _ => AccountCommand::SubmitAccountManagementUia {
                request_id,
                flow_id: 8,
                auth: koushi_state::IdentityResetAuthRequest::UiaaPassword {
                    password: koushi_state::AuthSecret::new("synthetic-password"),
                },
            },
        };
        connection
            .command(CoreCommand::Account(command))
            .await
            .expect("account-management command should enter the bounded runtime inbox");
        let marker_request_id = connection.next_request_id();
        connection
            .command(CoreCommand::Account(AccountCommand::QuerySavedSessions {
                request_id: marker_request_id,
            }))
            .await
            .expect("ordered marker should enter the bounded runtime inbox");

        let expected_failure = CoreFailure::AccountOperationFailed {
            kind: koushi_state::AuthFailureKind::Unsupported,
        };
        let mut rejection_count = 0;
        loop {
            let event = tokio::time::timeout(Duration::from_secs(1), connection.recv_event())
                .await
                .expect("projection rejection should settle before the ordered marker")
                .expect("event stream should remain open");
            match event {
                CoreEvent::OperationFailed {
                    request_id: failed,
                    failure,
                } if failed == request_id => {
                    assert_eq!(failure, expected_failure);
                    rejection_count += 1;
                }
                CoreEvent::Account(AccountEvent::SavedSessionsListed {
                    request_id: listed,
                    ..
                }) if listed == marker_request_id => break,
                _ => {}
            }
        }
        assert_eq!(
            rejection_count, 1,
            "a projection-rejected account-management command must have exactly one terminal failure"
        );
        assert_eq!(
            connection.snapshot().account_management,
            expected_account_management,
            "the rejected command must not replace the active operation"
        );
        runtime.shutdown_handle().abort();
    }
}

#[tokio::test]
async fn actor_profile_changes_emit_timeline_display_label_updates() {
    let (runtime, _stores) = CoreRuntime::start_isolated_with_event_capacity(8);
    let mut connection = runtime.attach();

    runtime
        .inject_actions(vec![
            AppAction::AppStarted,
            AppAction::RestoreSessionSucceeded(SessionInfo {
                homeserver: "https://example.invalid".to_owned(),
                user_id: "@me:example.invalid".to_owned(),
                device_id: "DEVICE".to_owned(),
                authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
            }),
            AppAction::CurrentDeviceTrustChanged(koushi_state::CurrentDeviceTrustState::Verified),
            AppAction::UserProfilesUpdated {
                profiles: vec![UserProfile {
                    user_id: "@alice:example.invalid".to_owned(),
                    display_name: Some("Alice Upstream".to_owned()),
                    display_label: String::new(),
                    original_display_label: String::new(),
                    mention_search_terms: Vec::new(),
                    avatar: None,
                }],
            },
            AppAction::LocalUserAliasesLoaded {
                aliases: BTreeMap::from([(
                    "@alice:example.invalid".to_owned(),
                    "Alice Alias".to_owned(),
                )]),
            },
        ])
        .await;

    let mut saw_alias_update = false;
    for _ in 0..4 {
        let event =
            tokio::time::timeout(std::time::Duration::from_secs(1), connection.recv_event())
                .await
                .expect("runtime should emit profile/timeline events")
                .expect("event stream should stay open");
        if let CoreEvent::Timeline(TimelineEvent::DisplayLabelsUpdated { labels }) = event
            && labels.iter().any(|label| {
                label.user_id == "@alice:example.invalid" && label.display_label == "Alice Alias"
            })
        {
            saw_alias_update = true;
            break;
        }
    }

    assert!(
        saw_alias_update,
        "actor-origin ProfileChanged effects must relabel already-loaded timeline rows"
    );
    runtime.shutdown_handle().abort();
}

#[tokio::test]
async fn failed_room_history_save_restores_the_committed_limit() {
    let data_dir = tempfile::tempdir().expect("runtime data directory");
    let committed_display = DisplaySettings {
        show_room_and_member_changes: false,
        ..DisplaySettings::default()
    };
    let mut state = AppState {
        session: SessionState::Ready(SessionInfo {
            homeserver: "https://example.invalid".to_owned(),
            user_id: "@settings:example.invalid".to_owned(),
            device_id: "SYNTHETIC".to_owned(),
            authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
        }),
        ..AppState::default()
    };
    state.settings.values.room_history.inactive_room_capacity = 9;
    state.settings.values.display.show_room_and_member_changes = false;
    let (mut actor, ..) = app_actor_event_navigation_fixture(data_dir.path(), state);
    actor
        .settings_store
        .save_patch(&SettingsPatch {
            scope: Some(koushi_state::SettingsPatchScope::App),
            display: Some(committed_display.clone()),
            room_history: Some(koushi_state::RoomHistorySettings {
                inactive_room_capacity: 9,
            }),
            ..SettingsPatch::default()
        })
        .expect("seed the committed app settings");

    // Make the next settings write fail without disturbing the loaded store.
    let settings_dir = data_dir.path().join("settings");
    std::fs::remove_dir_all(&settings_dir).expect("remove settings directory");
    std::fs::write(&settings_dir, b"not a directory").expect("block settings directory");

    let request_id = RequestId {
        connection_id: koushi_protocol::ids::RuntimeConnectionId(1),
        sequence: 2615,
    };
    let patch = SettingsPatch {
        scope: Some(koushi_state::SettingsPatchScope::App),
        display: Some(DisplaySettings {
            show_room_and_member_changes: true,
            ..committed_display
        }),
        room_history: Some(koushi_state::RoomHistorySettings {
            inactive_room_capacity: 5,
        }),
        ..SettingsPatch::default()
    };
    let effects = actor
        .reduce_app_action(AppAction::SettingsUpdateRequested {
            request_id: request_id.sequence,
            patch,
        })
        .await;
    assert_eq!(
        actor
            .state
            .settings
            .values
            .room_history
            .inactive_room_capacity,
        9,
        "the room-history limit is committed-only"
    );
    assert!(
        actor
            .state
            .settings
            .values
            .display
            .show_room_and_member_changes
    );

    actor.handle_app_effects(request_id, effects).await;

    assert_eq!(
        actor
            .state
            .settings
            .values
            .room_history
            .inactive_room_capacity,
        9,
        "a failed save must not leave the uncommitted limit effective"
    );
    assert!(
        actor
            .state
            .settings
            .values
            .display
            .show_room_and_member_changes,
        "unrelated settings keep their existing optimistic behavior"
    );
    assert_eq!(
        actor.state.settings.persistence,
        koushi_state::SettingsPersistenceState::Idle
    );
    assert!(
        actor
            .state
            .errors
            .iter()
            .any(|error| error.code == "settings_persist_failed")
    );
}

#[tokio::test]
async fn settings_update_emits_timeline_display_policy_update() {
    let (runtime, _stores) = CoreRuntime::start_isolated_with_event_capacity(16);
    let mut connection = runtime.attach();

    let request_id = connection.next_request_id();
    connection
        .command(CoreCommand::App(
            koushi_protocol::command::AppCommand::UpdateSettings {
                request_id,
                patch: SettingsPatch {
                    scope: Some(koushi_state::SettingsPatchScope::App),
                    display: Some(DisplaySettings {
                        code_block_wrap: true,
                        hide_redacted: true,
                        show_room_and_member_changes: false,
                        url_previews_enabled: true,
                        encrypted_url_previews_enabled: false,
                    }),
                    ..SettingsPatch::default()
                },
            },
        ))
        .await
        .expect("settings update command should be accepted");

    let mut saw_policy_update = false;
    let mut saw_room_and_member_changes = true;
    for _ in 0..4 {
        let event =
            tokio::time::timeout(std::time::Duration::from_secs(1), connection.recv_event())
                .await
                .expect("runtime should emit settings/timeline events")
                .expect("event stream should stay open");
        if let CoreEvent::Timeline(TimelineEvent::DisplayPolicyUpdated {
            hide_redacted,
            show_room_and_member_changes,
        }) = event
        {
            saw_policy_update = hide_redacted;
            saw_room_and_member_changes = show_room_and_member_changes;
            break;
        }
    }

    assert!(
        saw_policy_update,
        "SettingsChanged must reproject already-loaded redacted timeline rows"
    );
    // #2041: the same acknowledgement carries the room-and-member preference, so
    // one settings change is one reprojection pass over the rows either hides.
    assert!(
        !saw_room_and_member_changes,
        "the display policy update must carry show_room_and_member_changes"
    );
    runtime.shutdown_handle().abort();
}

#[tokio::test]
async fn local_alias_clear_command_emits_target_display_label_update() {
    let (runtime, _stores) = CoreRuntime::start_isolated_with_event_capacity(16);
    let mut connection = runtime.attach();
    let user_id = "@unknown:example.invalid";

    runtime
        .inject_actions(vec![
            AppAction::AppStarted,
            AppAction::RestoreSessionSucceeded(SessionInfo {
                homeserver: "https://example.invalid".to_owned(),
                user_id: "@me:example.invalid".to_owned(),
                device_id: "DEVICE".to_owned(),
                authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
            }),
            AppAction::CurrentDeviceTrustChanged(koushi_state::CurrentDeviceTrustState::Verified),
            AppAction::LocalUserAliasesLoaded {
                aliases: BTreeMap::from([(user_id.to_owned(), "Unknown Alias".to_owned())]),
            },
        ])
        .await;

    for _ in 0..4 {
        let event =
            tokio::time::timeout(std::time::Duration::from_secs(1), connection.recv_event())
                .await
                .expect("runtime should emit initial profile events")
                .expect("event stream should stay open");
        if matches!(event, CoreEvent::StateDelta(_)) {
            break;
        }
    }

    let request_id = connection.next_request_id();
    connection
        .command(CoreCommand::Account(AccountCommand::SetLocalUserAlias {
            request_id,
            user_id: user_id.to_owned(),
            alias: None,
        }))
        .await
        .expect("alias clear command should be accepted");

    // Account hydration may publish unrelated events before this command's
    // result. Correlate by the required target, not an arbitrary event count.
    tokio::time::timeout(std::time::Duration::from_secs(1), async {
        loop {
            let event = connection
                .recv_event()
                .await
                .expect("event stream should stay open");
            if let CoreEvent::Timeline(TimelineEvent::DisplayLabelsUpdated { labels }) = event
                && labels
                    .iter()
                    .any(|label| label.user_id == user_id && label.display_label == "unknown")
            {
                assert_eq!(labels.len(), 1, "alias clear must publish only its target");
                break;
            }
        }
    })
    .await
    .expect("alias clear must relabel rows even when the target user is absent from profile.users");
    runtime.shutdown_handle().abort();
}

#[test]
fn room_settings_reads_and_dm_starts_allow_correlated_progress_at_the_baseline_generation() {
    let expectation = |operation| RequestOutcomeExpectation::RoomOperation {
        request_id: RequestId {
            connection_id: RuntimeConnectionId(1),
            sequence: 7,
        },
        account_key: AccountKey("@alice:example.invalid".to_owned()),
        room_id: "!room:example.invalid".to_owned(),
        operation,
    };

    let request_id = RequestId {
        connection_id: RuntimeConnectionId(1),
        sequence: 7,
    };
    assert!(super::request_outcome::progress_generation_is_eligible(
        &expectation(RoomOperationKind::RoomSettingsLoaded),
        request_id,
        10,
        10,
    ));
    let dm_expectation = RequestOutcomeExpectation::DirectMessageStarted {
        request_id,
        account_key: AccountKey("@alice:example.invalid".to_owned()),
    };
    assert!(super::request_outcome::progress_generation_is_eligible(
        &dm_expectation,
        request_id,
        10,
        10,
    ));
    assert!(!super::request_outcome::progress_generation_is_eligible(
        &dm_expectation,
        RequestId {
            sequence: 8,
            ..request_id
        },
        10,
        10,
    ));
    assert!(!super::request_outcome::progress_generation_is_eligible(
        &expectation(RoomOperationKind::RoomSettingsLoaded),
        RequestId {
            sequence: 8,
            ..request_id
        },
        10,
        10,
    ));
    assert!(!super::request_outcome::progress_generation_is_eligible(
        &expectation(RoomOperationKind::RoomSettingUpdated),
        request_id,
        10,
        10,
    ));
    assert!(!super::request_outcome::progress_generation_is_eligible(
        &expectation(RoomOperationKind::RoomLeft),
        request_id,
        10,
        10,
    ));
    assert!(super::request_outcome::progress_generation_is_eligible(
        &expectation(RoomOperationKind::RoomSettingUpdated),
        request_id,
        11,
        10,
    ));
}

#[test]
fn current_session_status_account_command_projects_open_and_manual_refreshes() {
    for trigger in [
        koushi_state::SessionStatusRefreshTrigger::Open,
        koushi_state::SessionStatusRefreshTrigger::Manual,
    ] {
        let projected =
            account_command_projected_action(&AccountCommand::RefreshCurrentSessionStatus {
                request_id: RequestId {
                    connection_id: RuntimeConnectionId(2),
                    sequence: 17,
                },
                trigger,
            });
        let Some(AppAction::CurrentSessionStatusRefreshRequested {
            request_id,
            trigger: projected_trigger,
            now_ms,
        }) = projected
        else {
            panic!("refresh command must project a refresh action: {projected:?}");
        };
        assert_eq!(request_id, 17);
        assert_eq!(projected_trigger, trigger);
        // Core supplies the wall clock the portable freshness gate reads (#982).
        assert!(now_ms > 0);
    }
}

#[test]
fn current_session_status_duplicate_has_a_full_request_id_correlated_benign_noop() {
    let request_id = RequestId {
        connection_id: RuntimeConnectionId(9),
        sequence: 42,
    };
    assert!(current_session_status_noop_event(request_id, false, 7).is_none());
    assert!(matches!(
        current_session_status_noop_event(request_id, true, 7),
        Some(CoreEvent::IntentLifecycle {
            request_id: event_request_id,
            outcome: IntentOutcome::BenignNoOp(IntentNoOpReason::AlreadyActive),
            published_generation: 7,
        }) if event_request_id == request_id
    ));
}

#[test]
fn replacement_thread_helper_preserves_same_key_and_unsubscribes_different_key() {
    let account_key = AccountKey("@alice:example.invalid".to_owned());
    let current = TimelineKey {
        account_key: account_key.clone(),
        kind: TimelineKind::Thread {
            room_id: "!room:example.invalid".to_owned(),
            root_event_id: "$root-a:example.invalid".to_owned(),
        },
    };
    let same = current.clone();
    let different = TimelineKey {
        account_key,
        kind: TimelineKind::Thread {
            room_id: "!room:example.invalid".to_owned(),
            root_event_id: "$root-b:example.invalid".to_owned(),
        },
    };

    assert_eq!(
        unsubscribe_replaced_thread_timeline_key(Some(current.clone()), same),
        None
    );
    assert_eq!(
        unsubscribe_replaced_thread_timeline_key(Some(current.clone()), different),
        Some(current)
    );
    assert_eq!(
        unsubscribe_replaced_thread_timeline_key(None, thread_key("$root-c:example.invalid")),
        None
    );
}

/// #1634 (anchored backward premise): the AppActor names the room an event
/// navigation is opening in the retained navigation demand together with the
/// internal selection of that room, and clears it once the navigation
/// settles, so TimelineManager holds that live room's foreground gap repair
/// exactly while the focused build may still seed from its cache.
#[tokio::test(start_paused = true)]
async fn event_navigation_publishes_gap_repair_hold_with_its_room_selection() {
    let data_dir = tempfile::tempdir().expect("runtime data directory");
    let away_room = "!away:example.invalid";
    let target_room = "!anchored:example.invalid";
    let mut state = AppState {
        session: SessionState::Ready(SessionInfo {
            homeserver: "https://example.invalid".to_owned(),
            user_id: "@synthetic:example.invalid".to_owned(),
            device_id: "SYNTHETIC".to_owned(),
            authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
        }),
        ..AppState::default()
    };
    state.rooms = (vec![
        unread_diagnostic_room(away_room),
        unread_diagnostic_room(target_room),
    ])
    .into();
    state.navigation.active_room_id = Some(away_room.to_owned());
    state.timeline.room_id = Some(away_room.to_owned());
    let (
        actor,
        command_tx,
        _action_tx,
        mut account_rx,
        _event_rx,
        _snapshot_rx,
        mut navigation_projection_rx,
        _event_navigation_prepared_tx,
        _focused_projection_tx,
    ) = app_actor_event_navigation_fixture(data_dir.path(), state);
    let actor_task = tokio::spawn(actor.run());
    command_tx
        .send(CoreCommandEnvelope::Public {
            command: CoreCommand::App(AppCommand::NavigateToEvent {
                request_id: RequestId {
                    connection_id: RuntimeConnectionId(1634),
                    sequence: 1,
                },
                room_id: target_room.to_owned(),
                event_id: "$anchor:example.invalid".to_owned(),
                source: koushi_state::EventNavigationSource::ReplyQuote,
                missing_target_policy:
                    koushi_protocol::command::EventNavigationMissingTargetPolicy::Fail,
            }),
            composer_permit: None,
            admission: None,
        })
        .await
        .expect("event navigation command");

    let demand = tokio::time::timeout(Duration::from_secs(1), async {
        loop {
            navigation_projection_rx
                .changed()
                .await
                .expect("navigation demand channel");
            let demand = navigation_projection_rx.borrow_and_update().clone();
            if demand
                .room
                .as_ref()
                .is_some_and(|room| room.key.room_id() == target_room)
            {
                break demand;
            }
        }
    })
    .await
    .expect("the event navigation selects its target room");
    assert_eq!(
        demand.gap_repair_hold.as_deref(),
        Some(target_room),
        "the target room's selection is admitted held"
    );

    // Nothing holds the target: the navigation fails and settles.
    loop {
        if let AccountMessage::FindCachedRoomEvent { response_tx, .. } =
            tokio::time::timeout(Duration::from_secs(1), account_rx.recv())
                .await
                .expect("lookup should be routed")
                .expect("lookup message")
        {
            assert_eq!(
                navigation_projection_rx.borrow().gap_repair_hold.as_deref(),
                Some(target_room),
                "the hold lasts while the navigation is still opening"
            );
            response_tx
                .send(crate::account::RoomEventLookupResult::Missing)
                .expect("missing lookup response");
            break;
        }
    }
    tokio::time::timeout(Duration::from_secs(1), async {
        while navigation_projection_rx
            .borrow_and_update()
            .gap_repair_hold
            .is_some()
        {
            navigation_projection_rx
                .changed()
                .await
                .expect("navigation demand channel");
        }
    })
    .await
    .expect("a settled navigation releases the gap-repair hold");

    actor_task.abort();
}

#[tokio::test]
async fn committed_room_cleanup_bypasses_a_saturated_account_mailbox() {
    let data_dir = tempfile::tempdir().expect("runtime data directory");
    let (account_tx, mut saturated_account_rx) = mpsc::channel(1);
    account_tx
        .try_send(AccountMessage::CancelActivityResolution)
        .expect("fill the ordinary AccountActor mailbox");
    let (navigation_projection, navigation_projection_rx) =
        crate::timeline::NavigationProjectionIngress::channel();
    drop(navigation_projection_rx);
    let account_actor =
        AccountActorHandle::for_app_actor_test(account_tx, navigation_projection.clone());

    let session = SessionInfo {
        homeserver: "https://example.invalid".to_owned(),
        user_id: "@synthetic:example.invalid".to_owned(),
        device_id: "SYNTHETIC".to_owned(),
        authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
    };
    let session_key = session_key_id_from_info(&session);
    let old_room = "!old:example.invalid";
    let next_room = "!next:example.invalid";
    let mut state = AppState {
        session: SessionState::Ready(session),
        rooms: vec![
            unread_diagnostic_room(old_room),
            unread_diagnostic_room(next_room),
        ]
        .into(),
        ..AppState::default()
    };
    state.navigation.active_room_id = Some(old_room.to_owned());

    let (command_tx, command_rx) = mpsc::channel(1);
    let (action_tx, action_rx) = mpsc::channel(1);
    let (_injected_action_tx, injected_action_rx) = mpsc::channel(1);
    let (_composer_draft_test_tx, composer_draft_test_rx) = mpsc::channel(1);
    let (event_tx, mut event_rx) = broadcast::channel(16);
    let (snapshot_tx, mut snapshot_rx) = watch::channel(VersionedAppStateSnapshot {
        generation: 0,
        state: state.clone(),
    });
    let request_id = RequestId {
        connection_id: RuntimeConnectionId(91),
        sequence: 7,
    };
    let mut pending_select = HashMap::new();
    pending_select.insert(
        next_room.to_owned(),
        std::collections::VecDeque::from([request_id]),
    );
    let composer_draft_leases = Arc::new(ComposerDraftLeaseRegistry::new());
    let composer_draft_lease_changes = composer_draft_leases.subscribe();
    let (composer_draft_rejected_tx, composer_draft_rejected_rx) = mpsc::unbounded_channel();
    let (_focused_projection_tx, focused_projection_rx) = mpsc::unbounded_channel();
    let (event_navigation_prepared_tx, event_navigation_prepared_rx) = mpsc::unbounded_channel();
    let notification_delivery =
        crate::notification_delivery::channel::NotificationDeliveryChannel::new();
    let (notification_delivery_outcome_tx, notification_delivery_outcome_rx) = mpsc::channel(1);
    let (gif_picker_outcome_tx, gif_picker_outcome_rx) = mpsc::unbounded_channel();
    let actor = AppActor {
        view_scopes: crate::view_scope_lifecycle::ViewScopeRegistry::default(),
        sliding_sync_diagnostics: crate::SlidingSyncDiagnostics::default(),
        command_tx: command_tx.downgrade(),
        command_rx,
        action_rx,
        injected_action_rx: Some(injected_action_rx),
        event_navigation_prepared_tx,
        event_navigation_prepared_rx,
        pending_event_navigation: None,
        event_navigation_task: None,
        event_navigation_deadline_task: None,
        focused_projection_rx: Some(focused_projection_rx),
        composer_draft_test_rx,
        event_tx,
        snapshot_tx,
        room_event_view: RoomEventViewState::from_rooms(&state.rooms),
        state,
        settings_store: SettingsStore::new(data_dir.path()),
        settings_load_status: SettingsLoadStatus::Loaded,
        settings_updates: None,
        composer_draft_store_actor: StoreActor::new(data_dir.path().to_owned()),
        composer_draft_load_status: ComposerDraftLoadStatus::Loaded(session_key.clone()),
        composer_draft_reload_required: false,
        navigation_loaded_for: Some(session_key.clone()),
        navigation_persistence_status: NavigationPersistenceStatus::Loaded(session_key.clone()),
        scheduled_sends_loaded_for: Some(session_key.clone()),
        indexing_policy: indexing_policy::IndexingPolicyOwner::loaded_for_test(session_key),
        room_activity_loaded_for: None,
        account_settings_loaded_for: None,
        state_generation: 0,
        session_revision: Some(0),
        active_search_request: None,
        pending_composer_draft_persist: None,
        pending_navigation_persist: None,
        composer_draft_leases,
        composer_draft_lease_changes,
        composer_draft_rejected_tx,
        composer_draft_rejected_rx,
        pending_composer_acceptances: HashMap::new(),
        pending_command_admissions: Vec::new(),
        pending_direct_thread_replies: Default::default(),
        account_work: crate::account_work::AccountWorkScheduler::default(),
        account_actor,
        activity_projection: ActivityProjection::default(),
        unread_trace_ledger: Default::default(),
        activity_resolution_generation: 0,
        deferred_account_dispatch: Default::default(),
        next_internal_request_sequence: 1,
        navigation_projection_generation: 0,
        pending_select,
        pending_focused_navigation: None,
        latest_focused_projection_generation: HashMap::new(),
        pending_date_navigation_request_id: None,
        cancelled_date_navigation_request_id: None,
        notification_delivery,
        notification_delivery_sends: Vec::new(),
        notification_delivery_outcome_tx,
        notification_delivery_outcome_rx,
        gif_picker_tasks: Vec::new(),
        gif_picker_key_epoch: 0,
        gif_picker_outcome_tx,
        gif_picker_outcome_rx,
    };
    let actor_task = executor::spawn(actor.run());

    action_tx
        .send(vec![AppAction::SelectRoom {
            room_id: next_room.to_owned(),
        }])
        .await
        .expect("inject committed room selection");

    let terminal = executor::timeout(Duration::from_secs(1), async {
        let published = event_rx.recv().await.expect("event stream remains open");
        assert!(matches!(&published, CoreEvent::StateDelta(delta) if delta.generation == 1));
        loop {
            if let event @ CoreEvent::IntentLifecycle { .. } =
                event_rx.recv().await.expect("event stream remains open")
            {
                break event;
            }
        }
    })
    .await
    .expect("publication and terminal must not wait for cleanup transport");
    assert!(matches!(
        terminal,
        CoreEvent::IntentLifecycle {
            request_id: observed,
            outcome: IntentOutcome::Committed,
            published_generation: 1,
        } if observed == request_id
    ));
    assert!(matches!(
        event_rx.try_recv(),
        Err(broadcast::error::TryRecvError::Empty)
    ));
    assert_eq!(
        snapshot_rx
            .borrow_and_update()
            .state
            .navigation
            .active_room_id
            .as_deref(),
        Some(next_room)
    );
    let mut retained_rx = navigation_projection.subscribe();
    let retained = retained_rx
        .borrow_and_update()
        .clone()
        .room
        .expect("cleanup and replacement projection remain latest-wins");
    assert_eq!(
        retained.cleanup.cancel_pagination,
        Some(TimelineKey::room(
            AccountKey("@synthetic:example.invalid".to_owned()),
            old_room,
        ))
    );
    assert_eq!(
        retained.cleanup.cancel_link_previews,
        retained.cleanup.cancel_pagination
    );

    actor_task.abort();
    drop(command_tx);
    drop(action_tx);
    assert!(
        saturated_account_rx.try_recv().is_ok(),
        "ordinary mailbox remained saturated throughout the selection"
    );
}

#[tokio::test]
async fn a_superseded_search_request_settles_as_a_benign_no_op() {
    let data_dir = tempfile::tempdir().expect("runtime data directory");
    let session = SessionInfo {
        homeserver: "https://example.invalid".to_owned(),
        user_id: "@synthetic:example.invalid".to_owned(),
        device_id: "SYNTHETIC".to_owned(),
        authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
    };
    let state = AppState {
        session: SessionState::Ready(session),
        ..AppState::default()
    };
    let (
        mut actor,
        _command_tx,
        _action_tx,
        _account_rx,
        mut event_rx,
        _snapshot_rx,
        _navigation_projection_rx,
        _event_navigation_prepared_tx,
        _focused_projection_tx,
    ) = app_actor_event_navigation_fixture(data_dir.path(), state);

    let superseded = RequestId {
        connection_id: RuntimeConnectionId(41),
        sequence: 11,
    };
    let latest = RequestId {
        connection_id: RuntimeConnectionId(41),
        sequence: 12,
    };
    // The first query is the state's own: production sets this when the
    // `SearchMessages` effect dispatches it.
    actor.active_search_request = Some(ActiveSearchRequest::dispatched(superseded));

    // A newer query replaces it. The reducer ignores any late outcome for the
    // old request, and `SearchActor` aborts it without emitting one, so the
    // transition itself must settle it.
    actor
        .reduce_app_action(AppAction::SearchSubmitted {
            request_id: latest.sequence,
            connection_id: latest.connection_id.0,
            query: "second".to_owned(),
            scope: koushi_state::SearchScope::AllRooms,
        })
        .await;

    let settled = event_rx
        .try_recv()
        .expect("the superseded query must settle");
    assert!(
        matches!(
            settled,
            CoreEvent::IntentLifecycle {
                request_id,
                outcome: IntentOutcome::BenignNoOp(IntentNoOpReason::Superseded),
                ..
            } if request_id == superseded
        ),
        "unexpected settlement: {settled:?}"
    );
    assert!(
        event_rx.try_recv().is_err(),
        "a superseded request settles exactly once"
    );

    // A query that completed is no longer outstanding: its result settled the
    // request, so a later transition must not report it as superseded.
    actor.active_search_request = Some(ActiveSearchRequest::dispatched(latest));
    actor
        .reduce_app_action(AppAction::SearchSucceeded {
            request_id: latest.sequence,
            connection_id: latest.connection_id.0,
            query: "second".to_owned(),
            scope: koushi_state::SearchScope::AllRooms,
            results: Vec::new(),
        })
        .await;
    assert!(
        event_rx.try_recv().is_err(),
        "a completed query must not emit a supersession outcome"
    );
    actor.reduce_app_action(AppAction::SearchClosed).await;
    assert!(
        event_rx.try_recv().is_err(),
        "closing search after a completed query settles nothing"
    );

    // Closing search supersedes whatever is still in flight.
    actor.active_search_request = Some(ActiveSearchRequest::dispatched(latest));
    actor.reduce_app_action(AppAction::SearchClosed).await;
    let settled = event_rx
        .try_recv()
        .expect("closing search must settle the in-flight query");
    assert!(
        matches!(
            settled,
            CoreEvent::IntentLifecycle {
                request_id,
                outcome: IntentOutcome::BenignNoOp(IntentNoOpReason::Superseded),
                ..
            } if request_id == latest
        ),
        "unexpected settlement: {settled:?}"
    );
}

#[tokio::test]
async fn a_second_connection_with_the_same_sequence_settles_the_first_request() {
    let data_dir = tempfile::tempdir().expect("runtime data directory");
    let session = SessionInfo {
        homeserver: "https://example.invalid".to_owned(),
        user_id: "@synthetic:example.invalid".to_owned(),
        device_id: "SYNTHETIC".to_owned(),
        authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
    };
    let state = AppState {
        session: SessionState::Ready(session),
        ..AppState::default()
    };
    let (mut actor, _command_tx, _action_tx, _account_rx, mut event_rx, ..) =
        app_actor_event_navigation_fixture(data_dir.path(), state);
    let first = RequestId {
        connection_id: RuntimeConnectionId(1),
        sequence: 1,
    };
    let second = RequestId {
        connection_id: RuntimeConnectionId(2),
        sequence: 1,
    };

    // Both connections start at sequence one. Dispatching the second replaces
    // the owner of the first, which can then never settle through the reducer.
    actor.active_search_request = Some(ActiveSearchRequest::dispatched(first));
    actor
        .handle_app_effects(
            first,
            vec![AppEffect::SearchMessages {
                request_id: first.sequence,
                query: "needle".to_owned(),
                scope: koushi_state::SearchScope::AllRooms,
                room_filter: koushi_state::SearchRoomFilter::AllRooms,
                content_policy: koushi_state::SearchCrawlerSettings::default(),
            }],
        )
        .await;
    actor
        .handle_app_effects(
            second,
            vec![AppEffect::SearchMessages {
                request_id: second.sequence,
                query: "needle".to_owned(),
                scope: koushi_state::SearchScope::AllRooms,
                room_filter: koushi_state::SearchRoomFilter::AllRooms,
                content_policy: koushi_state::SearchCrawlerSettings::default(),
            }],
        )
        .await;

    // The first connection's request must have been settled when it was replaced.
    let settled = event_rx
        .try_recv()
        .expect("the replaced request must settle");
    assert!(
        matches!(
            settled,
            CoreEvent::IntentLifecycle {
                request_id,
                outcome: IntentOutcome::BenignNoOp(IntentNoOpReason::Superseded),
                ..
            } if request_id == first
        ),
        "unexpected settlement: {settled:?}"
    );
}

#[tokio::test]
async fn an_admitted_search_result_publishes_one_terminal_event() {
    let data_dir = tempfile::tempdir().expect("runtime data directory");
    let session = SessionInfo {
        homeserver: "https://example.invalid".to_owned(),
        user_id: "@synthetic:example.invalid".to_owned(),
        device_id: "SYNTHETIC".to_owned(),
        authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
    };
    let state = AppState {
        session: SessionState::Ready(session),
        ..AppState::default()
    };
    let (mut actor, _command_tx, _action_tx, _account_rx, mut event_rx, ..) =
        app_actor_event_navigation_fixture(data_dir.path(), state);
    let request = RequestId {
        connection_id: RuntimeConnectionId(5),
        sequence: 7,
    };
    actor.active_search_request = Some(ActiveSearchRequest::dispatched(request));
    actor.reduce_app_action_state(AppAction::SearchSubmitted {
        request_id: request.sequence,
        connection_id: request.connection_id.0,
        query: "needle".to_owned(),
        scope: koushi_state::SearchScope::AllRooms,
    });

    // The state admits the result: the owner is marked settled but kept, because
    // publication of that very result still needs the request identity.
    let (effects, _) = actor.reduce_app_action_state(AppAction::SearchSucceeded {
        request_id: request.sequence,
        connection_id: request.connection_id.0,
        query: "needle".to_owned(),
        scope: koushi_state::SearchScope::AllRooms,
        results: Vec::new(),
    });
    assert!(
        effects
            .iter()
            .any(|effect| matches!(effect, AppEffect::PublishSearchResults { .. })),
        "an admitted result asks for publication"
    );
    actor.publish_admitted_search_results(request.sequence, &[]);

    let published = event_rx
        .try_recv()
        .expect("an admitted result must publish");
    assert!(
        matches!(
            published,
            CoreEvent::Search(koushi_protocol::event::SearchEvent::Results {
                request_id: published_request,
                ..
            }) if published_request == request
        ),
        "unexpected event: {published:?}"
    );
    assert!(
        event_rx.try_recv().is_err(),
        "an admitted result publishes exactly once"
    );
}

#[tokio::test]
async fn same_batch_select_room_settles_only_final_selection() {
    let data_dir = tempfile::tempdir().expect("runtime data directory");
    let (account_tx, _account_rx) = mpsc::channel(16);
    let (navigation_projection, navigation_projection_rx) =
        crate::timeline::NavigationProjectionIngress::channel();
    drop(navigation_projection_rx);
    let account_actor =
        AccountActorHandle::for_app_actor_test(account_tx, navigation_projection.clone());

    let session = SessionInfo {
        homeserver: "https://example.invalid".to_owned(),
        user_id: "@synthetic:example.invalid".to_owned(),
        device_id: "SYNTHETIC".to_owned(),
        authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
    };
    let session_key = session_key_id_from_info(&session);
    let first_room = "!first:example.invalid";
    let second_room = "!second:example.invalid";
    let mut state = AppState {
        session: SessionState::Ready(session),
        rooms: vec![
            unread_diagnostic_room(first_room),
            unread_diagnostic_room(second_room),
        ]
        .into(),
        ..AppState::default()
    };
    // Exercise the defensive case where the first selection was already
    // active at reduce time but is replaced before this batch publishes.
    state.navigation.active_room_id = Some(first_room.to_owned());

    let (command_tx, command_rx) = mpsc::channel(1);
    let (action_tx, action_rx) = mpsc::channel(1);
    let (_injected_action_tx, injected_action_rx) = mpsc::channel(1);
    let (_composer_draft_test_tx, composer_draft_test_rx) = mpsc::channel(1);
    let (event_tx, mut event_rx) = broadcast::channel(16);
    let (snapshot_tx, mut snapshot_rx) = watch::channel(VersionedAppStateSnapshot {
        generation: 0,
        state: state.clone(),
    });
    let first_request = RequestId {
        connection_id: RuntimeConnectionId(92),
        sequence: 1,
    };
    let second_request = RequestId {
        connection_id: RuntimeConnectionId(92),
        sequence: 2,
    };
    let already_active_request = RequestId {
        connection_id: RuntimeConnectionId(92),
        sequence: 3,
    };
    let mut pending_select = HashMap::new();
    pending_select.insert(
        first_room.to_owned(),
        std::collections::VecDeque::from([first_request]),
    );
    pending_select.insert(
        second_room.to_owned(),
        std::collections::VecDeque::from([second_request, already_active_request]),
    );
    let composer_draft_leases = Arc::new(ComposerDraftLeaseRegistry::new());
    let composer_draft_lease_changes = composer_draft_leases.subscribe();
    let (composer_draft_rejected_tx, composer_draft_rejected_rx) = mpsc::unbounded_channel();
    let (_focused_projection_tx, focused_projection_rx) = mpsc::unbounded_channel();
    let (event_navigation_prepared_tx, event_navigation_prepared_rx) = mpsc::unbounded_channel();
    let notification_delivery =
        crate::notification_delivery::channel::NotificationDeliveryChannel::new();
    let (notification_delivery_outcome_tx, notification_delivery_outcome_rx) = mpsc::channel(1);
    let (gif_picker_outcome_tx, gif_picker_outcome_rx) = mpsc::unbounded_channel();
    let actor = AppActor {
        view_scopes: crate::view_scope_lifecycle::ViewScopeRegistry::default(),
        sliding_sync_diagnostics: crate::SlidingSyncDiagnostics::default(),
        command_tx: command_tx.downgrade(),
        command_rx,
        action_rx,
        injected_action_rx: Some(injected_action_rx),
        event_navigation_prepared_tx,
        event_navigation_prepared_rx,
        pending_event_navigation: None,
        event_navigation_task: None,
        event_navigation_deadline_task: None,
        focused_projection_rx: Some(focused_projection_rx),
        composer_draft_test_rx,
        event_tx,
        snapshot_tx,
        room_event_view: RoomEventViewState::from_rooms(&state.rooms),
        state,
        settings_store: SettingsStore::new(data_dir.path()),
        settings_load_status: SettingsLoadStatus::Loaded,
        settings_updates: None,
        composer_draft_store_actor: StoreActor::new(data_dir.path().to_owned()),
        composer_draft_load_status: ComposerDraftLoadStatus::Loaded(session_key.clone()),
        composer_draft_reload_required: false,
        navigation_loaded_for: Some(session_key.clone()),
        navigation_persistence_status: NavigationPersistenceStatus::Loaded(session_key.clone()),
        scheduled_sends_loaded_for: Some(session_key.clone()),
        indexing_policy: indexing_policy::IndexingPolicyOwner::loaded_for_test(session_key),
        room_activity_loaded_for: None,
        account_settings_loaded_for: None,
        state_generation: 0,
        session_revision: Some(0),
        active_search_request: None,
        pending_composer_draft_persist: None,
        pending_navigation_persist: None,
        composer_draft_leases,
        composer_draft_lease_changes,
        composer_draft_rejected_tx,
        composer_draft_rejected_rx,
        pending_composer_acceptances: HashMap::new(),
        pending_command_admissions: Vec::new(),
        pending_direct_thread_replies: Default::default(),
        account_work: crate::account_work::AccountWorkScheduler::default(),
        account_actor,
        activity_projection: ActivityProjection::default(),
        unread_trace_ledger: Default::default(),
        activity_resolution_generation: 0,
        deferred_account_dispatch: Default::default(),
        next_internal_request_sequence: 1,
        navigation_projection_generation: 0,
        pending_select,
        pending_focused_navigation: None,
        latest_focused_projection_generation: HashMap::new(),
        pending_date_navigation_request_id: None,
        cancelled_date_navigation_request_id: None,
        notification_delivery,
        notification_delivery_sends: Vec::new(),
        notification_delivery_outcome_tx,
        notification_delivery_outcome_rx,
        gif_picker_tasks: Vec::new(),
        gif_picker_key_epoch: 0,
        gif_picker_outcome_tx,
        gif_picker_outcome_rx,
    };
    let actor_task = executor::spawn(actor.run());

    action_tx
        .send(vec![
            AppAction::SelectRoom {
                room_id: first_room.to_owned(),
            },
            AppAction::SelectRoom {
                room_id: second_room.to_owned(),
            },
        ])
        .await
        .expect("inject same-batch room selections");

    let outcomes = executor::timeout(Duration::from_secs(1), async {
        let mut outcomes = Vec::new();
        while outcomes.len() < 2 {
            if let CoreEvent::IntentLifecycle {
                request_id,
                outcome,
                ..
            } = event_rx.recv().await.expect("event stream remains open")
            {
                outcomes.push((request_id, outcome));
            }
        }
        outcomes
    })
    .await
    .expect("both selections must settle");
    assert_eq!(
        outcomes,
        vec![
            (
                first_request,
                IntentOutcome::FailedNoOp(IntentNoOpReason::Superseded),
            ),
            (second_request, IntentOutcome::Committed),
        ]
    );

    snapshot_rx
        .changed()
        .await
        .expect("snapshot channel remains open");
    assert_eq!(
        snapshot_rx
            .borrow()
            .state
            .navigation
            .active_room_id
            .as_deref(),
        Some(second_room)
    );
    assert_eq!(snapshot_rx.borrow().generation, 1);

    action_tx
        .send(vec![AppAction::SelectRoom {
            room_id: second_room.to_owned(),
        }])
        .await
        .expect("inject already-active selection");
    let no_op = executor::timeout(Duration::from_secs(1), event_rx.recv())
        .await
        .expect("already-active intent must settle")
        .expect("event stream remains open");
    assert!(matches!(
        no_op,
        CoreEvent::IntentLifecycle {
            request_id,
            outcome: IntentOutcome::BenignNoOp(IntentNoOpReason::AlreadyActive),
            published_generation: 1,
        } if request_id == already_active_request
    ));
    assert_eq!(
        snapshot_rx.borrow().generation,
        1,
        "a no-op settlement must not fabricate a new StateDelta"
    );

    actor_task.abort();
    drop(command_tx);
    drop(action_tx);
}

#[test]
fn bootstrap_cross_signing_command_projects_pending_state_before_account_route() {
    let request_id = RequestId {
        connection_id: RuntimeConnectionId(1),
        sequence: 6,
    };
    assert_eq!(
        account_command_projected_action(&AccountCommand::BootstrapCrossSigning {
            request_id,
            auth: None,
        }),
        Some(AppAction::BootstrapCrossSigningRequested { request_id: 6 })
    );
}

#[test]
fn contact_security_commands_project_checking_and_close_before_account_route() {
    let request_id = RequestId {
        connection_id: RuntimeConnectionId(1),
        sequence: 12,
    };
    let load = AccountCommand::ContactSecurity {
        request_id,
        request: koushi_protocol::command::ContactSecurityRequest::Load {
            user_id: "@bob:example.test".to_owned(),
        },
    };
    assert_eq!(
        account_command_projected_action(&load),
        Some(AppAction::ContactSecurityLoadRequested {
            request_id: 12,
            user_id: "@bob:example.test".to_owned(),
        })
    );
    let debug = format!("{load:?}");
    assert!(!debug.contains("bob"), "{debug}");
    let verify = AccountCommand::ContactSecurity {
        request_id,
        request: koushi_protocol::command::ContactSecurityRequest::RequestVerification {
            user_id: "@bob:example.test".to_owned(),
        },
    };
    assert_eq!(
        account_command_projected_action(&verify),
        Some(AppAction::VerificationRequestSent {
            request_id: 12,
            target: koushi_state::VerificationTarget {
                user_id: "@bob:example.test".to_owned(),
                device_id: String::new(),
            },
        })
    );
    let debug = format!("{verify:?}");
    assert!(!debug.contains("bob"), "{debug}");
    assert_eq!(
        account_command_projected_action(&AccountCommand::ContactSecurity {
            request_id,
            request: koushi_protocol::command::ContactSecurityRequest::Close,
        }),
        Some(AppAction::ContactSecurityClosed)
    );
}

#[test]
fn refused_verify_user_reports_the_active_verification_not_a_missing_session() {
    let request_id = RequestId {
        connection_id: RuntimeConnectionId(1),
        sequence: 13,
    };
    let verify = AccountCommand::ContactSecurity {
        request_id,
        request: koushi_protocol::command::ContactSecurityRequest::RequestVerification {
            user_id: "@bob:example.test".to_owned(),
        },
    };
    let mut state = AppState {
        session: SessionState::Ready(koushi_state::SessionInfo {
            homeserver: "https://example.test".to_owned(),
            user_id: "@me:example.test".to_owned(),
            device_id: "DEVICE".to_owned(),
            authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
        }),
        ..AppState::default()
    };
    koushi_state::reduce(
        &mut state,
        AppAction::VerificationRequested {
            request_id: 70,
            target: koushi_state::VerificationTarget {
                user_id: "@alice:example.test".to_owned(),
                device_id: "ALICEDEVICE".to_owned(),
            },
        },
    );
    assert_eq!(
        contact_security_projection_failure(&state, &verify),
        Some(CoreFailure::VerificationInProgress)
    );
    // Without a ready session the refusal stays SessionRequired.
    assert_eq!(
        contact_security_projection_failure(&AppState::default(), &verify),
        None
    );
}

#[test]
fn identity_reset_auth_command_projects_pending_state_before_routing() {
    let request_id = RequestId {
        connection_id: RuntimeConnectionId(1),
        sequence: 7,
    };
    let flow_id = 99;

    assert_eq!(
        account_command_projected_action(&AccountCommand::SubmitIdentityResetAuth {
            request_id,
            flow_id,
            request: koushi_state::IdentityResetAuthRequest::OAuthApproved,
        }),
        Some(AppAction::ResetIdentityAuthSubmitted {
            request_id: flow_id
        })
    );
}

#[test]
fn oidc_completion_has_no_speculative_appactor_projection() {
    let request_id = RequestId {
        connection_id: RuntimeConnectionId(1),
        sequence: 8,
    };

    assert_eq!(
        account_command_projected_action(&AccountCommand::CompleteOidcLogin {
            request_id,
            callback_url: "koushi-desktop://auth/callback?code=secret".to_owned(),
            platform: koushi_state::DisplayPlatform::Linux,
        }),
        None
    );
}

#[test]
fn change_homeserver_has_no_speculative_app_projection() {
    let command = AccountCommand::ChangeHomeserver {
        request_id: RequestId {
            connection_id: RuntimeConnectionId(4),
            sequence: 12,
        },
    };

    assert_eq!(account_command_projected_action(&command), None);
}

#[test]
fn oidc_authorization_start_keeps_the_discovered_methods() {
    // Nothing answers a discovery that a browser start would begin, so the
    // sign-in screen would lose its methods and the way to cancel.
    let request_id = RequestId {
        connection_id: RuntimeConnectionId(1),
        sequence: 7,
    };

    assert_eq!(
        account_command_projected_action(&AccountCommand::StartOidcLogin {
            request_id,
            homeserver: "https://matrix.example.org".to_owned(),
            method: koushi_state::DelegatedAuthMethod::OAuth,
            redirect_uri: "com.github.shinaoka.koushi-matrix:/auth/callback".to_owned(),
            create_account: false,
            device_display_name: None,
        }),
        None
    );
}

#[test]
fn restore_key_backup_command_projects_state_without_recovery_secret() {
    let request_id = RequestId {
        connection_id: RuntimeConnectionId(1),
        sequence: 9,
    };

    assert_eq!(
        account_command_projected_action(&AccountCommand::RestoreKeyBackup {
            request_id,
            version: Some("backup-version-1".to_owned()),
            request: koushi_state::RecoveryRequest {
                secret: koushi_state::AuthSecret::new("recovery secret"),
            },
        }),
        Some(AppAction::RestoreKeyBackupRequested {
            request_id: 9,
            version: Some("backup-version-1".to_owned()),
        })
    );
}

#[test]
fn reset_local_data_command_projects_resetting_state_before_routing() {
    let request_id = RequestId {
        connection_id: RuntimeConnectionId(1),
        sequence: 17,
    };

    assert_eq!(
        account_command_projected_action(&AccountCommand::ResetLocalData { request_id }),
        Some(AppAction::ResetLocalDataRequested { request_id: 17 })
    );
}

#[test]
fn device_cleanup_commands_project_correlated_pending_state_before_routing() {
    let start_request_id = RequestId {
        connection_id: RuntimeConnectionId(1),
        sequence: 21,
    };
    let submit_request_id = RequestId {
        connection_id: RuntimeConnectionId(1),
        sequence: 22,
    };

    assert_eq!(
        account_command_projected_action(&AccountCommand::StartDeviceCleanup {
            request_id: start_request_id,
        }),
        Some(AppAction::DeviceCleanupStartRequested { request_id: 21 })
    );
    assert_eq!(
        account_command_projected_action(&AccountCommand::SubmitDeviceCleanupUia {
            request_id: submit_request_id,
            flow_id: 21,
            password: koushi_state::AuthSecret::new("private-password"),
        }),
        Some(AppAction::DeviceCleanupUiaSubmitted {
            request_id: 21,
            flow_id: 21,
        })
    );
    assert_eq!(
        account_command_projected_action(&AccountCommand::EraseDeviceCleanupLocalDataAnyway {
            request_id: submit_request_id,
        },),
        Some(AppAction::DeviceCleanupEraseLocalAnywayRequested { request_id: 22 })
    );
}

#[test]
fn device_cleanup_commands_are_admitted_from_the_provisional_gate() {
    let command = CoreCommand::Account(AccountCommand::StartDeviceCleanup {
        request_id: RequestId {
            connection_id: RuntimeConnectionId(1),
            sequence: 23,
        },
    });
    let session = SessionState::AwaitingVerification {
        info: koushi_state::SessionInfo {
            homeserver: "https://example.invalid".to_owned(),
            user_id: "@user:example.invalid".to_owned(),
            device_id: "DEVICE".to_owned(),
            authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
        },
        gate: koushi_state::VerificationGateState {
            methods: vec![],
            account_kind: koushi_state::VerificationAccountKind::ExistingIdentity,
            failure: Some(koushi_state::VerificationGateFailureKind::Sdk),
            backed_up_keys: None,
        },
    };

    assert!(is_verification_gate_command(&command, &session));
}

#[test]
fn profile_commands_project_pending_state_without_display_name_or_avatar_bytes() {
    let display_request_id = RequestId {
        connection_id: RuntimeConnectionId(1),
        sequence: 13,
    };
    let avatar_request_id = RequestId {
        connection_id: RuntimeConnectionId(1),
        sequence: 14,
    };

    assert_eq!(
        account_command_projected_action(&AccountCommand::SetDisplayName {
            request_id: display_request_id,
            display_name: Some("Private Display".to_owned()),
        }),
        Some(AppAction::ProfileUpdateRequested {
            request_id: 13,
            request: ProfileUpdateRequest::SetDisplayName {
                display_name: Some("Private Display".to_owned()),
            },
        })
    );

    assert_eq!(
        account_command_projected_action(&AccountCommand::SetAvatar {
            request_id: avatar_request_id,
            request: koushi_protocol::command::SetAvatarRequest {
                mime_type: "image/png".to_owned(),
                bytes: vec![1, 2, 3, 4],
            },
        }),
        Some(AppAction::ProfileUpdateRequested {
            request_id: 14,
            request: ProfileUpdateRequest::SetAvatar {
                mime_type: "image/png".to_owned(),
                byte_count: 4,
            },
        })
    );
}

#[test]
fn local_user_alias_command_projects_pending_state_without_leaking_alias() {
    let request_id = RequestId {
        connection_id: RuntimeConnectionId(1),
        sequence: 15,
    };

    assert_eq!(
        account_command_projected_action(&AccountCommand::SetLocalUserAlias {
            request_id,
            user_id: "@private:example.invalid".to_owned(),
            alias: Some("Private Alias".to_owned()),
        }),
        Some(AppAction::LocalUserAliasUpdateRequested {
            request_id: 15,
            user_id: "@private:example.invalid".to_owned(),
            alias: Some("Private Alias".to_owned()),
        })
    );
}

#[test]
fn verification_followup_commands_project_flow_id_without_speculative_cancel() {
    let request_id = RequestId {
        connection_id: RuntimeConnectionId(1),
        sequence: 9,
    };
    let flow_id = 42;

    assert_eq!(
        account_command_projected_action(&AccountCommand::AcceptVerification {
            request_id,
            flow_id,
        }),
        Some(AppAction::VerificationAccepted {
            request_id: flow_id,
        })
    );
    assert_eq!(
        account_command_projected_action(&AccountCommand::ConfirmSasVerification {
            request_id,
            flow_id,
        }),
        Some(AppAction::VerificationConfirmed {
            request_id: flow_id,
        })
    );
    assert_eq!(
        account_command_projected_action(&AccountCommand::CancelVerification {
            request_id,
            flow_id,
            reason: koushi_state::VerificationCancelReason::User,
        }),
        None
    );
}

#[test]
fn trust_discovery_retry_is_admitted_only_in_retryable_gate_states() {
    let command = CoreCommand::Account(AccountCommand::RetryCurrentDeviceTrustDiscovery {
        request_id: RequestId {
            connection_id: RuntimeConnectionId(1),
            sequence: 77,
        },
    });
    let info = SessionInfo {
        homeserver: "https://example.invalid".into(),
        user_id: "@me:example.invalid".into(),
        device_id: "DEVICE".into(),
        authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
    };
    let gate = koushi_state::VerificationGateState {
        methods: vec![],
        account_kind: koushi_state::VerificationAccountKind::ExistingIdentity,
        failure: Some(koushi_state::VerificationGateFailureKind::Network),
        backed_up_keys: None,
    };
    assert!(is_verification_gate_command(
        &command,
        &SessionState::Provisional {
            info: info.clone(),
            phase: koushi_state::ProvisionalPhase::RecheckingTrust {
                failure: Some(koushi_state::VerificationGateFailureKind::Network)
            }
        }
    ));
    assert!(is_verification_gate_command(
        &command,
        &SessionState::AwaitingVerification {
            info: info.clone(),
            gate: gate.clone()
        }
    ));
    assert!(!is_verification_gate_command(
        &command,
        &SessionState::Verifying {
            info,
            gate,
            method: koushi_state::VerificationMethod::RecoveryKey,
            flow_id: 77,
            sas_emojis: vec![]
        }
    ));
}

#[test]
fn local_data_reset_is_admitted_through_the_verification_gate() {
    let command = CoreCommand::Account(AccountCommand::ResetLocalData {
        request_id: RequestId {
            connection_id: RuntimeConnectionId(1),
            sequence: 78,
        },
    });
    let info = SessionInfo {
        homeserver: "https://example.invalid".into(),
        user_id: "@me:example.invalid".into(),
        device_id: "DEVICE".into(),
        authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
    };
    let gate = koushi_state::VerificationGateState {
        methods: vec![],
        account_kind: koushi_state::VerificationAccountKind::ExistingIdentity,
        failure: Some(koushi_state::VerificationGateFailureKind::Sdk),
        backed_up_keys: None,
    };

    assert!(is_verification_gate_command(
        &command,
        &SessionState::Provisional {
            info: info.clone(),
            phase: koushi_state::ProvisionalPhase::DiscoveringMethods,
        }
    ));
    assert!(is_verification_gate_command(
        &command,
        &SessionState::AwaitingVerification {
            info: info.clone(),
            gate: gate.clone(),
        }
    ));
    assert!(is_verification_gate_command(
        &command,
        &SessionState::Verifying {
            info,
            gate,
            method: koushi_state::VerificationMethod::RecoveryKey,
            flow_id: 78,
            sas_emojis: vec![],
        }
    ));
    assert!(!is_verification_gate_command(
        &command,
        &SessionState::SignedOut
    ));
}

#[test]
fn a_reset_and_its_key_import_are_admitted_only_at_the_gate_of_an_existing_identity() {
    let request_id = RequestId {
        connection_id: RuntimeConnectionId(1),
        sequence: 80,
    };
    let commands = [
        AccountCommand::ResetIdentity { request_id },
        AccountCommand::ImportMigratedRoomKeys { request_id },
        AccountCommand::SubmitIdentityResetAuth {
            request_id,
            flow_id: 80,
            request: koushi_state::IdentityResetAuthRequest::OAuthApproved,
        },
        AccountCommand::CancelIdentityReset {
            request_id,
            flow_id: 80,
        },
    ];
    let info = SessionInfo {
        homeserver: "https://example.invalid".into(),
        user_id: "@me:example.invalid".into(),
        device_id: "DEVICE".into(),
        authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
    };
    for command in commands.map(CoreCommand::Account) {
        for (account_kind, admitted) in [
            (
                koushi_state::VerificationAccountKind::ExistingIdentity,
                true,
            ),
            (koushi_state::VerificationAccountKind::NewIdentity, false),
            (koushi_state::VerificationAccountKind::Unknown, false),
        ] {
            let session = SessionState::AwaitingVerification {
                info: info.clone(),
                gate: koushi_state::VerificationGateState {
                    methods: vec![],
                    account_kind,
                    failure: None,
                    backed_up_keys: None,
                },
            };
            assert_eq!(
                is_verification_gate_command(&command, &session),
                admitted,
                "{account_kind:?}"
            );
        }
        assert!(!is_verification_gate_command(
            &command,
            &SessionState::SignedOut
        ));
    }
}

#[test]
fn a_kept_recovery_key_is_used_at_the_gate_and_kept_while_it_is_revealed() {
    use koushi_protocol::command::{KeptRecoveryKeyOperation as Kept, RecoveryKeyQuestionStep};
    let request_id = RequestId {
        connection_id: RuntimeConnectionId(1),
        sequence: 81,
    };
    let info = SessionInfo {
        homeserver: "https://example.invalid".into(),
        user_id: "@me:example.invalid".into(),
        device_id: "DEVICE".into(),
        authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
    };
    let gate = koushi_state::VerificationGateState {
        methods: vec![],
        account_kind: koushi_state::VerificationAccountKind::ExistingIdentity,
        failure: None,
        backed_up_keys: None,
    };
    let verifying = SessionState::AwaitingVerification {
        info: info.clone(),
        gate: gate.clone(),
    };
    let revealed = SessionState::AwaitingBootstrapConfirmation {
        info,
        gate,
        flow_id: 1,
    };
    let request = koushi_state::RecoveryRequest {
        secret: koushi_state::AuthSecret::new("synthetic key"),
    };
    for (operation, while_verifying, while_revealed) in [
        (Kept::Inspect, true, false),
        (Kept::RecoverAndKeep { request }, true, false),
        (Kept::RecoverWithKept, true, false),
        (
            Kept::KeepRevealed {
                reveal_request_id: 1,
            },
            false,
            true,
        ),
        (Kept::Forget, true, true),
    ] {
        let command = CoreCommand::Account(AccountCommand::KeptRecoveryKey {
            request_id,
            operation,
        });
        assert!(!format!("{command:?}").contains("synthetic key"));
        assert_eq!(
            [&verifying, &revealed, &SessionState::SignedOut]
                .map(|session| is_verification_gate_command(&command, session)),
            [while_verifying, while_revealed, false],
            "{command:?}"
        );
    }
    // Nobody is asked before there is a session.
    let question = CoreCommand::Account(AccountCommand::RecoveryKeyQuestion {
        request_id,
        step: RecoveryKeyQuestionStep::Check,
    });
    assert!(!is_verification_gate_command(&question, &verifying));
}

#[test]
fn device_cleanup_is_not_admitted_while_verification_owns_the_gate() {
    let command = CoreCommand::Account(AccountCommand::StartDeviceCleanup {
        request_id: RequestId {
            connection_id: RuntimeConnectionId(1),
            sequence: 79,
        },
    });
    let info = SessionInfo {
        homeserver: "https://example.invalid".into(),
        user_id: "@me:example.invalid".into(),
        device_id: "DEVICE".into(),
        authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
    };
    let gate = koushi_state::VerificationGateState {
        methods: vec![koushi_state::VerificationMethodCapability::RecoveryKey],
        account_kind: koushi_state::VerificationAccountKind::ExistingIdentity,
        failure: Some(koushi_state::VerificationGateFailureKind::Sdk),
        backed_up_keys: None,
    };

    assert!(is_verification_gate_command(
        &command,
        &SessionState::AwaitingVerification {
            info: info.clone(),
            gate: gate.clone(),
        }
    ));
    assert!(!is_verification_gate_command(
        &command,
        &SessionState::Verifying {
            info,
            gate,
            method: koushi_state::VerificationMethod::RecoveryKey,
            flow_id: 79,
            sas_emojis: vec![],
        }
    ));
}

#[test]
fn gate_sas_and_bootstrap_commands_project_only_opaque_flow_state() {
    let request_id = RequestId {
        connection_id: RuntimeConnectionId(5),
        sequence: 90,
    };
    assert_eq!(
        account_command_projected_action(&AccountCommand::StartOwnUserSas {
            request_id,
            flow_id: 31,
        }),
        Some(AppAction::VerificationMethodSubmitted {
            method: koushi_state::VerificationMethod::ExistingDeviceSas,
            flow_id: 31,
        })
    );
    let debug = format!(
        "{:?}",
        AccountCommand::StartOwnUserSas {
            request_id,
            flow_id: 31,
        }
    );
    assert!(!debug.contains('@'));
    assert!(!debug.contains("DEVICE"));
    let bootstrap_debug = format!(
        "{:?}",
        AccountCommand::StartSessionBootstrap {
            request_id,
            flow_id: 32,
            auth: Some(koushi_state::AuthSecret::new("private-auth")),
            passphrase: Some(koushi_state::AuthSecret::new("private-passphrase")),
        }
    );
    for forbidden in ["private-auth", "private-passphrase", "/private/"] {
        assert!(!bootstrap_debug.contains(forbidden));
    }
}

fn thread_key(root_event_id: &str) -> TimelineKey {
    TimelineKey {
        account_key: AccountKey("@alice:example.invalid".to_owned()),
        kind: TimelineKind::Thread {
            room_id: "!room:example.invalid".to_owned(),
            root_event_id: root_event_id.to_owned(),
        },
    }
}

#[tokio::test]
async fn authoritative_trust_runs_through_app_actor_ack_and_restarts_real_children() {
    use std::io::{Read, Write};

    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let homeserver = format!("http://{}", listener.local_addr().expect("address"));
    // Release builds can make more than 4096 sync requests during the trust
    // transition. Keep the fixture alive for the runtime's lifetime instead
    // of turning healthy sync into a network failure at an arbitrary count.
    struct FixtureServer {
        stop: Arc<std::sync::atomic::AtomicBool>,
        address: std::net::SocketAddr,
        thread: Option<std::thread::JoinHandle<()>>,
    }
    impl Drop for FixtureServer {
        fn drop(&mut self) {
            self.stop.store(true, std::sync::atomic::Ordering::Release);
            // Wake the blocking accept so the fixture can release its port.
            let _ = std::net::TcpStream::connect(self.address);
            if let Some(thread) = self.thread.take() {
                thread.join().expect("fixture server stopped");
            }
        }
    }
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let server_stop = stop.clone();
    let address = listener.local_addr().expect("address");
    let identity = matrix_sdk_test::test_json::keys_query_sets::KeyQueryResponseTemplate::new(
        "@fixture-user:example.invalid"
            .try_into()
            .expect("fixture user"),
    )
    .with_cross_signing_keys(
        vodozemac::Ed25519SecretKey::from_slice(&[1; 32]),
        vodozemac::Ed25519SecretKey::from_slice(&[2; 32]),
        vodozemac::Ed25519SecretKey::from_slice(&[3; 32]),
    )
    .build_response();
    let identity = Arc::new(matrix_sdk_test::ruma_response_to_json(identity));
    let uploaded_device_keys = Arc::new(std::sync::Mutex::new(None::<serde_json::Value>));
    let server_thread = std::thread::spawn(move || {
        loop {
            let Ok((mut stream, _)) = listener.accept() else {
                return;
            };
            if server_stop.load(std::sync::atomic::Ordering::Acquire) {
                break;
            }
            let identity = identity.clone();
            let uploaded_device_keys = uploaded_device_keys.clone();
            std::thread::spawn(move || {
                let mut request = Vec::new();
                let mut buffer = [0_u8; 4096];
                loop {
                    let Ok(count) = stream.read(&mut buffer) else {
                        return;
                    };
                    if count == 0 {
                        return;
                    }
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
                let keys_body;
                let body = if text.contains("/keys/upload") {
                    let body: serde_json::Value =
                        serde_json::from_str(text.split_once("\r\n\r\n").expect("request body").1)
                            .expect("upload JSON");
                    if !body["device_keys"].is_null() {
                        *uploaded_device_keys.lock().expect("device keys") =
                            Some(body["device_keys"].clone());
                    }
                    r#"{"one_time_key_counts":{}}"#
                } else if text.contains("/keys/query") {
                    let mut response = identity.as_ref().clone();
                    response["device_keys"]["@fixture-user:example.invalid"] =
                        serde_json::json!({});
                    if let Some(keys) = uploaded_device_keys.lock().expect("device keys").as_ref() {
                        let user = keys["user_id"].as_str().expect("fixture user");
                        let device = keys["device_id"].as_str().expect("fixture device");
                        response["device_keys"] = serde_json::json!({user: {device: keys}});
                    }
                    keys_body = response.to_string();
                    &keys_body
                } else if text.starts_with("GET /_matrix/client/versions ") {
                    r#"{"versions":["v1.7"],"unstable_features":{"org.matrix.simplified_msc3575":true}}"#
                } else if text.contains("/_matrix/client/") && text.contains("login") {
                    let requested_device_id = text
                        .split_once("\r\n\r\n")
                        .and_then(|(_, body)| serde_json::from_str::<serde_json::Value>(body).ok())
                        .and_then(|body| body["device_id"].as_str().map(str::to_owned))
                        .unwrap_or_else(|| "FIXTUREDEVICE".to_owned());
                    let body = format!(
                        r#"{{"access_token":"fixture-token","device_id":"{requested_device_id}","user_id":"@fixture-user:example.invalid"}}"#
                    );
                    let response = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    stream.write_all(response.as_bytes()).expect("write");
                    return;
                } else if text
                    .contains("/_matrix/client/unstable/org.matrix.simplified_msc3575/sync")
                {
                    if text.contains("\"conn_id\":\"room-list\"") {
                        r#"{"pos":"sliding-pos","lists":{"all_rooms":{"count":1,"ops":[{"op":"SYNC","range":[0,0],"room_ids":["!fixture-room:example.invalid"]}]}},"rooms":{"!fixture-room:example.invalid":{"initial":true,"required_state":[{"type":"m.room.create","state_key":"","sender":"@fixture-user:example.invalid","event_id":"$create:example.invalid","origin_server_ts":1,"content":{"creator":"@fixture-user:example.invalid","room_version":"10"}},{"type":"m.room.name","state_key":"","sender":"@fixture-user:example.invalid","event_id":"$name:example.invalid","origin_server_ts":2,"content":{"name":"Fixture room"}},{"type":"m.room.member","state_key":"@fixture-user:example.invalid","sender":"@fixture-user:example.invalid","event_id":"$member:example.invalid","origin_server_ts":3,"content":{"membership":"join"}}]}},"extensions":{}}"#
                    } else {
                        r#"{"pos":"sliding-pos"}"#
                    }
                } else if text.contains("/_matrix/client/") && text.contains("/sync") {
                    r#"{"next_batch":"batch","device_lists":{"changed":[],"left":[]},"rooms":{"invite":{},"join":{},"leave":{},"knock":{}},"to_device":{"events":[]},"presence":{"events":[]},"account_data":{"events":[]},"device_one_time_keys_count":{}}"#
                } else {
                    r#"{"errcode":"M_NOT_FOUND","error":"not found"}"#
                };
                let body = if text
                    .contains("/_matrix/client/unstable/org.matrix.simplified_msc3575/sync")
                {
                    let mut response: serde_json::Value =
                        serde_json::from_str(body).expect("sliding-sync fixture response");
                    if let Some(txn_id) = text
                        .split_once("\r\n\r\n")
                        .and_then(|(_, body)| serde_json::from_str::<serde_json::Value>(body).ok())
                        .and_then(|request| request.get("txn_id").cloned())
                    {
                        response["txn_id"] = txn_id;
                    }
                    response.to_string()
                } else {
                    body.to_owned()
                };
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                stream.write_all(response.as_bytes()).expect("write");
            });
        }
    });

    let _server = FixtureServer {
        stop,
        address,
        thread: Some(server_thread),
    };

    let data_dir = tempfile::tempdir().expect("data tempdir");
    let credential_dir = tempfile::tempdir().expect("credential tempdir");
    let runtime = CoreRuntime::start_with_data_dir_and_file_credentials(
        data_dir.path().to_path_buf(),
        credential_dir.path().to_path_buf(),
    );
    let (probe_tx, mut probe_rx) = mpsc::unbounded_channel();
    assert!(
        runtime
            .account_actor_test_handle
            .send(AccountMessage::AttachLifecycleProbe { probe_tx })
            .await
    );
    let (trust_tx, trust_rx) = mpsc::unbounded_channel();
    let updates = futures_util::stream::unfold(trust_rx, |mut rx| async move {
        rx.recv().await.map(|trust| (trust, rx))
    });
    assert!(
        runtime
            .account_actor_test_handle
            .send(AccountMessage::ConfigureTrustObservation {
                observation: koushi_sdk::CurrentDeviceTrustObservation {
                    current: koushi_state::CurrentDeviceTrustState::Unknown,
                    updates: Box::pin(updates),
                },
            })
            .await
    );
    let connection = runtime.attach();
    let request_id = connection.next_request_id();
    connection
        .command(CoreCommand::Account(AccountCommand::LoginPassword {
            request_id,
            request: koushi_state::LoginRequest {
                homeserver,
                username: "fixture-user".to_owned(),
                password: koushi_state::AuthSecret::new("synthetic-password"),
                device_display_name: Some("Runtime Trust Test".to_owned()),
            },
            platform: koushi_state::DisplayPlatform::Linux,
        }))
        .await
        .expect("login command");

    // Settle real SDK identity knowledge before driving synthetic lifecycle trust.
    wait_for_runtime_session(&runtime, "existing identity fixture", |session| {
        matches!(
            session,
            SessionState::Provisional {
                phase: koushi_state::ProvisionalPhase::DiscoveringMethods,
                ..
            }
        )
    })
    .await;
    trust_tx
        .send(koushi_state::CurrentDeviceTrustState::Verified)
        .expect("initial verified observation");
    wait_for_runtime_session(&runtime, "initial promotion", |session| {
        matches!(session, SessionState::Ready(_))
    })
    .await;
    wait_for_runtime_sync_running(&runtime, "initial promotion").await;
    assert_eq!(
        inspect_runtime_children(&runtime).await,
        (true, true, true, true)
    );
    assert_eq!(
        probe_rx.recv().await,
        Some("provisional_encryption_sync_terminated")
    );
    assert_eq!(probe_rx.recv().await, Some("ready_projection_ack"));
    assert_eq!(
        probe_rx.try_recv(),
        Err(mpsc::error::TryRecvError::Empty),
        "trust observer must remain active in Ready without another lifecycle token"
    );

    trust_tx
        .send(koushi_state::CurrentDeviceTrustState::Unverified)
        .expect("verification-gate update");
    wait_for_runtime_session(&runtime, "trust revocation gate", |session| {
        matches!(
            session,
            SessionState::Provisional {
                phase: koushi_state::ProvisionalPhase::DiscoveringMethods,
                ..
            }
        )
    })
    .await;
    assert_eq!(
        inspect_runtime_children(&runtime).await,
        (true, false, false, true)
    );
    let mut tokens = Vec::new();
    while tokens.len() < 11 {
        tokens.push(probe_rx.recv().await.expect("stop token"));
    }
    assert_eq!(tokens[0], "gate_projection_ack");
    assert!(!tokens.contains(&"provisional_encryption_sync_terminated"));
    assert!(tokens.contains(&"stop_sync_actor"));
    assert!(tokens.contains(&"stop_timeline_manager"));
    assert!(tokens.contains(&"clear_room_session"));

    trust_tx
        .send(koushi_state::CurrentDeviceTrustState::Unverified)
        .expect("duplicate verification-gate update");
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    assert!(matches!(
        runtime.snapshot_rx.borrow().state.session,
        SessionState::Provisional {
            phase: koushi_state::ProvisionalPhase::DiscoveringMethods,
            ..
        }
    ));
    assert_eq!(
        probe_rx.try_recv(),
        Err(mpsc::error::TryRecvError::Empty),
        "duplicate trust must not restart the gate transition"
    );

    trust_tx
        .send(koushi_state::CurrentDeviceTrustState::Verified)
        .expect("repromotion update");
    wait_for_runtime_session(&runtime, "verified repromotion", |session| {
        matches!(session, SessionState::Ready(_))
    })
    .await;
    wait_for_runtime_sync_running(&runtime, "verified repromotion").await;
    assert_eq!(
        inspect_runtime_children(&runtime).await,
        (true, true, true, true)
    );
    assert_eq!(
        probe_rx.recv().await,
        Some("provisional_encryption_sync_terminated")
    );
    assert_eq!(probe_rx.recv().await, Some("ready_projection_ack"));

    let before = runtime.snapshot_rx.borrow().state.session.clone();
    assert!(
        runtime
            .account_actor_test_handle
            .send(AccountMessage::CurrentDeviceTrustChanged {
                generation: 0,
                trust: koushi_state::CurrentDeviceTrustState::Unverified,
            })
            .await
    );
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    assert_eq!(
        runtime.snapshot_rx.borrow().state.session,
        before,
        "stale/wrong-account trust changed state"
    );
    runtime.shutdown_handle().abort();
}

async fn wait_for_app_actor_shutdown(runtime: &CoreRuntime) {
    tokio::time::timeout(Duration::from_secs(1), async {
        while !runtime.shutdown_handle().is_finished() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("AppActor shutdown handle should complete");
}

#[tokio::test]
async fn signed_out_shutdown_completes_app_actor_shutdown_handle() {
    let data_dir = tempfile::tempdir().expect("runtime data dir");
    let runtime = CoreRuntime::start_with_data_dir(data_dir.path().to_owned());
    let connection = runtime.attach();
    let request_id = connection.next_request_id();
    connection
        .command(CoreCommand::App(AppCommand::Shutdown { request_id }))
        .await
        .expect("signed-out shutdown command");

    wait_for_app_actor_shutdown(&runtime).await;
    runtime.shutdown().await;
}

#[tokio::test(flavor = "current_thread")]
async fn first_shutdown_publishes_preceding_state_and_ignores_duplicate_and_later_commands() {
    let data_dir = tempfile::tempdir().expect("runtime data dir");
    let runtime = CoreRuntime::start_with_data_dir(data_dir.path().to_owned());
    let mut connection = runtime.attach();
    let first_request_id = connection.next_request_id();
    let shutdown_request_id = connection.next_request_id();
    let duplicate_shutdown_request_id = connection.next_request_id();
    let later_request_id = connection.next_request_id();

    runtime
        .command_tx
        .send(CoreCommandEnvelope::Public {
            command: CoreCommand::App(AppCommand::UpdateSettings {
                request_id: first_request_id,
                patch: SettingsPatch {
                    thread_list_order: Some(koushi_state::ThreadListOrder::RootChronology),
                    ..SettingsPatch::default()
                },
            }),
            composer_permit: None,
            admission: None,
        })
        .await
        .expect("preceding command");
    runtime
        .command_tx
        .send(CoreCommandEnvelope::Public {
            command: CoreCommand::App(AppCommand::Shutdown {
                request_id: shutdown_request_id,
            }),
            composer_permit: None,
            admission: None,
        })
        .await
        .expect("first shutdown command");
    runtime
        .command_tx
        .send(CoreCommandEnvelope::Public {
            command: CoreCommand::App(AppCommand::Shutdown {
                request_id: duplicate_shutdown_request_id,
            }),
            composer_permit: None,
            admission: None,
        })
        .await
        .expect("duplicate shutdown command");
    runtime
        .command_tx
        .send(CoreCommandEnvelope::Public {
            command: CoreCommand::App(AppCommand::UpdateSettings {
                request_id: later_request_id,
                patch: SettingsPatch {
                    appearance: Some(koushi_state::AppearanceSettings {
                        theme: koushi_state::ThemePreference::Light,
                        ..Default::default()
                    }),
                    ..SettingsPatch::default()
                },
            }),
            composer_permit: None,
            admission: None,
        })
        .await
        .expect("later command");

    tokio::time::timeout(Duration::from_secs(1), async {
        loop {
            if matches!(
                connection.recv_event().await,
                Ok(CoreEvent::StateDelta(ref delta)) if delta.changed.settings.is_some()
            ) {
                break;
            }
        }
    })
    .await
    .expect("preceding settings delta must publish before shutdown completes");
    wait_for_app_actor_shutdown(&runtime).await;
    let snapshot = runtime.snapshot_rx.borrow();
    assert_eq!(
        snapshot.state.settings.values.thread_list_order,
        koushi_state::ThreadListOrder::RootChronology
    );
    assert_eq!(
        snapshot.state.settings.values.appearance.theme,
        koushi_state::ThemePreference::System,
        "commands queued after the first Shutdown must not be handled"
    );
    drop(snapshot);
    runtime.shutdown().await;
}

#[tokio::test]
async fn command_turn_publishes_before_dequeuing_command_33() {
    let data_dir = tempfile::tempdir().expect("runtime data dir");
    let runtime = CoreRuntime::start_with_data_dir(data_dir.path().to_owned());
    let mut connection = runtime.attach();

    // No await until all envelopes are queued on this current-thread runtime.
    for index in 0..33 {
        let patch = if index < 32 {
            SettingsPatch {
                thread_list_order: Some(koushi_state::ThreadListOrder::RootChronology),
                ..SettingsPatch::default()
            }
        } else {
            SettingsPatch {
                appearance: Some(koushi_state::AppearanceSettings {
                    theme: koushi_state::ThemePreference::Light,
                    ..Default::default()
                }),
                ..SettingsPatch::default()
            }
        };
        runtime
            .command_tx
            .try_send(CoreCommandEnvelope::Public {
                command: CoreCommand::App(AppCommand::UpdateSettings {
                    request_id: connection.next_request_id(),
                    patch,
                }),
                composer_permit: None,
                admission: None,
            })
            .expect("queued settings command");
    }
    runtime
        .command_tx
        .try_send(CoreCommandEnvelope::Public {
            command: CoreCommand::App(AppCommand::Shutdown {
                request_id: connection.next_request_id(),
            }),
            composer_permit: None,
            admission: None,
        })
        .expect("queued shutdown barrier");

    for expected_theme in [
        koushi_state::ThemePreference::System,
        koushi_state::ThemePreference::Light,
    ] {
        let settings = tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                if let CoreEvent::StateDelta(delta) = connection
                    .recv_event()
                    .await
                    .expect("settings event before shutdown")
                    && let Some(settings) = delta.changed.settings
                {
                    break settings;
                }
            }
        })
        .await
        .expect("bounded settings publication");
        assert_eq!(
            settings.values.thread_list_order,
            koushi_state::ThreadListOrder::RootChronology
        );
        assert_eq!(
            settings.values.appearance.theme, expected_theme,
            "the first turn must publish before command 33 changes app appearance"
        );
    }
    wait_for_app_actor_shutdown(&runtime).await;
    {
        let snapshot = runtime.snapshot_rx.borrow();
        assert_eq!(
            snapshot.state.settings.values.thread_list_order,
            koushi_state::ThreadListOrder::RootChronology
        );
        assert_eq!(
            snapshot.state.settings.values.appearance.theme,
            koushi_state::ThemePreference::Light
        );
    }
    runtime.shutdown().await;
}

#[tokio::test]
async fn explicit_shutdown_is_a_barrier_before_same_data_dir_reopen() {
    let data_dir = tempfile::tempdir().expect("runtime data dir");
    let runtime = CoreRuntime::start_with_data_dir(data_dir.path().to_owned());
    let connection = runtime.attach();
    drop(connection);
    tokio::time::timeout(Duration::from_secs(3), runtime.shutdown())
        .await
        .expect("first runtime shutdown barrier");

    let reopened = CoreRuntime::start_with_data_dir(data_dir.path().to_owned());
    let connection = reopened.attach();
    drop(connection);
    tokio::time::timeout(Duration::from_secs(3), reopened.shutdown())
        .await
        .expect("reopened runtime shutdown barrier");
}

async fn inspect_runtime_children(runtime: &CoreRuntime) -> (bool, bool, bool, bool) {
    let (response, result) = oneshot::channel();
    assert!(
        runtime
            .account_actor_test_handle
            .send(AccountMessage::InspectSessionRuntime { response })
            .await
    );
    result.await.expect("runtime inspection")
}

async fn wait_for_runtime_session(
    runtime: &CoreRuntime,
    stage: &'static str,
    predicate: impl Fn(&SessionState) -> bool,
) {
    let mut snapshot_rx = runtime.snapshot_rx.clone();
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            if predicate(&snapshot_rx.borrow().state.session) {
                return;
            }
            snapshot_rx
                .changed()
                .await
                .unwrap_or_else(|_| panic!("snapshot channel closed during {stage}"));
        }
    })
    .await
    .unwrap_or_else(|_| panic!("session transition timed out during {stage}"));
}

#[tokio::test]
async fn avatar_thumbnail_updated_settles_activity_sender_avatar_copies() {
    let data_dir = tempfile::tempdir().unwrap();
    let room_id = "!room:example.org";
    let sender_id = "@sender:example.org";
    let mxc_uri = "mxc://example.org/sender-avatar";
    let state = AppState {
        session: SessionState::Ready(SessionInfo {
            homeserver: "https://example.invalid".into(),
            user_id: "@owner:example.org".into(),
            device_id: "DEVICE".into(),
            authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
        }),
        ..AppState::default()
    };
    let (
        mut actor,
        _commands,
        _actions,
        _account,
        _events,
        _snapshots,
        _navigation,
        _prepared,
        _focused,
    ) = app_actor_event_navigation_fixture(data_dir.path(), state);
    actor.state.rooms = (vec![unread_diagnostic_room(room_id)]).into();
    let mut row = koushi_state::ActivityRow::event(
        room_id.to_owned(),
        "$event:example.org".to_owned(),
        Some(sender_id.to_owned()),
        "Synthetic room".to_owned(),
        Some("Member 1".to_owned()),
        Some("Synthetic body".to_owned()),
        42,
        false,
        false,
    );
    row.sender_avatar = Some(koushi_state::AvatarImage {
        mxc_uri: mxc_uri.to_owned(),
        thumbnail: koushi_state::AvatarThumbnailState::NotRequested,
    });
    actor.activity_projection.ingest(vec![row]);
    let ready = koushi_state::AvatarThumbnailState::Ready {
        source_ref: "avatar/0123456789abcdef".to_owned(),
        width: Some(32),
        height: Some(32),
        mime_type: Some("image/png".to_owned()),
    };
    let _ = actor.reduce_app_action_state(AppAction::AvatarThumbnailUpdated {
        mxc_uri: mxc_uri.to_owned(),
        thumbnail: ready.clone(),
    });

    let (recent, _unread, _excluded) = actor.activity_projection.snapshot(&actor.state);

    assert_eq!(recent.rows.len(), 1);
    assert_eq!(
        recent.rows[0]
            .sender_avatar
            .as_ref()
            .map(|avatar| &avatar.thumbnail),
        Some(&ready),
        "a cached Activity row avatar is an owned copy and must settle from AvatarThumbnailUpdated"
    );

    let _ = actor.reduce_app_action_state(AppAction::AvatarThumbnailUpdated {
        mxc_uri: mxc_uri.to_owned(),
        thumbnail: koushi_state::AvatarThumbnailState::NotRequested,
    });
    let (recent, _unread, _excluded) = actor.activity_projection.snapshot(&actor.state);
    assert_eq!(
        recent.rows[0]
            .sender_avatar
            .as_ref()
            .map(|avatar| &avatar.thumbnail),
        Some(&koushi_state::AvatarThumbnailState::NotRequested),
        "a retired source must not leave the cached Activity row Ready"
    );
}

#[tokio::test]
async fn receipt_resolution_borrows_current_alias_without_publishing_global_state() {
    let data_dir = tempfile::tempdir().unwrap();
    let state = AppState {
        session: SessionState::Ready(SessionInfo {
            homeserver: "https://example.invalid".into(),
            user_id: "@owner:example.org".into(),
            device_id: "DEVICE".into(),
            authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
        }),
        ..AppState::default()
    };
    let (
        mut actor,
        _commands,
        _actions,
        mut account,
        _events,
        snapshots,
        _navigation,
        _prepared,
        _focused,
    ) = app_actor_event_navigation_fixture(data_dir.path(), state);
    actor
        .state
        .profile
        .local_aliases
        .insert("@reader:example.org".into(), "Current alias".into());
    let source = koushi_protocol::view::ReceiptSourceRef {
        timeline: koushi_protocol::view::TimelineViewSource {
            key: TimelineKey::room(
                koushi_protocol::AccountKey("@owner:example.org".into()),
                "!room:example.org",
            ),
            projection_request_id: RequestId {
                connection_id: koushi_protocol::RuntimeConnectionId(1),
                sequence: 2,
            },
            generation: TimelineGeneration(3),
        },
        event_id: "$event".into(),
    };
    actor.state.profile.users.insert(
        "@reader:example.org".into(),
        UserProfile {
            user_id: "@reader:example.org".into(),
            display_name: Some("Current global".into()),
            display_label: String::new(),
            original_display_label: String::new(),
            mention_search_terms: Vec::new(),
            avatar: None,
        },
    );
    actor.state.settings.values.locale.language_tag = Some("ja-JP".into());
    let mut window = crate::timeline::RawReceiptWindow {
        total_count: 1500,
        start: 0,
        profiles: vec![koushi_sdk::MatrixUserProfile {
            user_id: "@reader:example.org".into(),
            display_name: Some("Stale SDK name".into()),
            avatar_mxc_uri: Some("mxc://example.org/removed".into()),
        }],
        owner: None,
        epoch: std::sync::Weak::new(),
        receipts: vec![koushi_state::LiveReadReceipt {
            user_id: "@reader:example.org".into(),
            display_name: Some("Stale label".into()),
            original_display_label: String::new(),
            avatar: None,
            timestamp_ms: Some(42),
        }],
    };
    let _epoch = window.bind_test_owner(&source).await;
    {
        let consumer = actor
            .view_scopes
            .consumer(koushi_protocol::RuntimeConnectionId(8))
            .unwrap();
        let mut scope = consumer
            .open_reader(
                source.clone(),
                0,
                koushi_protocol::view::ReaderWindowLimit::try_from(1).unwrap(),
            )
            .unwrap();
        actor.start_reader_work();
        let command = actor.command_rx.recv().await.unwrap();
        actor.handle_command(command).await;
        let AccountMessage::ReadReceiptWindow { response, .. } = account.recv().await.unwrap()
        else {
            panic!("expected SDK reader preparation")
        };
        assert!(response.send(Ok(window.clone())).is_ok());
        let command = actor.command_rx.recv().await.unwrap();
        actor.handle_command(command).await;
        let Some(crate::view_scope_lifecycle::ScopeDelivery::Model { revision, model }) =
            scope.next_delivery().await
        else {
            panic!("expected initial scoped model")
        };
        let koushi_protocol::view::ViewModel::ReaderReady(reader) = &model.model else {
            panic!("expected readers")
        };
        assert_eq!(reader.total_count, 1500);
        assert_eq!(reader.rows[0].display_label, "Current alias");
        consumer.ack_model(scope.id(), revision).unwrap();
        actor.state.profile.local_aliases.clear();
        let (_room_profile_effects, _) =
            actor.reduce_app_action_state(AppAction::LiveRoomProfilesObserved {
                room_id: "!room:example.org".into(),
                profiles: vec![UserProfile {
                    user_id: "@reader:example.org".into(),
                    display_name: Some("Room profile".into()),
                    display_label: String::new(),
                    original_display_label: String::new(),
                    mention_search_terms: Vec::new(),
                    avatar: Some(koushi_state::AvatarImage {
                        mxc_uri: "mxc://example.org/current-room-avatar".into(),
                        thumbnail: koushi_state::AvatarThumbnailState::NotRequested,
                    }),
                }],
            });
        actor.start_reader_work();
        let command =
            crate::executor::timeout(std::time::Duration::from_secs(1), actor.command_rx.recv())
                .await
                .expect("room-profile mutation must schedule only its reader dependencies")
                .unwrap();
        actor.handle_command(command).await;
        let Some(crate::view_scope_lifecycle::ScopeDelivery::Model { revision, model }) =
            scope.next_delivery().await
        else {
            panic!("expected room-profile projection")
        };
        let koushi_protocol::view::ViewModel::ReaderReady(reader) = &model.model else {
            panic!("expected readers")
        };
        assert_eq!(reader.rows[0].display_label, "Room profile");
        assert!(matches!(
            account.try_recv(),
            Err(mpsc::error::TryRecvError::Empty)
        ));
        consumer.ack_model(scope.id(), revision).unwrap();
        let (avatar_effects, _) =
            actor.reduce_app_action_state(AppAction::AvatarThumbnailUpdated {
                mxc_uri: "mxc://example.org/current-room-avatar".into(),
                thumbnail: koushi_state::AvatarThumbnailState::NotRequested,
            });
        assert!(
            avatar_effects.is_empty(),
            "scoped invalidation must not need a global UI effect"
        );
        let avatar_work = actor
            .view_scopes
            .take_reader_work()
            .unwrap()
            .expect("current projected avatar must invalidate its reader");
        actor.view_scopes.finish_reader_work(&avatar_work).unwrap();
        drop(avatar_work);
        actor
            .view_scopes
            .reader_avatar_thumbnail_changed("mxc://example.org/removed");
        assert!(
            actor.view_scopes.take_reader_work().unwrap().is_none(),
            "obsolete raw avatar hints must not remain indexed"
        );
        let (receipt_effects, _) =
            actor.reduce_app_action_state(AppAction::LiveRoomReceiptsWindowReconciled {
                room_id: "!room:example.org".into(),
                scope: koushi_state::ReceiptScope::Main,
                scoped_event_ids: vec!["$event".into()],
                receipts_by_event: Vec::new(),
            });
        assert!(receipt_effects.iter().any(|effect| matches!(
            effect,
            koushi_state::AppEffect::EmitUiEvent(koushi_state::UiEvent::LiveSignalsChanged)
        )));
        let receipt_work = actor
            .view_scopes
            .take_reader_work()
            .unwrap()
            .expect("receipt source change must invalidate its indexed reader");
        assert!(
            receipt_work.raw.is_none(),
            "source changes must refetch raw data"
        );
        actor.view_scopes.finish_reader_work(&receipt_work).unwrap();
        drop(receipt_work);
        let _effects = actor.reduce_app_action_state(AppAction::LocalUserAliasesLoaded {
            aliases: std::collections::BTreeMap::from([(
                "@reader:example.org".into(),
                "Updated alias".into(),
            )]),
        });
        actor.start_reader_work();
        let command =
            crate::executor::timeout(std::time::Duration::from_secs(1), actor.command_rx.recv())
                .await
                .expect("alias mutation must schedule only its reader dependencies")
                .unwrap();
        actor.handle_command(command).await;
        let Some(crate::view_scope_lifecycle::ScopeDelivery::Model { revision, model }) =
            scope.next_delivery().await
        else {
            panic!("expected reprojected model")
        };
        let koushi_protocol::view::ViewModel::ReaderReady(reader) = &model.model else {
            panic!("expected readers")
        };
        assert_eq!(reader.rows[0].display_label, "Updated alias");
        assert!(
            matches!(account.try_recv(), Err(mpsc::error::TryRecvError::Empty)),
            "dependency-only projection must not refetch SDK profiles"
        );
        assert_eq!(actor.state_generation, 0);
        consumer.ack_model(scope.id(), revision).unwrap();
        let mut values = actor.state.settings.values.clone();
        values.locale.language_tag = Some("en-US".into());
        let _effects = actor.reduce_app_action_state(AppAction::SettingsLoaded { values });
        actor.start_reader_work();
        let command =
            crate::executor::timeout(std::time::Duration::from_secs(1), actor.command_rx.recv())
                .await
                .expect("locale mutation must schedule projection")
                .unwrap();
        actor.handle_command(command).await;
        let Some(crate::view_scope_lifecycle::ScopeDelivery::Model { model, .. }) =
            scope.next_delivery().await
        else {
            panic!("expected locale projection")
        };
        let koushi_protocol::view::ViewModel::ReaderReady(reader) = &model.model else {
            panic!("expected readers")
        };
        assert_eq!(
            reader.rows[0].timestamp.unwrap().locale,
            koushi_protocol::view::ReceiptTimestampLocale::En
        );
        assert!(matches!(
            account.try_recv(),
            Err(mpsc::error::TryRecvError::Empty)
        ));
        let mut values = actor.state.settings.values.clone();
        values.locale.language_tag = Some("en-GB".into());
        let _effects = actor.reduce_app_action_state(AppAction::SettingsLoaded { values });
        assert!(
            actor.view_scopes.take_reader_work().unwrap().is_none(),
            "same resolved receipt locale must not invalidate"
        );
        actor.state.settings.values.locale.language_tag = Some("ja-JP".into());
        actor.view_scopes.dirty_reader(scope.id(), true).unwrap();
        actor.start_reader_work();
        let command = actor.command_rx.recv().await.unwrap();
        actor.handle_command(command).await;
        let AccountMessage::ReadReceiptWindow { response, .. } = account.recv().await.unwrap()
        else {
            panic!("expected source refresh")
        };
        let mut replacement = window.clone();
        let _replacement_epoch = replacement.bind_test_owner(&source).await;
        assert!(response.send(Ok(replacement)).is_ok());
        actor.view_scopes.dirty_reader(scope.id(), true).unwrap();
        let command = actor.command_rx.recv().await.unwrap();
        actor.handle_command(command).await;
        assert!(
            matches!(
                scope.next_delivery().await,
                Some(crate::view_scope_lifecycle::ScopeDelivery::Retired(
                    koushi_protocol::view::ViewRetirement::SourceUnavailable
                ))
            ),
            "actor replacement retires even with unacked data and pending dirtiness"
        );
        assert!(actor.view_scopes.take_reader_work().unwrap().is_none());
        actor
            .state
            .profile
            .local_aliases
            .insert("@reader:example.org".into(), "Current alias".into());
    }
    actor.state.profile.room_users.remove("!room:example.org");
    let (response, result) = oneshot::channel();
    assert!(
        !actor
            .handle_command(CoreCommandEnvelope::ResolveReceiptWindow {
                source: source.clone(),
                window,
                response,
            })
            .await
    );
    let window = result.await.unwrap().unwrap();
    assert_eq!(window.rows[0].display_label, "Current alias");
    assert_eq!(window.total_count, 1500);
    assert!(
        window.rows[0].avatar.is_none(),
        "a captured SDK hint must not resurrect a removed avatar"
    );
    assert_eq!(window.rows[0].original_display_label, "Current global");
    assert_eq!(window.rows[0].initials, "C");
    assert_eq!(window.rows[0].timestamp.unwrap().unix_ms.get(), 42);
    assert_eq!(
        window.rows[0].timestamp.unwrap().locale,
        koushi_protocol::view::ReceiptTimestampLocale::Ja
    );
    assert!(!snapshots.has_changed().unwrap());
    drop(_epoch); // Same actor remains active, but the receipt index was superseded.
    let window = crate::timeline::RawReceiptWindow {
        total_count: window.total_count,
        start: window.start,
        owner: window.owner,
        epoch: window.epoch,
        receipts: Vec::new(),
        profiles: Vec::new(),
    };
    let (response, result) = oneshot::channel();
    assert!(
        !actor
            .handle_command(CoreCommandEnvelope::ResolveReceiptWindow {
                source: source.clone(),
                window,
                response,
            })
            .await
    );
    assert_eq!(
        result.await.unwrap().err(),
        Some(crate::view_scope_lifecycle::ScopeError::SourceUnavailable)
    );
    let (response, abandoned) = oneshot::channel();
    drop(abandoned);
    assert!(
        !actor
            .handle_command(CoreCommandEnvelope::ReadReceiptWindow {
                source: source.clone(),
                start: 0,
                limit: koushi_protocol::view::ReaderWindowLimit::try_from(3).unwrap(),
                response,
            })
            .await
    );
    assert!(
        matches!(account.try_recv(), Err(mpsc::error::TryRecvError::Empty)),
        "abandoned window must not start SDK preparation"
    );
    let session_consumer = actor
        .view_scopes
        .consumer(koushi_protocol::RuntimeConnectionId(9))
        .unwrap();
    let mut session_scope = session_consumer
        .open_reader(
            source.clone(),
            0,
            koushi_protocol::view::ReaderWindowLimit::try_from(1).unwrap(),
        )
        .unwrap();
    let _effects = actor.reduce_app_action_state(AppAction::LogoutRequested);
    assert!(
        !session_scope.is_live(),
        "session retirement must precede deferred reducer work"
    );
    assert!(matches!(
        session_scope.next_delivery().await,
        Some(crate::view_scope_lifecycle::ScopeDelivery::Retired(
            koushi_protocol::view::ViewRetirement::SessionRetired
        ))
    ));
    assert!(
        session_consumer.open().is_ok(),
        "session retirement does not retire the host consumer"
    );
    actor.state.session = AppState::default().session;
    let (response, result) = oneshot::channel();
    actor
        .handle_command(CoreCommandEnvelope::ReadReceiptWindow {
            source,
            start: 0,
            limit: koushi_protocol::view::ReaderWindowLimit::try_from(3).unwrap(),
            response,
        })
        .await;
    assert_eq!(
        result.await.unwrap().err(),
        Some(crate::view_scope_lifecycle::ScopeError::InactiveSession)
    );
    assert!(matches!(
        account.try_recv(),
        Err(mpsc::error::TryRecvError::Empty)
    ));
}

/// #1060: user and internal event-navigation room selection commit in
/// AppActor; neither is routed through the AccountActor mailbox.
async fn wait_for_local_room_selection(
    snapshot_rx: &mut watch::Receiver<VersionedAppStateSnapshot>,
    room_id: &str,
) {
    tokio::time::timeout(Duration::from_secs(1), async {
        loop {
            if snapshot_rx
                .borrow_and_update()
                .state
                .navigation
                .active_room_id
                .as_deref()
                == Some(room_id)
            {
                break;
            }
            snapshot_rx
                .changed()
                .await
                .expect("room selection snapshot");
        }
    })
    .await
    .expect("room selection should commit locally");
}

type EventNavigationFixture = (
    AppActor,
    mpsc::Sender<CoreCommandEnvelope>,
    mpsc::Sender<Vec<AppAction>>,
    mpsc::Receiver<AccountMessage>,
    broadcast::Receiver<CoreEvent>,
    watch::Receiver<VersionedAppStateSnapshot>,
    watch::Receiver<crate::timeline::NavigationProjectionDemand>,
    mpsc::UnboundedSender<EventNavigationPrepared>,
    mpsc::UnboundedSender<FocusedProjectionCommitted>,
);

pub(super) fn app_actor_event_navigation_fixture(
    data_dir: &std::path::Path,
    state: AppState,
) -> EventNavigationFixture {
    app_actor_fixture_with_account_capacity(data_dir, state, 8)
}

/// A ready session whose Secure Backup gate decides send admission, for the
/// tests that run one write command twice and differ only in the gate (#1983,
/// #2087).
///
/// The closed gate is `Checking`, not a blocking one: both close sending, but
/// only `Checking` still admits reading (#1737), so it is the state in which the
/// panels whose controls are locked exist at all. A blocking gate would test a
/// refusal for a shell the reader cannot reach.
pub(super) fn ready_session_with_gate(gate_admits: bool) -> AppState {
    let state = AppState {
        session: SessionState::Ready(SessionInfo {
            homeserver: "https://example.invalid".to_owned(),
            user_id: "@synthetic:example.invalid".to_owned(),
            device_id: "SYNTHETIC".to_owned(),
            authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
        }),
        secure_backup_gate: if gate_admits {
            koushi_state::SecureBackupGateState::Ready
        } else {
            koushi_state::SecureBackupGateState::Checking
        },
        ..AppState::default()
    };
    let access = state.conversation_access();
    assert_eq!(
        access.send_admitted, gate_admits,
        "the fixture must put send admission where the case says it is"
    );
    assert!(
        access.readable,
        "the locked controls live in a shell that still admits reading (#1737)"
    );
    state
}

/// The same fixture with a chosen account-work scheduler, so a test can make
/// this runtime a background account tab (#1853).
pub(super) fn app_actor_event_navigation_fixture_with_account_work(
    data_dir: &std::path::Path,
    state: AppState,
    account_work: crate::account_work::AccountWorkScheduler,
) -> EventNavigationFixture {
    app_actor_fixture_with_work(data_dir, state, 8, account_work)
}

/// AppActor fixture whose AccountActor mailbox has a caller-chosen capacity,
/// so a test can hold it full while exercising local-only navigation (#1060).
fn app_actor_fixture_with_account_capacity(
    data_dir: &std::path::Path,
    state: AppState,
    account_capacity: usize,
) -> EventNavigationFixture {
    app_actor_fixture_with_work(
        data_dir,
        state,
        account_capacity,
        crate::account_work::AccountWorkScheduler::default(),
    )
}

fn app_actor_fixture_with_work(
    data_dir: &std::path::Path,
    state: AppState,
    account_capacity: usize,
    account_work: crate::account_work::AccountWorkScheduler,
) -> EventNavigationFixture {
    let (account_tx, account_rx) = mpsc::channel(account_capacity);
    let (navigation_projection, navigation_projection_rx) =
        crate::timeline::NavigationProjectionIngress::channel();
    let account_actor = AccountActorHandle::for_app_actor_test(account_tx, navigation_projection);
    let session_key = match &state.session {
        SessionState::Ready(info) => session_key_id_from_info(info),
        _ => panic!("event-navigation fixture needs a ready session"),
    };
    let (command_tx, command_rx) = mpsc::channel(1);
    let (action_tx, action_rx) = mpsc::channel(1);
    let (_injected_action_tx, injected_action_rx) = mpsc::channel(1);
    let (_composer_draft_test_tx, composer_draft_test_rx) = mpsc::channel(1);
    let (event_tx, event_rx) = broadcast::channel(16);
    let (snapshot_tx, snapshot_rx) = watch::channel(VersionedAppStateSnapshot {
        generation: 0,
        state: state.clone(),
    });
    let composer_draft_leases = Arc::new(ComposerDraftLeaseRegistry::new());
    let composer_draft_lease_changes = composer_draft_leases.subscribe();
    let (composer_draft_rejected_tx, composer_draft_rejected_rx) = mpsc::unbounded_channel();
    let (focused_projection_tx, focused_projection_rx) = mpsc::unbounded_channel();
    let (event_navigation_prepared_tx, event_navigation_prepared_rx) = mpsc::unbounded_channel();
    let notification_delivery =
        crate::notification_delivery::channel::NotificationDeliveryChannel::new();
    let (notification_delivery_outcome_tx, notification_delivery_outcome_rx) = mpsc::channel(1);
    let (gif_picker_outcome_tx, gif_picker_outcome_rx) = mpsc::unbounded_channel();
    let actor = AppActor {
        view_scopes: crate::view_scope_lifecycle::ViewScopeRegistry::default(),
        sliding_sync_diagnostics: crate::SlidingSyncDiagnostics::default(),
        command_tx: command_tx.downgrade(),
        command_rx,
        action_rx,
        injected_action_rx: Some(injected_action_rx),
        event_navigation_prepared_tx: event_navigation_prepared_tx.clone(),
        event_navigation_prepared_rx,
        pending_event_navigation: None,
        event_navigation_task: None,
        event_navigation_deadline_task: None,
        focused_projection_rx: Some(focused_projection_rx),
        composer_draft_test_rx,
        event_tx,
        snapshot_tx,
        room_event_view: RoomEventViewState::from_rooms(&state.rooms),
        state,
        settings_store: SettingsStore::new(data_dir),
        settings_load_status: SettingsLoadStatus::Loaded,
        settings_updates: None,
        composer_draft_store_actor: StoreActor::new(data_dir.to_owned()),
        composer_draft_load_status: ComposerDraftLoadStatus::Loaded(session_key.clone()),
        composer_draft_reload_required: false,
        navigation_loaded_for: Some(session_key.clone()),
        navigation_persistence_status: NavigationPersistenceStatus::Loaded(session_key.clone()),
        scheduled_sends_loaded_for: Some(session_key.clone()),
        indexing_policy: indexing_policy::IndexingPolicyOwner::loaded_for_test(session_key),
        room_activity_loaded_for: None,
        account_settings_loaded_for: None,
        state_generation: 0,
        session_revision: Some(0),
        active_search_request: None,
        pending_composer_draft_persist: None,
        pending_navigation_persist: None,
        composer_draft_leases,
        composer_draft_lease_changes,
        composer_draft_rejected_tx,
        composer_draft_rejected_rx,
        pending_composer_acceptances: HashMap::new(),
        pending_command_admissions: Vec::new(),
        pending_direct_thread_replies: Default::default(),
        account_work,
        account_actor,
        activity_projection: ActivityProjection::default(),
        unread_trace_ledger: Default::default(),
        activity_resolution_generation: 0,
        deferred_account_dispatch: Default::default(),
        next_internal_request_sequence: 1,
        navigation_projection_generation: 0,
        pending_select: HashMap::new(),
        pending_focused_navigation: None,
        latest_focused_projection_generation: HashMap::new(),
        pending_date_navigation_request_id: None,
        cancelled_date_navigation_request_id: None,
        notification_delivery,
        notification_delivery_sends: Vec::new(),
        notification_delivery_outcome_tx,
        notification_delivery_outcome_rx,
        gif_picker_tasks: Vec::new(),
        gif_picker_key_epoch: 0,
        gif_picker_outcome_tx,
        gif_picker_outcome_rx,
    };
    (
        actor,
        command_tx,
        action_tx,
        account_rx,
        event_rx,
        snapshot_rx,
        navigation_projection_rx,
        event_navigation_prepared_tx,
        focused_projection_tx,
    )
}

async fn run_app_actor_cross_room_missing_navigation(
    source: koushi_state::EventNavigationSource,
    missing_target_policy: koushi_protocol::command::EventNavigationMissingTargetPolicy,
) -> AppState {
    let data_dir = tempfile::tempdir().expect("runtime data directory");
    let room_a = "!missing-event-room-a:example.invalid";
    let room_b = "!missing-event-room-b:example.invalid";
    let event_id = "$missing-event:example.invalid";
    let account_key = AccountKey("@synthetic:example.invalid".to_owned());
    let mut state = AppState {
        session: SessionState::Ready(SessionInfo {
            homeserver: "https://example.invalid".to_owned(),
            user_id: account_key.0.clone(),
            device_id: "SYNTHETIC".to_owned(),
            authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
        }),
        ..AppState::default()
    };
    state.rooms = (vec![
        unread_diagnostic_room(room_a),
        unread_diagnostic_room(room_b),
    ])
    .into();
    state.navigation.active_room_id = Some(room_a.to_owned());
    state.timeline.room_id = Some(room_a.to_owned());

    let (
        actor,
        command_tx,
        action_tx,
        mut account_rx,
        mut event_rx,
        mut snapshot_rx,
        mut navigation_projection_rx,
        _event_navigation_prepared_tx,
        _focused_projection_tx,
    ) = app_actor_event_navigation_fixture(data_dir.path(), state);
    let actor_task = tokio::spawn(actor.run());
    let request_id = RequestId {
        connection_id: RuntimeConnectionId(836),
        sequence: 1,
    };
    command_tx
        .send(CoreCommandEnvelope::Public {
            command: CoreCommand::App(AppCommand::NavigateToEvent {
                request_id,
                room_id: room_b.to_owned(),
                event_id: event_id.to_owned(),
                source,
                missing_target_policy,
            }),
            composer_permit: None,
            admission: None,
        })
        .await
        .expect("event navigation command");
    wait_for_local_room_selection(&mut snapshot_rx, room_b).await;
    action_tx
        .send(vec![AppAction::SelectRoom {
            room_id: room_b.to_owned(),
        }])
        .await
        .expect("late actor echo of the local selection is fenced");
    tokio::time::timeout(Duration::from_secs(1), async {
        loop {
            let snapshot = snapshot_rx.borrow().state.clone();
            if snapshot.navigation.active_room_id.as_deref() == Some(room_b)
                && snapshot.timeline.room_id.as_deref() == Some(room_b)
                && matches!(
                    snapshot.navigation.event_navigation,
                    koushi_state::EventNavigationState::Opening { .. }
                )
            {
                break;
            }
            snapshot_rx
                .changed()
                .await
                .expect("room projection snapshot");
        }
    })
    .await
    .expect("event navigation remains Opening after room projection");
    let projection = tokio::time::timeout(Duration::from_secs(1), async {
        loop {
            navigation_projection_rx
                .changed()
                .await
                .expect("room projection channel");
            if let Some(projection) = navigation_projection_rx.borrow_and_update().room.clone() {
                break projection;
            }
        }
    })
    .await
    .expect("room subscription projection");
    assert!(matches!(
        projection.key.kind,
        TimelineKind::Room { ref room_id } if room_id == room_b
    ));

    loop {
        if let AccountMessage::FindCachedRoomEvent { response_tx, .. } =
            tokio::time::timeout(Duration::from_secs(1), account_rx.recv())
                .await
                .expect("lookup should be routed")
                .expect("lookup message")
        {
            response_tx
                .send(crate::account::RoomEventLookupResult::Missing)
                .expect("missing lookup response");
            break;
        }
    }
    let terminal = tokio::time::timeout(Duration::from_secs(1), async {
        loop {
            let snapshot = snapshot_rx.borrow().state.clone();
            let terminal = match source {
                koushi_state::EventNavigationSource::Activity
                | koushi_state::EventNavigationSource::Search => matches!(
                    snapshot.navigation.event_navigation,
                    koushi_state::EventNavigationState::LiveFallback {
                        source: current_source,
                        ..
                    } if current_source == source
                ),
                koushi_state::EventNavigationSource::Pinned
                | koushi_state::EventNavigationSource::Notification
                | koushi_state::EventNavigationSource::ReplyQuote => matches!(
                    snapshot.navigation.event_navigation,
                    koushi_state::EventNavigationState::Failed {
                        source: current_source,
                        failure_kind: koushi_state::EventNavigationFailureKind::TargetMissing,
                        ..
                    } if current_source == source
                ),
            };
            if terminal {
                break snapshot;
            }
            snapshot_rx.changed().await.expect("terminal snapshot");
        }
    })
    .await
    .expect("missing target should settle the source policy");
    let expected_outcome = match source {
        koushi_state::EventNavigationSource::Activity
        | koushi_state::EventNavigationSource::Search => {
            IntentOutcome::BenignNoOp(IntentNoOpReason::TimelineTargetMissing)
        }
        koushi_state::EventNavigationSource::Pinned
        | koushi_state::EventNavigationSource::Notification
        | koushi_state::EventNavigationSource::ReplyQuote => {
            IntentOutcome::FailedNoOp(IntentNoOpReason::TimelineTargetMissing)
        }
    };
    loop {
        if let CoreEvent::IntentLifecycle {
            request_id: lifecycle_request_id,
            outcome,
            ..
        } = event_rx.recv().await.expect("event stream remains open")
            && lifecycle_request_id == request_id
        {
            assert_eq!(outcome, expected_outcome);
            break;
        }
    }
    assert_eq!(terminal.navigation.active_room_id.as_deref(), Some(room_b));
    assert!(matches!(
        account_rx.try_recv(),
        Err(mpsc::error::TryRecvError::Empty)
    ));
    actor_task.abort();
    let _ = actor_task.await;
    terminal
}

#[tokio::test]
async fn app_actor_cross_room_missing_activity_search_fallback_and_pinned_failure() {
    let activity = run_app_actor_cross_room_missing_navigation(
        koushi_state::EventNavigationSource::Activity,
        koushi_protocol::command::EventNavigationMissingTargetPolicy::LiveFallback,
    )
    .await;
    assert!(matches!(
        activity.navigation.event_navigation,
        koushi_state::EventNavigationState::LiveFallback {
            source: koushi_state::EventNavigationSource::Activity,
            ..
        }
    ));

    let search = run_app_actor_cross_room_missing_navigation(
        koushi_state::EventNavigationSource::Search,
        koushi_protocol::command::EventNavigationMissingTargetPolicy::LiveFallback,
    )
    .await;
    assert!(matches!(
        search.navigation.event_navigation,
        koushi_state::EventNavigationState::LiveFallback {
            source: koushi_state::EventNavigationSource::Search,
            ..
        }
    ));

    let pinned = run_app_actor_cross_room_missing_navigation(
        koushi_state::EventNavigationSource::Pinned,
        koushi_protocol::command::EventNavigationMissingTargetPolicy::Fail,
    )
    .await;
    assert!(matches!(
        pinned.navigation.event_navigation,
        koushi_state::EventNavigationState::Failed {
            source: koushi_state::EventNavigationSource::Pinned,
            failure_kind: koushi_state::EventNavigationFailureKind::TargetMissing,
            ..
        }
    ));

    let reply_quote = run_app_actor_cross_room_missing_navigation(
        koushi_state::EventNavigationSource::ReplyQuote,
        koushi_protocol::command::EventNavigationMissingTargetPolicy::Fail,
    )
    .await;
    assert!(matches!(
        reply_quote.navigation.event_navigation,
        koushi_state::EventNavigationState::Failed {
            source: koushi_state::EventNavigationSource::ReplyQuote,
            failure_kind: koushi_state::EventNavigationFailureKind::TargetMissing,
            ..
        }
    ));
}

fn live_unresolved_activity_room(room_id: &str, activity_timestamp_ms: u64) -> RoomSummary {
    let mut room = unread_diagnostic_room(room_id);
    room.is_dm = true;
    room.unread_count = 1;
    room.notification_count = 1;
    room.highlight_count = 0;
    room.marked_unread = false;
    room.latest_event = None;
    room.conversation_activity = Some(koushi_state::ConversationActivity {
        timestamp_ms: activity_timestamp_ms,
        source: koushi_state::ConversationActivitySource::Message,
    });
    room
}

async fn next_activity_resolution_request(
    account_rx: &mut mpsc::Receiver<AccountMessage>,
    within: Duration,
) -> Option<(u64, BTreeSet<String>)> {
    tokio::time::timeout(within, async {
        loop {
            if let AccountMessage::ResolveActivity {
                generation,
                requests,
            } = account_rx.recv().await?
            {
                return Some((
                    generation,
                    requests
                        .into_iter()
                        .map(|request| request.room_id)
                        .collect::<BTreeSet<_>>(),
                ));
            }
        }
    })
    .await
    .ok()
    .flatten()
}

async fn wait_for_unread_resolution(
    snapshot_rx: &mut watch::Receiver<VersionedAppStateSnapshot>,
    expected: koushi_state::ActivityResolutionState,
) {
    tokio::time::timeout(Duration::from_secs(1), async {
        loop {
            if matches!(
                &snapshot_rx.borrow().state.activity,
                ActivityState::Open { unread, .. } if unread.resolution == expected
            ) {
                return;
            }
            snapshot_rx.changed().await.expect("activity snapshot");
        }
    })
    .await
    .expect("activity unread resolution reaches the expected state");
}

#[tokio::test]
async fn live_unresolved_activity_starts_bounded_resolution_while_open() {
    // #1061 gap 1: Activity is already open when a notified DM arrives
    // without resolvable latest-event content.
    let data_dir = tempfile::tempdir().expect("runtime data directory");
    let first_room = "!live-unresolved-a:example.invalid";
    let second_room = "!live-unresolved-b:example.invalid";
    let state = AppState {
        session: SessionState::Ready(SessionInfo {
            homeserver: "https://example.invalid".to_owned(),
            user_id: "@synthetic:example.invalid".to_owned(),
            device_id: "SYNTHETIC".to_owned(),
            authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
        }),
        activity: ActivityState::Open {
            active_tab: koushi_state::ActivityTab::Unread,
            recent: koushi_state::ActivityStream::default(),
            unread: koushi_state::ActivityStream::default(),
            mark_read: Default::default(),
        },
        ..AppState::default()
    };
    let (
        actor,
        _command_tx,
        action_tx,
        mut account_rx,
        _event_rx,
        mut snapshot_rx,
        _navigation_projection_rx,
        _event_navigation_prepared_tx,
        _focused_projection_tx,
    ) = app_actor_event_navigation_fixture(data_dir.path(), state);
    let actor_task = tokio::spawn(actor.run());
    let room_list = |rooms: Vec<RoomSummary>| AppAction::RoomListUpdated {
        spaces: Vec::new(),
        rooms,
    };

    action_tx
        .send(vec![room_list(vec![live_unresolved_activity_room(
            first_room, 200,
        )])])
        .await
        .expect("live room-list update");
    let (first_generation, first_rooms) =
        next_activity_resolution_request(&mut account_rx, Duration::from_secs(1))
            .await
            .expect("live unresolved attention starts Activity resolution");
    assert_eq!(first_rooms, BTreeSet::from([first_room.to_owned()]));
    wait_for_unread_resolution(
        &mut snapshot_rx,
        koushi_state::ActivityResolutionState::Resolving {
            generation: first_generation,
            unresolved_room_count: 1,
        },
    )
    .await;

    // Repeated live updates while resolving coalesce into the running
    // generation instead of aborting it.
    action_tx
        .send(vec![room_list(vec![
            live_unresolved_activity_room(first_room, 200),
            live_unresolved_activity_room(second_room, 300),
        ])])
        .await
        .expect("second live room-list update");
    assert!(
        next_activity_resolution_request(&mut account_rx, Duration::from_millis(200))
            .await
            .is_none(),
        "an in-flight resolution is not restarted by live updates"
    );

    // The settled generation leaves the newly arrived room unattempted, so
    // exactly one follow-up resolution covers it.
    action_tx
        .send(vec![AppAction::ActivityResolutionSucceeded {
            generation: first_generation,
        }])
        .await
        .expect("first resolution settles");
    let (second_generation, second_rooms) =
        next_activity_resolution_request(&mut account_rx, Duration::from_secs(1))
            .await
            .expect("unattempted live candidate starts a follow-up resolution");
    assert!(second_generation > first_generation);
    assert!(second_rooms.contains(second_room));

    // Once every current candidate was attempted, a successful hydration
    // settles while verified room summaries remain visible.
    action_tx
        .send(vec![AppAction::ActivityResolutionSucceeded {
            generation: second_generation,
        }])
        .await
        .expect("second resolution settles");
    wait_for_unread_resolution(
        &mut snapshot_rx,
        koushi_state::ActivityResolutionState::Idle,
    )
    .await;
    assert!(
        next_activity_resolution_request(&mut account_rx, Duration::from_millis(200))
            .await
            .is_none(),
        "attempted candidates wait for an explicit retry or newer activity"
    );

    // Newer activity in an attempted room is a new candidate.
    action_tx
        .send(vec![room_list(vec![
            live_unresolved_activity_room(first_room, 400),
            live_unresolved_activity_room(second_room, 300),
        ])])
        .await
        .expect("newer activity update");
    let (_, third_rooms) =
        next_activity_resolution_request(&mut account_rx, Duration::from_secs(1))
            .await
            .expect("newer activity restarts resolution");
    assert!(third_rooms.contains(first_room));

    actor_task.abort();
    let _ = actor_task.await;
}

#[tokio::test]
async fn event_navigation_preserves_opening_through_internal_room_selection() {
    let data_dir = tempfile::tempdir().expect("runtime data directory");
    let room_a = "!event-navigation-room-a:example.invalid";
    let room_b = "!event-navigation-room-b:example.invalid";
    let event_id = "$event-navigation-target:example.invalid";
    let account_key = AccountKey("@synthetic:example.invalid".to_owned());
    let mut state = AppState {
        session: SessionState::Ready(SessionInfo {
            homeserver: "https://example.invalid".to_owned(),
            user_id: account_key.0.clone(),
            device_id: "SYNTHETIC".to_owned(),
            authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
        }),
        ..AppState::default()
    };
    state.rooms = (vec![
        unread_diagnostic_room(room_a),
        unread_diagnostic_room(room_b),
    ])
    .into();
    state.navigation.active_room_id = Some(room_a.to_owned());
    state.timeline.room_id = Some(room_a.to_owned());

    let (
        actor,
        command_tx,
        action_tx,
        mut account_rx,
        _event_rx,
        mut snapshot_rx,
        mut navigation_projection_rx,
        _event_navigation_prepared_tx,
        focused_projection_tx,
    ) = app_actor_event_navigation_fixture(data_dir.path(), state);
    let actor_task = tokio::spawn(actor.run());
    let request_id = RequestId {
        connection_id: RuntimeConnectionId(836),
        sequence: 1,
    };
    command_tx
        .send(CoreCommandEnvelope::Public {
            command: CoreCommand::App(AppCommand::NavigateToEvent {
                request_id,
                room_id: room_b.to_owned(),
                event_id: event_id.to_owned(),
                source: koushi_state::EventNavigationSource::Activity,
                missing_target_policy:
                    koushi_protocol::command::EventNavigationMissingTargetPolicy::LiveFallback,
            }),
            composer_permit: None,
            admission: None,
        })
        .await
        .expect("event navigation command");

    wait_for_local_room_selection(&mut snapshot_rx, room_b).await;

    let opening_after_command = tokio::time::timeout(Duration::from_secs(1), async {
        loop {
            if matches!(
                snapshot_rx.borrow().state.navigation.event_navigation,
                koushi_state::EventNavigationState::Opening {
                    source: koushi_state::EventNavigationSource::Activity,
                    ..
                }
            ) {
                return snapshot_rx.borrow().state.clone();
            }
            snapshot_rx
                .changed()
                .await
                .expect("opening snapshot should be published");
        }
    })
    .await
    .expect("event navigation should enter Opening");
    let _ = opening_after_command;

    action_tx
        .send(vec![AppAction::SelectRoom {
            room_id: room_b.to_owned(),
        }])
        .await
        .expect("late actor echo of the local selection is fenced");
    let after_internal_select = tokio::time::timeout(Duration::from_secs(1), async {
        loop {
            let snapshot = snapshot_rx.borrow().state.clone();
            if snapshot.navigation.active_room_id.as_deref() == Some(room_b)
                && snapshot.timeline.room_id.as_deref() == Some(room_b)
            {
                return snapshot;
            }
            snapshot_rx
                .changed()
                .await
                .expect("room selection snapshot should be published");
        }
    })
    .await
    .expect("internal room selection should project");
    assert!(matches!(
        after_internal_select.navigation.event_navigation,
        koushi_state::EventNavigationState::Opening {
            source: koushi_state::EventNavigationSource::Activity,
            ..
        }
    ));

    let projection = tokio::time::timeout(Duration::from_secs(1), async {
        loop {
            if navigation_projection_rx.changed().await.is_err() {
                panic!("room projection channel should remain open");
            }
            if let Some(projection) = navigation_projection_rx.borrow_and_update().room.clone() {
                break projection;
            }
        }
    })
    .await
    .expect("room timeline projection should be admitted");
    assert!(matches!(
        projection.key.kind,
        TimelineKind::Room { ref room_id } if room_id == room_b
    ));

    loop {
        if let AccountMessage::FindCachedRoomEvent { response_tx, .. } =
            tokio::time::timeout(Duration::from_secs(1), account_rx.recv())
                .await
                .expect("lookup should be routed")
                .expect("lookup message")
        {
            response_tx
                .send(crate::account::RoomEventLookupResult::Located {
                    thread_root_event_id: None,
                })
                .expect("lookup response");
            break;
        }
    }
    let focused_key = loop {
        if let AccountMessage::TimelineCommand(
            koushi_protocol::command::TimelineCommand::Subscribe { key, .. },
        ) = tokio::time::timeout(Duration::from_secs(1), account_rx.recv())
            .await
            .expect("focused subscription should be routed")
            .expect("focused subscription message")
        {
            break key;
        }
    };
    focused_projection_tx
        .send(FocusedProjectionCommitted {
            projection_request_id: request_id,
            key: focused_key,
            actor_generation: 1,
            timeline_generation: TimelineGeneration(1),
            item_count: 1,
            target_present: true,
            thread_root_event_id: None,
        })
        .expect("focused projection commit");

    let anchored = tokio::time::timeout(Duration::from_secs(1), async {
        loop {
            let snapshot = snapshot_rx.borrow().state.clone();
            if matches!(
                snapshot.navigation.event_navigation,
                koushi_state::EventNavigationState::Anchored {
                    source: koushi_state::EventNavigationSource::Activity,
                    ..
                }
            ) {
                return snapshot;
            }
            snapshot_rx
                .changed()
                .await
                .expect("anchored snapshot should be published");
        }
    })
    .await
    .expect("located event should anchor");
    assert_eq!(anchored.navigation.active_room_id.as_deref(), Some(room_b));
    actor_task.abort();
    let _ = actor_task.await;
}

#[tokio::test]
async fn event_navigation_external_room_selection_fences_stale_work() {
    let data_dir = tempfile::tempdir().expect("runtime data directory");
    let room_a = "!stale-event-room-a:example.invalid";
    let room_b = "!stale-event-room-b:example.invalid";
    let event_id = "$stale-event:example.invalid";
    let account_key = AccountKey("@synthetic:example.invalid".to_owned());
    let mut state = AppState {
        session: SessionState::Ready(SessionInfo {
            homeserver: "https://example.invalid".to_owned(),
            user_id: account_key.0.clone(),
            device_id: "SYNTHETIC".to_owned(),
            authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
        }),
        ..AppState::default()
    };
    state.rooms = (vec![
        unread_diagnostic_room(room_a),
        unread_diagnostic_room(room_b),
    ])
    .into();
    state.navigation.active_room_id = Some(room_a.to_owned());
    state.timeline.room_id = Some(room_a.to_owned());

    let (
        actor,
        command_tx,
        action_tx,
        _account_rx,
        mut event_rx,
        mut snapshot_rx,
        _navigation_projection_rx,
        event_navigation_prepared_tx,
        focused_projection_tx,
    ) = app_actor_event_navigation_fixture(data_dir.path(), state);
    let actor_task = tokio::spawn(actor.run());
    let event_request_id = RequestId {
        connection_id: RuntimeConnectionId(836),
        sequence: 1,
    };
    command_tx
        .send(CoreCommandEnvelope::Public {
            command: CoreCommand::App(AppCommand::NavigateToEvent {
                request_id: event_request_id,
                room_id: room_a.to_owned(),
                event_id: event_id.to_owned(),
                source: koushi_state::EventNavigationSource::Activity,
                missing_target_policy:
                    koushi_protocol::command::EventNavigationMissingTargetPolicy::LiveFallback,
            }),
            composer_permit: None,
            admission: None,
        })
        .await
        .expect("event navigation command");
    wait_for_local_room_selection(&mut snapshot_rx, room_a).await;

    let room_request_id = RequestId {
        connection_id: RuntimeConnectionId(836),
        sequence: 2,
    };
    command_tx
        .send(CoreCommandEnvelope::Public {
            command: CoreCommand::Room(koushi_protocol::command::RoomCommand::SelectRoom {
                request_id: room_request_id,
                room_id: room_b.to_owned(),
            }),
            composer_permit: None,
            admission: None,
        })
        .await
        .expect("external room selection command");
    wait_for_local_room_selection(&mut snapshot_rx, room_b).await;
    let superseded = tokio::time::timeout(Duration::from_secs(1), async {
        loop {
            if let CoreEvent::IntentLifecycle {
                request_id,
                outcome: IntentOutcome::BenignNoOp(IntentNoOpReason::Superseded),
                ..
            } = event_rx.recv().await.expect("event stream remains open")
                && request_id == event_request_id
            {
                break;
            }
        }
    })
    .await;
    assert!(superseded.is_ok(), "event waiter must settle as Superseded");

    action_tx
        .send(vec![AppAction::SelectRoom {
            room_id: room_b.to_owned(),
        }])
        .await
        .expect("late actor echo of the external selection is fenced");
    tokio::time::timeout(Duration::from_secs(1), async {
        loop {
            if snapshot_rx
                .borrow()
                .state
                .navigation
                .active_room_id
                .as_deref()
                == Some(room_b)
            {
                break;
            }
            snapshot_rx.changed().await.expect("room snapshot");
        }
    })
    .await
    .expect("external room should commit");

    action_tx
        .send(vec![AppAction::SelectRoom {
            room_id: room_a.to_owned(),
        }])
        .await
        .expect("delayed stale select action");
    event_navigation_prepared_tx
        .send(EventNavigationPrepared {
            request_id: event_request_id,
            room_id: room_a.to_owned(),
            event_id: event_id.to_owned(),
            generation: 1,
            result: crate::account::RoomEventLookupResult::Failed,
            shown_in_live_room: false,
        })
        .expect("delayed stale lookup");
    focused_projection_tx
        .send(FocusedProjectionCommitted {
            projection_request_id: event_request_id,
            key: TimelineKey {
                account_key,
                kind: TimelineKind::Focused {
                    room_id: room_a.to_owned(),
                    event_id: event_id.to_owned(),
                },
            },
            actor_generation: 1,
            timeline_generation: TimelineGeneration(1),
            item_count: 1,
            target_present: true,
            thread_root_event_id: None,
        })
        .expect("delayed stale focused commit");
    for _ in 0..4 {
        tokio::task::yield_now().await;
    }
    assert_eq!(
        snapshot_rx
            .borrow()
            .state
            .navigation
            .active_room_id
            .as_deref(),
        Some(room_b)
    );
    assert!(matches!(
        snapshot_rx.borrow().state.navigation.event_navigation,
        koushi_state::EventNavigationState::Idle
    ));
    actor_task.abort();
    let _ = actor_task.await;
}

async fn run_event_navigation_latest_source_case(
    first_source: koushi_state::EventNavigationSource,
    second_source: koushi_state::EventNavigationSource,
    second_policy: koushi_protocol::command::EventNavigationMissingTargetPolicy,
) {
    let data_dir = tempfile::tempdir().expect("runtime data directory");
    let room_a = "!latest-event-room-a:example.invalid";
    let room_b = "!latest-event-room-b:example.invalid";
    let event_a = "$latest-event-a:example.invalid";
    let event_b = "$latest-event-b:example.invalid";
    let account_key = AccountKey("@synthetic:example.invalid".to_owned());
    let mut state = AppState {
        session: SessionState::Ready(SessionInfo {
            homeserver: "https://example.invalid".to_owned(),
            user_id: account_key.0.clone(),
            device_id: "SYNTHETIC".to_owned(),
            authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
        }),
        ..AppState::default()
    };
    state.rooms = (vec![
        unread_diagnostic_room(room_a),
        unread_diagnostic_room(room_b),
    ])
    .into();
    state.navigation.active_room_id = Some(room_a.to_owned());
    state.timeline.room_id = Some(room_a.to_owned());

    let (
        actor,
        command_tx,
        action_tx,
        mut account_rx,
        mut event_rx,
        mut snapshot_rx,
        _navigation_projection_rx,
        event_navigation_prepared_tx,
        focused_projection_tx,
    ) = app_actor_event_navigation_fixture(data_dir.path(), state);
    let actor_task = tokio::spawn(actor.run());
    let first_request_id = RequestId {
        connection_id: RuntimeConnectionId(836),
        sequence: 1,
    };
    let second_request_id = RequestId {
        connection_id: RuntimeConnectionId(836),
        sequence: 2,
    };
    for (request_id, room_id, event_id, source, policy) in [
        (
            first_request_id,
            room_a,
            event_a,
            first_source,
            koushi_protocol::command::EventNavigationMissingTargetPolicy::LiveFallback,
        ),
        (
            second_request_id,
            room_b,
            event_b,
            second_source,
            second_policy,
        ),
    ] {
        command_tx
            .send(CoreCommandEnvelope::Public {
                command: CoreCommand::App(AppCommand::NavigateToEvent {
                    request_id,
                    room_id: room_id.to_owned(),
                    event_id: event_id.to_owned(),
                    source,
                    missing_target_policy: policy,
                }),
                composer_permit: None,
                admission: None,
            })
            .await
            .expect("event navigation command");
        if request_id == first_request_id {
            wait_for_local_room_selection(&mut snapshot_rx, room_a).await;
        }
    }
    wait_for_local_room_selection(&mut snapshot_rx, room_b).await;
    tokio::time::timeout(Duration::from_secs(1), async {
        loop {
            if let CoreEvent::IntentLifecycle {
                request_id,
                outcome: IntentOutcome::BenignNoOp(IntentNoOpReason::Superseded),
                ..
            } = event_rx.recv().await.expect("event stream remains open")
                && request_id == first_request_id
            {
                break;
            }
        }
    })
    .await
    .expect("first source should settle as Superseded");

    action_tx
        .send(vec![AppAction::SelectRoom {
            room_id: room_b.to_owned(),
        }])
        .await
        .expect("late actor echo of the second selection is fenced");
    tokio::time::timeout(Duration::from_secs(1), async {
        loop {
            let snapshot = snapshot_rx.borrow().state.clone();
            if snapshot.navigation.active_room_id.as_deref() == Some(room_b)
                && matches!(
                    snapshot.navigation.event_navigation,
                    koushi_state::EventNavigationState::Opening {
                        source: current_source,
                        ..
                    } if current_source == second_source
                )
            {
                break;
            }
            snapshot_rx
                .changed()
                .await
                .expect("second opening snapshot");
        }
    })
    .await
    .expect("latest source should remain Opening");
    action_tx
        .send(vec![AppAction::SelectRoom {
            room_id: room_a.to_owned(),
        }])
        .await
        .expect("delayed first select action");
    event_navigation_prepared_tx
        .send(EventNavigationPrepared {
            request_id: first_request_id,
            room_id: room_a.to_owned(),
            event_id: event_a.to_owned(),
            generation: 1,
            result: crate::account::RoomEventLookupResult::Failed,
            shown_in_live_room: false,
        })
        .expect("delayed first lookup");
    focused_projection_tx
        .send(FocusedProjectionCommitted {
            projection_request_id: first_request_id,
            key: TimelineKey {
                account_key,
                kind: TimelineKind::Focused {
                    room_id: room_a.to_owned(),
                    event_id: event_a.to_owned(),
                },
            },
            actor_generation: 1,
            timeline_generation: TimelineGeneration(1),
            item_count: 1,
            target_present: true,
            thread_root_event_id: None,
        })
        .expect("delayed first focused commit");
    for _ in 0..4 {
        tokio::task::yield_now().await;
    }
    assert_eq!(
        snapshot_rx
            .borrow()
            .state
            .navigation
            .active_room_id
            .as_deref(),
        Some(room_b)
    );

    loop {
        // #1060: the first navigation's room is already active, so its
        // superseded lookup may be queued ahead of the latest one.
        if let AccountMessage::FindCachedRoomEvent {
            response_tx,
            event_id,
            ..
        } = tokio::time::timeout(Duration::from_secs(1), account_rx.recv())
            .await
            .expect("latest lookup should be routed")
            .expect("latest lookup message")
            && event_id == event_b
        {
            response_tx
                .send(crate::account::RoomEventLookupResult::Missing)
                .expect("latest missing response");
            break;
        }
    }
    let final_state = tokio::time::timeout(Duration::from_secs(1), async {
        loop {
            let snapshot = snapshot_rx.borrow().state.clone();
            let terminal = match second_source {
                koushi_state::EventNavigationSource::Activity
                | koushi_state::EventNavigationSource::Search => matches!(
                    snapshot.navigation.event_navigation,
                    koushi_state::EventNavigationState::LiveFallback {
                        source: current_source,
                        ..
                    } if current_source == second_source
                ),
                koushi_state::EventNavigationSource::Pinned
                | koushi_state::EventNavigationSource::Notification
                | koushi_state::EventNavigationSource::ReplyQuote => matches!(
                    snapshot.navigation.event_navigation,
                    koushi_state::EventNavigationState::Failed {
                        source: current_source,
                        failure_kind: koushi_state::EventNavigationFailureKind::TargetMissing,
                        ..
                    } if current_source == second_source
                ),
            };
            if terminal {
                break snapshot;
            }
            snapshot_rx
                .changed()
                .await
                .expect("latest terminal snapshot");
        }
    })
    .await
    .expect("latest source should settle");
    let expected_outcome = match second_source {
        koushi_state::EventNavigationSource::Activity
        | koushi_state::EventNavigationSource::Search => {
            IntentOutcome::BenignNoOp(IntentNoOpReason::TimelineTargetMissing)
        }
        koushi_state::EventNavigationSource::Pinned
        | koushi_state::EventNavigationSource::Notification
        | koushi_state::EventNavigationSource::ReplyQuote => {
            IntentOutcome::FailedNoOp(IntentNoOpReason::TimelineTargetMissing)
        }
    };
    loop {
        if let CoreEvent::IntentLifecycle {
            request_id,
            outcome,
            ..
        } = event_rx.recv().await.expect("latest event stream")
            && request_id == second_request_id
        {
            assert_eq!(outcome, expected_outcome);
            break;
        }
    }
    assert_eq!(
        final_state.navigation.active_room_id.as_deref(),
        Some(room_b)
    );
    actor_task.abort();
    let _ = actor_task.await;
}

#[tokio::test]
async fn app_actor_latest_event_source_and_policy_wins() {
    run_event_navigation_latest_source_case(
        koushi_state::EventNavigationSource::Activity,
        koushi_state::EventNavigationSource::Search,
        koushi_protocol::command::EventNavigationMissingTargetPolicy::LiveFallback,
    )
    .await;
    run_event_navigation_latest_source_case(
        koushi_state::EventNavigationSource::Search,
        koushi_state::EventNavigationSource::Pinned,
        koushi_protocol::command::EventNavigationMissingTargetPolicy::Fail,
    )
    .await;
}

async fn run_event_navigation_external_supersession_case(command: CoreCommand) {
    let data_dir = tempfile::tempdir().expect("runtime data directory");
    let room_a = "!external-event-room-a:example.invalid";
    let room_b = "!external-event-room-b:example.invalid";
    let event_id = "$external-event:example.invalid";
    let account_key = AccountKey("@synthetic:example.invalid".to_owned());
    let mut state = AppState {
        session: SessionState::Ready(SessionInfo {
            homeserver: "https://example.invalid".to_owned(),
            user_id: account_key.0.clone(),
            device_id: "SYNTHETIC".to_owned(),
            authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
        }),
        ..AppState::default()
    };
    state.rooms = (vec![
        unread_diagnostic_room(room_a),
        unread_diagnostic_room(room_b),
    ])
    .into();
    state.navigation.active_room_id = Some(room_a.to_owned());
    state.timeline.room_id = Some(room_a.to_owned());

    let (
        actor,
        command_tx,
        action_tx,
        _account_rx,
        mut event_rx,
        mut snapshot_rx,
        _navigation_projection_rx,
        event_navigation_prepared_tx,
        focused_projection_tx,
    ) = app_actor_event_navigation_fixture(data_dir.path(), state);
    let actor_task = tokio::spawn(actor.run());
    let event_request_id = RequestId {
        connection_id: RuntimeConnectionId(836),
        sequence: 1,
    };
    command_tx
        .send(CoreCommandEnvelope::Public {
            command: CoreCommand::App(AppCommand::NavigateToEvent {
                request_id: event_request_id,
                room_id: room_a.to_owned(),
                event_id: event_id.to_owned(),
                source: koushi_state::EventNavigationSource::Activity,
                missing_target_policy:
                    koushi_protocol::command::EventNavigationMissingTargetPolicy::LiveFallback,
            }),
            composer_permit: None,
            admission: None,
        })
        .await
        .expect("event navigation command");
    wait_for_local_room_selection(&mut snapshot_rx, room_a).await;

    // #1060: an external room selection commits locally; the other external
    // navigations leave the room unchanged. Either way no stale work may
    // restore the superseded event navigation's room.
    let expected_room = match &command {
        CoreCommand::Room(koushi_protocol::command::RoomCommand::SelectRoom {
            room_id, ..
        }) => room_id.clone(),
        _ => room_a.to_owned(),
    };
    command_tx
        .send(CoreCommandEnvelope::Public {
            command,
            composer_permit: None,
            admission: None,
        })
        .await
        .expect("external navigation command");
    tokio::time::timeout(Duration::from_secs(1), async {
        loop {
            if let CoreEvent::IntentLifecycle {
                request_id,
                outcome: IntentOutcome::BenignNoOp(IntentNoOpReason::Superseded),
                ..
            } = event_rx.recv().await.expect("event stream remains open")
                && request_id == event_request_id
            {
                break;
            }
        }
    })
    .await
    .expect("event waiter should settle as Superseded");
    assert!(matches!(
        snapshot_rx.borrow().state.navigation.event_navigation,
        koushi_state::EventNavigationState::Idle
    ));

    action_tx
        .send(vec![AppAction::SelectRoom {
            room_id: room_a.to_owned(),
        }])
        .await
        .expect("delayed stale select action");
    event_navigation_prepared_tx
        .send(EventNavigationPrepared {
            request_id: event_request_id,
            room_id: room_a.to_owned(),
            event_id: event_id.to_owned(),
            generation: 1,
            result: crate::account::RoomEventLookupResult::Failed,
            shown_in_live_room: false,
        })
        .expect("delayed stale lookup");
    focused_projection_tx
        .send(FocusedProjectionCommitted {
            projection_request_id: event_request_id,
            key: TimelineKey {
                account_key,
                kind: TimelineKind::Focused {
                    room_id: room_a.to_owned(),
                    event_id: event_id.to_owned(),
                },
            },
            actor_generation: 1,
            timeline_generation: TimelineGeneration(1),
            item_count: 1,
            target_present: true,
            thread_root_event_id: None,
        })
        .expect("delayed stale focused commit");
    for _ in 0..4 {
        tokio::task::yield_now().await;
    }
    assert_eq!(
        snapshot_rx
            .borrow()
            .state
            .navigation
            .active_room_id
            .as_deref(),
        Some(expected_room.as_str())
    );
    assert!(matches!(
        snapshot_rx.borrow().state.navigation.event_navigation,
        koushi_state::EventNavigationState::Idle
    ));
    actor_task.abort();
    let _ = actor_task.await;
}

#[tokio::test]
async fn event_navigation_external_room_thread_and_date_cancel_stale_work() {
    let room_b = "!external-event-room-b:example.invalid";
    let commands = [
        CoreCommand::Room(koushi_protocol::command::RoomCommand::SelectRoom {
            request_id: RequestId {
                connection_id: RuntimeConnectionId(836),
                sequence: 2,
            },
            room_id: room_b.to_owned(),
        }),
        CoreCommand::App(AppCommand::OpenThread {
            request_id: RequestId {
                connection_id: RuntimeConnectionId(836),
                sequence: 2,
            },
            room_id: room_b.to_owned(),
            root_event_id: "$external-root:example.invalid".to_owned(),
            intent: koushi_state::ThreadOpenIntent::ExistingThread,
        }),
        CoreCommand::App(AppCommand::OpenTimelineAtTimestamp {
            request_id: RequestId {
                connection_id: RuntimeConnectionId(836),
                sequence: 2,
            },
            room_id: room_b.to_owned(),
            timestamp_ms: 1_700_000_000_000,
        }),
    ];
    for command in commands {
        run_event_navigation_external_supersession_case(command).await;
    }
}

#[tokio::test(start_paused = true)]
async fn current_event_navigation_deadline_failure_clears_focused_owner_and_fences_stale_work() {
    let data_dir = tempfile::tempdir().expect("runtime data directory");
    let room_id = "!focused-room:example.invalid".to_owned();
    let event_id = "$focused-event:example.invalid".to_owned();
    let account_key = AccountKey("@synthetic:example.invalid".to_owned());
    let generation = 7;
    let request_id = RequestId {
        connection_id: RuntimeConnectionId(836),
        sequence: 1,
    };
    let focused_key = TimelineKey {
        account_key: account_key.clone(),
        kind: TimelineKind::Focused {
            room_id: room_id.clone(),
            event_id: event_id.clone(),
        },
    };
    let mut state = AppState {
        session: SessionState::Ready(SessionInfo {
            homeserver: "https://example.invalid".to_owned(),
            user_id: account_key.0.clone(),
            device_id: "SYNTHETIC".to_owned(),
            authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
        }),
        focused_context: koushi_state::FocusedContextState::Open {
            room_id: room_id.clone(),
            event_id: event_id.clone(),
            is_subscribed: true,
        },
        ..AppState::default()
    };
    state.navigation.active_room_id = Some(room_id.clone());
    state.navigation.event_navigation = koushi_state::EventNavigationState::Opening {
        generation,
        source: koushi_state::EventNavigationSource::Activity,
    };

    let (
        mut actor,
        _command_tx,
        _action_tx,
        mut account_rx,
        mut event_rx,
        mut snapshot_rx,
        mut navigation_projection_rx,
        _event_navigation_prepared_tx,
        _focused_projection_tx,
    ) = app_actor_event_navigation_fixture(data_dir.path(), state);
    let pending = PendingEventNavigation {
        prior_selection: Default::default(),
        request_id,
        select_request_id: RequestId {
            connection_id: request_id.connection_id,
            sequence: 2,
        },
        room_id: room_id.clone(),
        event_id: event_id.clone(),
        source: koushi_state::EventNavigationSource::Activity,
        generation,
    };
    let prepared = EventNavigationPrepared {
        request_id,
        room_id: room_id.clone(),
        event_id: event_id.clone(),
        generation,
        result: crate::account::RoomEventLookupResult::Failed,
        shown_in_live_room: false,
    };
    actor.pending_event_navigation = Some(pending.clone());
    actor.pending_focused_navigation = Some(PendingFocusedNavigation {
        projection_request_id: request_id,
        key: focused_key.clone(),
        room_id: room_id.clone(),
        event_id: event_id.clone(),
        allow_live_fallback: true,
        generation: Some(TimelineGeneration(generation)),
    });
    actor.event_navigation_deadline_task =
        Some(crate::runtime::navigation::spawn_event_navigation_deadline(
            actor.event_navigation_prepared_tx.clone(),
            prepared.clone(),
            crate::runtime::navigation::EVENT_NAVIGATION_TIMEOUT,
        ));
    tokio::task::yield_now().await;
    tokio::time::advance(crate::runtime::navigation::EVENT_NAVIGATION_TIMEOUT).await;
    let deadline_prepared = actor
        .event_navigation_prepared_rx
        .recv()
        .await
        .expect("current deadline should prepare a failure");
    assert_eq!(deadline_prepared, prepared);

    actor
        .handle_event_navigation_prepared(deadline_prepared)
        .await;

    assert!(matches!(
        actor.state.navigation.event_navigation,
        koushi_state::EventNavigationState::Failed {
            generation: current_generation,
            source: koushi_state::EventNavigationSource::Activity,
            failure_kind: koushi_state::EventNavigationFailureKind::Timeline,
        } if current_generation == generation
    ));
    assert!(actor.pending_event_navigation.is_none());
    assert!(actor.pending_focused_navigation.is_none());
    let failed_snapshot = snapshot_rx.borrow_and_update().clone();
    assert!(matches!(
        failed_snapshot.state.navigation.event_navigation,
        koushi_state::EventNavigationState::Failed {
            generation: current_generation,
            source: koushi_state::EventNavigationSource::Activity,
            failure_kind: koushi_state::EventNavigationFailureKind::Timeline,
        } if current_generation == generation
    ));

    let published = event_rx.recv().await.expect("failure snapshot event");
    let published_generation = match published {
        CoreEvent::StateDelta(delta) => delta.generation,
        _ => panic!("failure lifecycle must follow its state publication"),
    };
    assert_eq!(published_generation, failed_snapshot.generation);
    let lifecycle = event_rx.recv().await.expect("failure lifecycle event");
    assert!(matches!(
        lifecycle,
        CoreEvent::IntentLifecycle {
            request_id: lifecycle_request_id,
            outcome: IntentOutcome::FailedNoOp(IntentNoOpReason::RoomNotInState),
            published_generation: lifecycle_generation,
        } if lifecycle_request_id == request_id && lifecycle_generation == published_generation
    ));
    assert!(matches!(
        event_rx.try_recv(),
        Err(broadcast::error::TryRecvError::Empty)
    ));

    // #1060: the focused owner is retired through the retained desired
    // foreground, never through an AccountActor mailbox admission.
    assert!(
        navigation_projection_rx
            .has_changed()
            .expect("navigation projection channel"),
        "the focused release must be admitted"
    );
    assert_eq!(navigation_projection_rx.borrow_and_update().focused, None);
    assert!(matches!(
        account_rx.try_recv(),
        Err(mpsc::error::TryRecvError::Empty)
    ));

    let newer_generation = generation + 1;
    let newer_request_id = RequestId {
        connection_id: request_id.connection_id,
        sequence: 3,
    };
    let newer_room_id = "!newer-room:example.invalid".to_owned();
    let newer_event_id = "$newer-event:example.invalid".to_owned();
    let newer_key = TimelineKey {
        account_key: AccountKey("@synthetic:example.invalid".to_owned()),
        kind: TimelineKind::Focused {
            room_id: newer_room_id.clone(),
            event_id: newer_event_id.clone(),
        },
    };
    reduce(
        &mut actor.state,
        AppAction::EventNavigationStarted {
            source: koushi_state::EventNavigationSource::Search,
        },
    );
    actor.state.focused_context = koushi_state::FocusedContextState::Open {
        room_id: newer_room_id.clone(),
        event_id: newer_event_id.clone(),
        is_subscribed: true,
    };
    actor.pending_event_navigation = Some(PendingEventNavigation {
        prior_selection: Default::default(),
        request_id: newer_request_id,
        select_request_id: RequestId {
            connection_id: newer_request_id.connection_id,
            sequence: 4,
        },
        room_id: newer_room_id.clone(),
        event_id: newer_event_id.clone(),
        source: koushi_state::EventNavigationSource::Search,
        generation: newer_generation,
    });
    actor.pending_focused_navigation = Some(PendingFocusedNavigation {
        projection_request_id: newer_request_id,
        key: newer_key,
        room_id: newer_room_id,
        event_id: newer_event_id,
        allow_live_fallback: true,
        generation: Some(TimelineGeneration(newer_generation)),
    });
    actor.publish_state_delta_from_published();
    let _ = event_rx.recv().await.expect("newer opening publication");
    let pending_event_after_opening = actor.pending_event_navigation.clone();
    let pending_focused_after_opening = actor.pending_focused_navigation.clone();

    actor.handle_event_navigation_prepared(prepared).await;

    assert!(matches!(
        actor.state.navigation.event_navigation,
        koushi_state::EventNavigationState::Opening {
            generation: current_generation,
            source: koushi_state::EventNavigationSource::Search,
        } if current_generation == newer_generation
    ));
    assert_eq!(actor.pending_event_navigation, pending_event_after_opening);
    assert_eq!(
        actor.pending_focused_navigation,
        pending_focused_after_opening
    );
    assert!(matches!(
        event_rx.try_recv(),
        Err(broadcast::error::TryRecvError::Empty)
    ));
    assert!(matches!(
        account_rx.try_recv(),
        Err(mpsc::error::TryRecvError::Empty)
    ));
}

#[tokio::test]
async fn focused_subscription_failure_settles_the_current_event_navigation_promptly() {
    // #1146: a bounded TimelineManager build failure/timeout must leave the
    // pending state immediately, not only at the 15 s navigation deadline.
    let data_dir = tempfile::tempdir().expect("runtime data directory");
    let room_id = "!focused-room:example.invalid".to_owned();
    let event_id = "$focused-event:example.invalid".to_owned();
    let account_key = AccountKey("@synthetic:example.invalid".to_owned());
    let generation = 9;
    let request_id = RequestId {
        connection_id: RuntimeConnectionId(1146),
        sequence: 1,
    };
    let focused_key = TimelineKey {
        account_key: account_key.clone(),
        kind: TimelineKind::Focused {
            room_id: room_id.clone(),
            event_id: event_id.clone(),
        },
    };
    let mut state = AppState {
        session: SessionState::Ready(SessionInfo {
            homeserver: "https://example.invalid".to_owned(),
            user_id: account_key.0.clone(),
            device_id: "SYNTHETIC".to_owned(),
            authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
        }),
        focused_context: koushi_state::FocusedContextState::Opening {
            room_id: room_id.clone(),
            event_id: event_id.clone(),
        },
        ..AppState::default()
    };
    state.navigation.active_room_id = Some(room_id.clone());
    state.navigation.event_navigation = koushi_state::EventNavigationState::Opening {
        generation,
        source: koushi_state::EventNavigationSource::Activity,
    };
    let (
        mut actor,
        _command_tx,
        _action_tx,
        _account_rx,
        mut event_rx,
        _snapshot_rx,
        mut navigation_projection_rx,
        _event_navigation_prepared_tx,
        _focused_projection_tx,
    ) = app_actor_event_navigation_fixture(data_dir.path(), state);
    actor.pending_event_navigation = Some(PendingEventNavigation {
        prior_selection: Default::default(),
        request_id,
        select_request_id: RequestId {
            connection_id: request_id.connection_id,
            sequence: 2,
        },
        room_id: room_id.clone(),
        event_id: event_id.clone(),
        source: koushi_state::EventNavigationSource::Activity,
        generation,
    });
    actor.pending_focused_navigation = Some(PendingFocusedNavigation {
        projection_request_id: request_id,
        key: focused_key.clone(),
        room_id: room_id.clone(),
        event_id: event_id.clone(),
        allow_live_fallback: true,
        generation: Some(TimelineGeneration(generation)),
    });

    // A stale failure for another focused target is not this navigation's.
    actor
        .commit_action_batch(
            vec![AppAction::FocusedContextSubscriptionFailed {
                room_id: room_id.clone(),
                event_id: "$stale-event:example.invalid".to_owned(),
                message: "timeline subscription failed".to_owned(),
                failure_kind: koushi_state::OperationFailureKind::Sdk,
            }],
            ActionBatchOrigin::Actor,
        )
        .await;
    assert!(actor.pending_event_navigation.is_some());
    assert!(matches!(
        actor.state.navigation.event_navigation,
        koushi_state::EventNavigationState::Opening { .. }
    ));

    actor
        .commit_action_batch(
            vec![AppAction::FocusedContextSubscriptionFailed {
                room_id: room_id.clone(),
                event_id: event_id.clone(),
                message: "timeline subscription failed".to_owned(),
                failure_kind: koushi_state::OperationFailureKind::Sdk,
            }],
            ActionBatchOrigin::Actor,
        )
        .await;

    assert!(matches!(
        actor.state.navigation.event_navigation,
        koushi_state::EventNavigationState::Failed {
            generation: current_generation,
            source: koushi_state::EventNavigationSource::Activity,
            failure_kind: koushi_state::EventNavigationFailureKind::Timeline,
        } if current_generation == generation
    ));
    assert!(actor.pending_event_navigation.is_none());
    assert!(actor.pending_focused_navigation.is_none());
    assert!(actor.event_navigation_deadline_task.is_none());
    let mut lifecycle = None;
    while let Ok(event) = event_rx.try_recv() {
        if let CoreEvent::IntentLifecycle {
            request_id: lifecycle_request_id,
            outcome,
            ..
        } = event
            && lifecycle_request_id == request_id
        {
            assert!(lifecycle.is_none(), "exactly one terminal");
            lifecycle = Some(outcome);
        }
    }
    assert_eq!(
        lifecycle,
        Some(IntentOutcome::FailedNoOp(IntentNoOpReason::RoomNotInState))
    );
    assert_eq!(navigation_projection_rx.borrow_and_update().focused, None);
}

async fn wait_for_runtime_sync_running(runtime: &CoreRuntime, stage: &'static str) {
    let mut snapshot_rx = runtime.snapshot_rx.clone();
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            if matches!(
                snapshot_rx.borrow().state.sync,
                koushi_state::SyncState::Running
            ) {
                return;
            }
            snapshot_rx
                .changed()
                .await
                .unwrap_or_else(|_| panic!("snapshot channel closed during {stage}"));
        }
    })
    .await
    .unwrap_or_else(|_| {
        panic!(
            "sync start timed out during {stage}: {:?}",
            runtime.snapshot_rx.borrow().state.sync
        )
    });
}

/// Issue #1062: a successful leave arrives as an actor-projected
/// `RoomLeftLocally`. When the left room is a child of the selected Space, the
/// runtime routes a fresh Space children load to the room actor under the new
/// generation, without waiting for the renderer to ask.
#[tokio::test]
async fn leaving_a_selected_space_child_routes_a_space_children_reload() {
    let data_dir = tempfile::tempdir().expect("runtime data directory");
    let space_id = "!leave-space:example.invalid";
    let child_id = "!leave-child:example.invalid";
    let mut state = AppState {
        session: SessionState::Ready(SessionInfo {
            homeserver: "https://example.invalid".to_owned(),
            user_id: "@synthetic:example.invalid".to_owned(),
            device_id: "SYNTHETIC".to_owned(),
            authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
        }),
        ..AppState::default()
    };
    state.rooms = (vec![unread_diagnostic_room(child_id)]).into();
    state.spaces = vec![koushi_state::SpaceSummary {
        space_id: space_id.to_owned(),
        raw_name: None,
        display_name: "Synthetic space".to_owned(),
        avatar: None,
        join_rule: None,
        topic: None,
        child_room_ids: vec![child_id.to_owned()],
        parent_side_child_room_ids: vec![child_id.to_owned()],
        order: None,
    }];
    state.navigation.active_space_id = Some(space_id.to_owned());
    state.space_children = koushi_state::SpaceChildrenState {
        selected_space_id: Some(space_id.to_owned()),
        generation: 7,
        children: vec![koushi_state::SpaceChildSummary {
            room_id: child_id.to_owned(),
            display_name: "Synthetic room".to_owned(),
            display_name_placeholder: None,
            avatar: None,
            topic: None,
            membership: koushi_state::SpaceChildMembership::Joined,
            can_join: false,
            suggested: false,
            is_space: false,
            joined_members: 2,
        }],
        load: koushi_state::SpaceChildrenLoadState::Idle,
        ..Default::default()
    };

    let (
        actor,
        _command_tx,
        action_tx,
        mut account_rx,
        _event_rx,
        _snapshot_rx,
        _navigation_projection_rx,
        _event_navigation_prepared_tx,
        _focused_projection_tx,
    ) = app_actor_event_navigation_fixture(data_dir.path(), state);
    let actor_task = tokio::spawn(actor.run());

    action_tx
        .send(vec![AppAction::RoomLeftLocally {
            room_id: child_id.to_owned(),
        }])
        .await
        .expect("leave action");

    let reload = tokio::time::timeout(Duration::from_secs(1), async {
        loop {
            if let AccountMessage::RoomCommand(
                koushi_protocol::command::RoomCommand::LoadSpaceChildren {
                    request_id,
                    space_id,
                    generation,
                },
            ) = account_rx.recv().await.expect("account message")
            {
                break (request_id, space_id, generation);
            }
        }
    })
    .await
    .expect("a leave of a selected Space child should reload its children");
    assert_eq!(reload.0.connection_id, INTERNAL_RUNTIME_CONNECTION_ID);
    assert_eq!(reload.1, space_id);
    assert_eq!(reload.2, 8);

    actor_task.abort();
}

#[tokio::test]
async fn account_settings_load_failure_is_retryable_and_never_persists_defaults() {
    let data_dir = tempfile::tempdir().expect("runtime data directory");
    let info = SessionInfo {
        homeserver: "https://example.invalid".to_owned(),
        user_id: "@settings:example.invalid".to_owned(),
        device_id: "SYNTHETIC".to_owned(),
        authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
    };
    let key_id = session_key_id_from_info(&info);
    let mut stored = koushi_state::AccountSettingsValues::default();
    stored.notifications.send_read_receipts = false;
    let state = AppState {
        session: SessionState::Ready(info),
        ..AppState::default()
    };
    let (mut actor, ..) = app_actor_event_navigation_fixture(data_dir.path(), state);
    actor
        .composer_draft_store_actor
        .save_account_settings(&key_id, &stored)
        .expect("seed account settings");
    let account_settings_file = actor
        .composer_draft_store_actor
        .account_local_data_dir(&key_id)
        .join("settings/account-settings.v1.enc");
    let original_settings =
        std::fs::read(&account_settings_file).expect("valid encrypted settings");
    std::fs::write(&account_settings_file, b"corrupt settings").expect("corrupt test file");

    actor.load_account_settings_for_current_session().await;
    assert!(actor.account_settings_loaded_for.is_none());
    assert!(
        !actor
            .state
            .settings
            .values
            .notifications
            .desktop_notifications
    );
    assert!(!actor.state.settings.values.notifications.message_previews);
    assert!(!actor.state.settings.values.notifications.send_read_receipts);
    assert!(
        !actor
            .state
            .settings
            .values
            .notifications
            .send_typing_notifications
    );
    assert!(!actor.state.settings.values.display.url_previews_enabled);
    assert!(
        !actor
            .state
            .settings
            .values
            .display
            .encrypted_url_previews_enabled
    );
    assert!(
        !actor
            .state
            .settings
            .values
            .search_crawler
            .include_media_captions
    );
    assert!(!actor.state.settings.values.search_crawler.include_filenames);

    let request_id = RequestId {
        connection_id: koushi_protocol::ids::RuntimeConnectionId(1),
        sequence: 17,
    };
    let patch = SettingsPatch {
        appearance: Some(koushi_state::AppearanceSettings {
            theme: koushi_state::ThemePreference::Dark,
            ..koushi_state::AppearanceSettings::default()
        }),
        notifications: Some(actor.state.settings.values.notifications.clone()),
        ..SettingsPatch::default()
    };
    actor
        .handle_app_effects(
            request_id,
            vec![AppEffect::PersistSettings {
                request_id: request_id.sequence,
                values: actor.state.settings.values.clone(),
                patch: Box::new(patch),
            }],
        )
        .await;
    assert_eq!(
        std::fs::read(&account_settings_file).expect("account settings remain untouched"),
        b"corrupt settings"
    );
    assert_eq!(
        actor
            .settings_store
            .load()
            .expect("global settings remain untouched")
            .appearance
            .theme,
        koushi_state::ThemePreference::System
    );

    let mut app_values = actor.state.settings.values.clone();
    app_values.appearance.theme = koushi_state::ThemePreference::Dark;
    let app_patch = SettingsPatch {
        scope: Some(koushi_state::SettingsPatchScope::App),
        appearance: Some(app_values.appearance.clone()),
        ..SettingsPatch::default()
    };
    let app_request_id = RequestId {
        connection_id: koushi_protocol::ids::RuntimeConnectionId(1),
        sequence: 18,
    };
    actor
        .handle_app_effects(
            app_request_id,
            vec![AppEffect::PersistSettings {
                request_id: app_request_id.sequence,
                values: app_values,
                patch: Box::new(app_patch),
            }],
        )
        .await;
    assert_eq!(
        actor
            .settings_store
            .load()
            .expect("app-only patch persists without account settings")
            .appearance
            .theme,
        koushi_state::ThemePreference::Dark
    );
    assert_eq!(
        std::fs::read(&account_settings_file).expect("account settings remain untouched"),
        b"corrupt settings"
    );

    std::fs::write(&account_settings_file, original_settings)
        .expect("restore valid encrypted settings");
    assert!(
        actor
            .composer_draft_store_actor
            .load_account_settings(&key_id)
            .is_ok()
    );
    assert!(
        actor
            .settings_store
            .legacy_account_settings()
            .expect("global settings are readable")
            .is_none()
    );
    assert_eq!(
        account_settings_session_key(&actor.state),
        Some(key_id.clone())
    );
    actor.load_account_settings_for_current_session().await;
    assert_eq!(actor.account_settings_loaded_for, Some(key_id));
    assert!(!actor.state.settings.values.notifications.send_read_receipts);
}

/// #1150: the per-account event queue must not pre-allocate hundreds of MiB.
#[test]
fn event_queue_slots_stay_within_the_documented_budget() {
    let slot_bytes = std::mem::size_of::<koushi_protocol::event::CoreEvent>();
    let ring_bytes =
        EVENT_QUEUE_CAPACITY.next_power_of_two() * (slot_bytes + EVENT_QUEUE_SLOT_OVERHEAD_BYTES);
    assert!(
        ring_bytes <= EVENT_QUEUE_SLOT_BUDGET_BYTES,
        "event-queue ring {ring_bytes} B exceeds the {EVENT_QUEUE_SLOT_BUDGET_BYTES} B budget"
    );
}

/// #1160: the open command and its projection must be observable through the
/// production `CoreConnection` command lane and emitted `CoreEvent` stream, not
/// only by calling `reduce` and `build_state_delta` directly.
#[tokio::test]
async fn scheduled_sends_open_command_emits_the_projection_through_the_runtime() {
    let (runtime, _stores) = CoreRuntime::start_isolated_with_event_capacity(64);
    let mut connection = runtime.attach();

    let mut store = koushi_state::ScheduledSendStore {
        capability: koushi_state::ScheduledSendCapability::LocalFallback,
        items: Default::default(),
    };
    store.insert(koushi_state::ScheduledSendItem {
        scheduled_id: "sched-runtime".to_owned(),
        room_id: "!room:example.invalid".to_owned(),
        thread_root_event_id: None,
        body: "runtime body".to_owned(),
        document: None,
        send_at_ms: 1_900_000_000_000,
        handle: koushi_state::ScheduledSendHandle::Local,
        is_dispatching: false,
    });
    let room = RoomSummary {
        display_name_placeholder: None,
        display_label_placeholder: None,
        room_id: "!room:example.invalid".to_owned(),
        display_name: "Room".to_owned(),
        display_label: "Room".to_owned(),
        original_display_label: "Room".to_owned(),
        avatar: None,
        is_dm: false,
        dm_user_ids: Vec::new(),
        tags: RoomTags::default(),
        unread_count: 0,
        notification_count: 0,
        highlight_count: 0,
        thread_unread_count: 0,
        thread_highlight_count: 0,
        marked_unread: false,
        recency_stamp: None,
        conversation_activity: None,
        latest_event: None,
        parent_space_ids: Vec::new(),
        dm_space_ids: Vec::new(),
        is_encrypted: false,
        joined_members: 0,
    };

    runtime
        .inject_actions(vec![
            AppAction::AppStarted,
            AppAction::RestoreSessionSucceeded(SessionInfo {
                homeserver: "https://example.invalid".to_owned(),
                user_id: "@me:example.invalid".to_owned(),
                device_id: "DEVICE".to_owned(),
                authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
            }),
            AppAction::CurrentDeviceTrustChanged(koushi_state::CurrentDeviceTrustState::Verified),
            AppAction::RoomListUpdated {
                rooms: vec![room],
                spaces: Vec::new(),
            },
            AppAction::ScheduledSendsLoaded {
                scheduled_sends: store,
            },
        ])
        .await;
    wait_for_runtime_snapshot(&mut connection, |state| {
        matches!(state.session, koushi_state::SessionState::Ready(_))
            && state.scheduled_sends.items.contains_key("sched-runtime")
    })
    .await;

    let request_id = connection.next_request_id();
    connection
        .command(CoreCommand::App(AppCommand::OpenScheduledSendsList {
            request_id,
            scope: koushi_state::ScheduledSendsScope::Home,
        }))
        .await
        .expect("open command must be admitted");

    let delta = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            match connection
                .recv_event()
                .await
                .expect("event stream stays open")
            {
                CoreEvent::StateDelta(delta)
                    if matches!(
                        delta.changed.scheduled_sends_list,
                        Some(koushi_state::ScheduledSendsListState::Open { .. })
                    ) =>
                {
                    return delta;
                }
                _ => {}
            }
        }
    })
    .await
    .expect("the open command must emit its projection through a production StateDelta");
    let Some(koushi_state::ScheduledSendsListState::Open { items, .. }) =
        delta.changed.scheduled_sends_list
    else {
        unreachable!("the guarded delta slice is the open projection");
    };
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].scheduled_id, "sched-runtime");
    assert_eq!(items[0].body, "runtime body");

    runtime.shutdown_handle().abort();
}

mod activity_renderer_states;
mod anchored_send;
mod indexing_policy_fence;
mod navigation_network;
mod reply_quote_in_place;
mod search_navigation_owner;
mod search_thread_target;
mod settings_loading;
mod space_order;

/// #1524: a direct search may not reach the GUI's search state. It is
/// forwarded to the account runtime with the caller's own room filter and
/// content policy, and no `AppAction` is reduced, so a GUI search in flight
/// keeps its query, results and owner.
#[tokio::test]
async fn a_direct_search_never_reduces_gui_search_state() {
    let data_dir = tempfile::tempdir().expect("runtime data directory");
    let session = SessionInfo {
        homeserver: "https://example.invalid".to_owned(),
        user_id: "@synthetic:example.invalid".to_owned(),
        device_id: "SYNTHETIC".to_owned(),
        authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
    };
    let state = AppState {
        session: SessionState::Ready(session),
        ..AppState::default()
    };
    let (mut actor, _command_tx, _action_tx, mut account_rx, _event_rx, ..) =
        app_actor_event_navigation_fixture(data_dir.path(), state);

    // Seed the GUI's own search state and owner, as a user typing in the
    // search pane would.
    let gui_request = RequestId {
        connection_id: RuntimeConnectionId(5),
        sequence: 7,
    };
    actor.active_search_request = Some(ActiveSearchRequest::dispatched(gui_request));
    actor.reduce_app_action_state(AppAction::SearchSubmitted {
        request_id: gui_request.sequence,
        connection_id: gui_request.connection_id.0,
        query: "gui query".to_owned(),
        scope: koushi_state::SearchScope::AllRooms,
    });
    let gui_search = actor.state.search.clone();

    let (response, _result) = oneshot::channel();
    actor
        .handle_direct_search(
            "mcp query".to_owned(),
            vec!["!caller:example.invalid".to_owned()],
            response,
        )
        .await;

    let forwarded = account_rx.recv().await.expect("a forwarded request");
    match forwarded {
        AccountMessage::DirectSearch {
            query,
            room_ids,
            content_policy,
            ..
        } => {
            assert_eq!(query, "mcp query");
            assert_eq!(room_ids, vec!["!caller:example.invalid".to_owned()]);
            assert_eq!(
                content_policy.include_filenames,
                actor.state.settings.values.search_crawler.include_filenames,
                "the account's content policy travels with the request"
            );
        }
        _ => panic!("unexpected account message"),
    }
    assert_eq!(actor.state.search, gui_search, "GUI search state unchanged");
    assert_eq!(
        actor.active_search_request.map(|owner| owner.request_id),
        Some(gui_request),
        "the GUI owner keeps its request"
    );
}

/// #1524: an attachment fetch is forwarded straight to the account runtime
/// with the caller's own target. No timeline subscription is created and no
/// GUI event is published, so the fetch cannot depend on presentation state.
#[tokio::test]
async fn a_direct_attachment_does_not_touch_gui_state_or_events() {
    let data_dir = tempfile::tempdir().expect("runtime data directory");
    let session = SessionInfo {
        homeserver: "https://example.invalid".to_owned(),
        user_id: "@synthetic:example.invalid".to_owned(),
        device_id: "SYNTHETIC".to_owned(),
        authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
    };
    let state = AppState {
        session: SessionState::Ready(session),
        ..AppState::default()
    };
    let (mut actor, _command_tx, _action_tx, mut account_rx, mut event_rx, ..) =
        app_actor_event_navigation_fixture(data_dir.path(), state);
    let navigation_before = actor.state.navigation.active_room_id.clone();

    let (response, _result) = oneshot::channel();
    actor
        .handle_direct_attachment(
            "!target:example.invalid".to_owned(),
            "$target:example.invalid".to_owned(),
            true,
            response,
        )
        .await;

    let forwarded = account_rx.recv().await.expect("a forwarded request");
    match forwarded {
        AccountMessage::DirectAttachment {
            room_id,
            event_id,
            thumbnail,
            ..
        } => {
            assert_eq!(room_id, "!target:example.invalid");
            assert_eq!(event_id, "$target:example.invalid");
            assert!(thumbnail, "the caller's thumbnail choice travels");
        }
        _ => panic!("unexpected account message"),
    }
    assert_eq!(actor.state.navigation.active_room_id, navigation_before);
    assert!(
        event_rx.try_recv().is_err(),
        "no GUI event may be published"
    );
}

/// #1524: two assistant searches in flight keep separate identities and
/// filters. Neither forwards over the other's reply, so one caller's result
/// can never be delivered to another.
#[tokio::test]
async fn two_direct_searches_keep_their_own_identity_and_filter() {
    let data_dir = tempfile::tempdir().expect("runtime data directory");
    let session = SessionInfo {
        homeserver: "https://example.invalid".to_owned(),
        user_id: "@synthetic:example.invalid".to_owned(),
        device_id: "SYNTHETIC".to_owned(),
        authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
    };
    let state = AppState {
        session: SessionState::Ready(session),
        ..AppState::default()
    };
    let (mut actor, _command_tx, _action_tx, mut account_rx, _event_rx, ..) =
        app_actor_event_navigation_fixture(data_dir.path(), state);

    let (response_a, result_a) = oneshot::channel();
    let (response_b, result_b) = oneshot::channel();
    actor
        .handle_direct_search(
            "alpha".to_owned(),
            vec!["!a:example.invalid".to_owned()],
            response_a,
        )
        .await;
    actor
        .handle_direct_search(
            "beta".to_owned(),
            vec!["!b:example.invalid".to_owned()],
            response_b,
        )
        .await;

    let (query_a, filter_a, reply_a) = match account_rx.recv().await.expect("first request") {
        AccountMessage::DirectSearch {
            query,
            room_ids,
            response,
            ..
        } => (query, room_ids, response),
        _ => panic!("unexpected account message"),
    };
    let (query_b, filter_b, reply_b) = match account_rx.recv().await.expect("second request") {
        AccountMessage::DirectSearch {
            query,
            room_ids,
            response,
            ..
        } => (query, room_ids, response),
        _ => panic!("unexpected account message"),
    };
    assert_eq!(
        (query_a.as_str(), filter_a),
        ("alpha", vec!["!a:example.invalid".to_owned()])
    );
    assert_eq!(
        (query_b.as_str(), filter_b),
        ("beta", vec!["!b:example.invalid".to_owned()])
    );

    let _ = reply_a.send(Ok(vec![koushi_protocol::event::SearchResultItem {
        room_id: "!a:example.invalid".to_owned(),
        event_id: "$a:example.invalid".to_owned(),
        snippet: "alpha".to_owned(),
        sender_id: "@a:example.invalid".to_owned(),
        timestamp_ms: 1_700_000_000_000,
    }]));
    let _ = reply_b.send(Ok(Vec::new()));

    let results_a = result_a.await.expect("first reply").expect("first result");
    let results_b = result_b
        .await
        .expect("second reply")
        .expect("second result");
    assert_eq!(results_a.len(), 1);
    assert_eq!(results_a[0].snippet, "alpha");
    assert!(results_b.is_empty());
    assert_eq!(actor.state.search, koushi_state::SearchState::Closed);
}

/// #2542: once AppActor accepts a migrated room-key import and enqueues it on
/// AccountActor, dropping the AccountActor queue before the handler takes the
/// staging file must delete that plaintext staging file immediately — even
/// while the registry itself is still alive. A user-picked import path queued
/// on the same channel is unregistered without deleting the user's file.
#[tokio::test]
async fn dropping_the_account_queue_after_import_acceptance_deletes_the_staging_file() {
    use crate::native_artifact::{NativeArtifactKind, NativeArtifactPort, NativeArtifactRegistry};

    let data_dir = tempfile::tempdir().expect("runtime data directory");
    let staging_dir = tempfile::tempdir().expect("staging directory");
    let staging = staging_dir.path().join("koushi-migrated-keys-queued.json");
    let picked = staging_dir.path().join("user-picked-keys-queued.txt");
    std::fs::write(&staging, b"{\"version\":1,\"keys\":[]}").expect("staging file");
    std::fs::write(&picked, b"user-picked-keys").expect("picked file");

    let session = SessionInfo {
        homeserver: "https://example.invalid".to_owned(),
        user_id: "@synthetic:example.invalid".to_owned(),
        device_id: "SYNTHETIC".to_owned(),
        authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
    };
    let state = AppState {
        session: SessionState::Ready(session),
        ..AppState::default()
    };
    let (mut actor, command_tx, _action_tx, account_rx, _event_rx, ..) =
        app_actor_event_navigation_fixture(data_dir.path(), state);
    let registry = Arc::new(NativeArtifactRegistry::new());
    actor.account_actor.set_native_artifacts(registry.clone());
    let actor_task = executor::spawn(actor.run());

    let migrated_request_id = RequestId {
        connection_id: RuntimeConnectionId(7),
        sequence: 1,
    };
    registry
        .register(
            migrated_request_id,
            NativeArtifactKind::MigratedRoomKeysStaging,
            staging.clone(),
        )
        .expect("register migrated staging file");

    let (migrated_admission_tx, migrated_admission_rx) = oneshot::channel();
    command_tx
        .send(CoreCommandEnvelope::Public {
            command: CoreCommand::Account(AccountCommand::ImportMigratedRoomKeys {
                request_id: migrated_request_id,
            }),
            composer_permit: None,
            admission: Some(migrated_admission_tx),
        })
        .await
        .expect("submit migrated key import");
    migrated_admission_rx
        .await
        .expect("migrated key import must be accepted by AppActor");

    assert!(
        !registry.take_rejection(
            migrated_request_id,
            NativeArtifactKind::MigratedRoomKeysStaging
        ),
        "accepted import must not be marked rejected before the queue drops"
    );
    assert!(
        staging.exists(),
        "staging file stays on disk while the accepted import waits in the queue"
    );
    assert!(!registry.is_empty());

    let picked_request_id = RequestId {
        connection_id: RuntimeConnectionId(7),
        sequence: 2,
    };
    registry
        .register(
            picked_request_id,
            NativeArtifactKind::RoomKeyImportSource,
            picked.clone(),
        )
        .expect("register user-picked import file");

    let (picked_admission_tx, picked_admission_rx) = oneshot::channel();
    command_tx
        .send(CoreCommandEnvelope::Public {
            command: CoreCommand::Account(AccountCommand::ImportRoomKeys {
                request_id: picked_request_id,
                request: koushi_protocol::RoomKeyImportRequest {
                    passphrase: koushi_state::AuthSecret::new("synthetic-passphrase"),
                },
            }),
            composer_permit: None,
            admission: Some(picked_admission_tx),
        })
        .await
        .expect("submit user-picked key import");
    picked_admission_rx
        .await
        .expect("user-picked key import must be accepted by AppActor");
    assert!(picked.exists());

    // Drop the AccountActor queue before any handler can take either artifact,
    // while both the registry and AppActor remain alive.
    drop(account_rx);

    assert!(
        !staging.exists(),
        "dropping the AccountActor queue after acceptance must delete the staging file"
    );
    assert!(
        picked.exists(),
        "dropping the AccountActor queue must never delete a user-picked file"
    );
    assert!(
        registry.is_empty(),
        "dropping the AccountActor queue must clear unconsumed native-artifact entries"
    );

    drop(command_tx);
    let _ = actor_task.await;
}

#[path = "tests/direct_activity.rs"]
mod direct_activity;

#[path = "tests/session_token_admission.rs"]
mod session_token_admission;

#[path = "tests/direct_history.rs"]
mod direct_history;

#[path = "tests/assistant_drafts.rs"]
mod assistant_drafts;
mod pin_send_lock;
mod scheduled_send_dispatch_fence;
mod scheduled_send_lock;

#[path = "tests/mcp_thread_reply_reveal.rs"]
mod mcp_thread_reply_reveal;

#[path = "tests/secure_backup_gate_fixture.rs"]
mod secure_backup_gate_fixture;

#[tokio::test]
async fn stale_gif_key_hydration_cannot_overwrite_newer_key_state() {
    let data_dir = tempfile::tempdir().expect("runtime data directory");
    let mut state = ready_session_with_gate(true);
    state.gif_picker.api_key_configured = true;
    state.gif_picker.key_mutation = koushi_state::GifPickerKeyMutation::Idle;
    let (
        mut actor,
        _command_tx,
        _action_tx,
        _account_rx,
        _event_rx,
        _snapshot_rx,
        _navigation_projection_rx,
        _event_navigation_prepared_tx,
        _focused_projection_tx,
    ) = app_actor_event_navigation_fixture(data_dir.path(), state);
    actor.gif_picker_key_epoch = 2;

    // An outcome from an older hydration read must be dropped.
    let stale_changed = actor
        .handle_gif_picker_async_outcome(
            crate::runtime::gif_picker::GifPickerAsyncOutcome::ApiKeyHydrated {
                configured: false,
                epoch: 1,
            },
        )
        .await;
    assert!(!stale_changed);
    assert!(actor.state.gif_picker.api_key_configured);
    assert_eq!(
        actor.state.gif_picker.key_mutation,
        koushi_state::GifPickerKeyMutation::Idle
    );

    // The current hydration still applies.
    let fresh_changed = actor
        .handle_gif_picker_async_outcome(
            crate::runtime::gif_picker::GifPickerAsyncOutcome::ApiKeyHydrated {
                configured: false,
                epoch: 2,
            },
        )
        .await;
    assert!(fresh_changed);
    assert!(!actor.state.gif_picker.api_key_configured);
}
