//! Runtime room preference persistence integration tests.

use koushi_core::CoreRuntime;
use koushi_core_testkit::StateWaitWatchdog;
use koushi_protocol::command::{AppCommand, CoreCommand};
use koushi_state::{AppAction, RoomNotificationMode, RoomNotificationModeOperation, SessionState};

#[path = "../support/mod.rs"]
#[expect(
    clippy::duplicate_mod,
    reason = "suite aggregation preserves feature-local fixture scopes and registered helper tests"
)]
mod support;
use support::*;

#[tokio::test]
async fn room_url_preview_override_persists_when_runtime_restarts() {
    let data_dir = tempfile::tempdir().expect("data dir");
    let credential_dir = tempfile::tempdir().expect("credential dir");
    {
        let runtime = CoreRuntime::start_with_data_dir_and_file_credentials(
            data_dir.path().to_path_buf(),
            credential_dir.path().to_path_buf(),
        );
        let mut connection = runtime.attach();
        runtime
            .inject_actions(restore_ready_actions![AppAction::RoomListUpdated {
                spaces: vec![],
                rooms: vec![room_summary("!room:example.test")],
            },])
            .await;
        wait_for_state(&mut connection, |state| {
            matches!(state.session, SessionState::Ready(_))
                && state
                    .rooms
                    .iter()
                    .any(|room| room.room_id == "!room:example.test")
        })
        .await;

        let request_id = connection.next_request_id();
        connection
            .command(CoreCommand::App(AppCommand::SetRoomUrlPreviewOverride {
                request_id,
                room_id: "!room:example.test".to_owned(),
                enabled: false,
            }))
            .await
            .expect("submit room URL preview override");

        wait_for_state(&mut connection, |state| {
            state
                .room_preferences
                .rooms
                .get("!room:example.test")
                .is_some_and(|preference| preference.url_previews_enabled_override == Some(false))
        })
        .await;
        drop(connection);
        runtime.shutdown_checked().await.expect("ordered shutdown");
    }

    let restarted = CoreRuntime::start_with_data_dir_and_file_credentials(
        data_dir.path().to_path_buf(),
        credential_dir.path().to_path_buf(),
    );
    let mut connection = restarted.attach();
    restarted
        .inject_actions(restore_ready_actions![AppAction::RoomListUpdated {
            spaces: vec![],
            rooms: vec![room_summary("!room:example.test")],
        },])
        .await;

    let snapshot = wait_for_state_within(
        &mut connection,
        StateWaitWatchdog::restart_convergence(),
        |state| {
            state
                .link_preview_settings
                .room_overrides
                .get("!room:example.test")
                == Some(&false)
        },
    )
    .await;

    assert_eq!(
        snapshot
            .room_preferences
            .rooms
            .get("!room:example.test")
            .and_then(|preference| preference.url_previews_enabled_override),
        Some(false)
    );
}

#[tokio::test]
async fn room_notification_mode_persists_when_runtime_restarts() {
    let data_dir = tempfile::tempdir().expect("data dir");
    let credential_dir = tempfile::tempdir().expect("credential dir");
    {
        let runtime = CoreRuntime::start_with_data_dir_and_file_credentials(
            data_dir.path().to_path_buf(),
            credential_dir.path().to_path_buf(),
        );
        let mut connection = runtime.attach();
        runtime
            .inject_actions(restore_ready_actions![AppAction::RoomListUpdated {
                spaces: vec![],
                rooms: vec![room_summary("!room:example.test")],
            },])
            .await;
        wait_for_state(&mut connection, |state| {
            matches!(state.session, SessionState::Ready(_))
                && state
                    .rooms
                    .iter()
                    .any(|room| room.room_id == "!room:example.test")
        })
        .await;

        runtime
            .inject_actions(vec![
                AppAction::RoomNotificationModeSet {
                    request_id: 11,
                    room_id: "!room:example.test".to_owned(),
                    mode: RoomNotificationMode::Mute,
                },
                AppAction::RoomNotificationModeCompleted {
                    request_id: 11,
                    room_id: "!room:example.test".to_owned(),
                },
            ])
            .await;

        wait_for_state(&mut connection, |state| {
            state
                .room_preferences
                .rooms
                .get("!room:example.test")
                .is_some_and(|preference| {
                    preference.notification_mode == Some(RoomNotificationMode::Mute)
                })
        })
        .await;
        drop(connection);
        runtime.shutdown_checked().await.expect("ordered shutdown");
    }

    let restarted = CoreRuntime::start_with_data_dir_and_file_credentials(
        data_dir.path().to_path_buf(),
        credential_dir.path().to_path_buf(),
    );
    let mut connection = restarted.attach();
    restarted
        .inject_actions(restore_ready_actions![AppAction::RoomListUpdated {
            spaces: vec![],
            rooms: vec![room_summary("!room:example.test")],
        },])
        .await;

    let snapshot = wait_for_state_within(
        &mut connection,
        StateWaitWatchdog::restart_convergence(),
        |state| {
            state
                .room_notification_settings
                .get("!room:example.test")
                .is_some_and(|settings| {
                    settings.mode == RoomNotificationMode::Mute
                        && settings.operation == RoomNotificationModeOperation::Idle
                })
        },
    )
    .await;

    assert_eq!(
        snapshot
            .room_preferences
            .rooms
            .get("!room:example.test")
            .and_then(|preference| preference.notification_mode),
        Some(RoomNotificationMode::Mute)
    );
}

#[tokio::test]
async fn room_indexing_override_persists_and_resolves_after_restart() {
    let data_dir = tempfile::tempdir().expect("data dir");
    let credential_dir = tempfile::tempdir().expect("credential dir");
    {
        let runtime = CoreRuntime::start_with_data_dir_and_file_credentials(
            data_dir.path().to_path_buf(),
            credential_dir.path().to_path_buf(),
        );
        let mut connection = runtime.attach();
        runtime
            .inject_actions(restore_ready_actions![AppAction::RoomListUpdated {
                spaces: vec![],
                rooms: vec![room_summary("!quiet:example.test")],
            },])
            .await;
        wait_for_state(&mut connection, |state| {
            matches!(state.session, SessionState::Ready(_))
                && state
                    .rooms
                    .iter()
                    .any(|room| room.room_id == "!quiet:example.test")
        })
        .await;

        let request_id = connection.next_request_id();
        connection
            .command(CoreCommand::App(AppCommand::SetRoomIndexingOverride {
                request_id,
                room_id: "!quiet:example.test".to_owned(),
                preference: Some(koushi_state::LocalIndexingOverride::Disable),
            }))
            .await
            .expect("submit room indexing override");

        wait_for_state(&mut connection, |state| {
            koushi_state::disabled_indexing_rooms(state).contains("!quiet:example.test")
        })
        .await;
        drop(connection);
        runtime.shutdown_checked().await.expect("ordered shutdown");
    }

    let restarted = CoreRuntime::start_with_data_dir_and_file_credentials(
        data_dir.path().to_path_buf(),
        credential_dir.path().to_path_buf(),
    );
    let mut connection = restarted.attach();
    restarted
        .inject_actions(restore_ready_actions![AppAction::RoomListUpdated {
            spaces: vec![],
            rooms: vec![room_summary("!quiet:example.test")],
        },])
        .await;
    let snapshot = wait_for_state_within(
        &mut connection,
        StateWaitWatchdog::restart_convergence(),
        |state| koushi_state::disabled_indexing_rooms(state).contains("!quiet:example.test"),
    )
    .await;
    assert_eq!(
        snapshot
            .room_preferences
            .rooms
            .get("!quiet:example.test")
            .and_then(|preference| preference.local_indexing),
        Some(koushi_state::LocalIndexingOverride::Disable)
    );
    assert!(
        !koushi_state::effective_room_indexing_policy(&snapshot, "!quiet:example.test").enabled
    );
}

/// #2780: the choice belongs to one account. Another account on this
/// installation that is in the same room and the same Space never sees it,
/// neither while switching nor after a restart.
#[tokio::test]
async fn room_indexing_overrides_never_reach_another_account() {
    const SHARED: &str = "!shared:example.invalid";
    const OTHER: &str = "!other:example.invalid";
    const SPACE: &str = "!space:example.invalid";
    let account = |name: &str| koushi_state::SessionInfo {
        homeserver: "https://example.invalid".to_owned(),
        user_id: format!("@{name}:example.invalid"),
        device_id: format!("{name}-device"),
        authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
    };
    let sign_in = |name: &str| {
        let mut child = room_summary(SHARED);
        child.parent_space_ids = vec![SPACE.to_owned()];
        vec![
            AppAction::RestoreSessionRequested,
            AppAction::RestoreSessionSucceeded(account(name)),
            AppAction::CurrentDeviceTrustChanged(koushi_state::CurrentDeviceTrustState::Verified),
            AppAction::SecureBackupGateChanged(koushi_state::SecureBackupGateState::Ready),
            AppAction::RoomListUpdated {
                spaces: vec![koushi_state::SpaceSummary {
                    space_id: SPACE.to_owned(),
                    raw_name: None,
                    display_name: "Synthetic space".to_owned(),
                    avatar: None,
                    join_rule: None,
                    topic: None,
                    child_room_ids: vec![SHARED.to_owned()],
                    parent_side_child_room_ids: vec![SHARED.to_owned()],
                    order: None,
                }],
                rooms: vec![child, room_summary(OTHER)],
            },
        ]
    };
    let signed_in = |state: &koushi_state::AppState, name: &str| {
        matches!(&state.session, SessionState::Ready(info) if *info == account(name))
            && !state.rooms.is_empty()
    };
    let disabled = |state: &koushi_state::AppState| {
        koushi_state::disabled_indexing_rooms(state)
            .into_iter()
            .collect::<Vec<_>>()
    };

    let data_dir = tempfile::tempdir().expect("data dir");
    let credential_dir = tempfile::tempdir().expect("credential dir");
    let start = || {
        CoreRuntime::start_with_data_dir_and_file_credentials(
            data_dir.path().to_path_buf(),
            credential_dir.path().to_path_buf(),
        )
    };
    {
        let runtime = start();
        let mut connection = runtime.attach();
        // Each account makes its own choice, then both are visited again.
        for (name, target, expected) in [
            ("alice", Some(SPACE), SHARED),
            ("bob", Some(OTHER), OTHER),
            ("alice", None, SHARED),
            ("bob", None, OTHER),
        ] {
            runtime.inject_actions(sign_in(name)).await;
            let before = wait_for_state(&mut connection, |state| signed_in(state, name)).await;
            if let Some(target) = target {
                assert!(
                    disabled(&before).is_empty(),
                    "{name} starts without the other account's choice"
                );
                let request_id = connection.next_request_id();
                connection
                    .command(CoreCommand::App(AppCommand::SetRoomIndexingOverride {
                        request_id,
                        room_id: target.to_owned(),
                        preference: Some(koushi_state::LocalIndexingOverride::Disable),
                    }))
                    .await
                    .expect("submit room indexing override");
            }
            wait_for_state(&mut connection, |state| {
                signed_in(state, name) && disabled(state) == [expected]
            })
            .await;
            runtime
                .inject_actions(vec![AppAction::LogoutFinished])
                .await;
            let between = wait_for_state(&mut connection, |state| {
                matches!(state.session, SessionState::SignedOut)
            })
            .await;
            assert!(
                between.room_preferences.rooms.is_empty(),
                "no choice outlives its session in memory"
            );
        }
        drop(connection);
        runtime.shutdown_checked().await.expect("ordered shutdown");
    }

    for (name, expected) in [("bob", OTHER), ("alice", SHARED)] {
        let runtime = start();
        let mut connection = runtime.attach();
        runtime.inject_actions(sign_in(name)).await;
        let state = wait_for_state_within(
            &mut connection,
            StateWaitWatchdog::restart_convergence(),
            |state| signed_in(state, name) && !disabled(state).is_empty(),
        )
        .await;
        assert_eq!(disabled(&state), [expected]);
        assert_eq!(state.room_preferences.rooms.len(), 1);
        drop(connection);
        runtime.shutdown_checked().await.expect("ordered shutdown");
    }
}
