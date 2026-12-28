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
