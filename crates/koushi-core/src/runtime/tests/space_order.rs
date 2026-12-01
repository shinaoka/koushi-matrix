//! Space rail reorder through AppActor (state-machine canon, "Space rail
//! order"). All identifiers are synthetic.

use super::*;

const SPACE_A: &str = "!space-a:example.invalid";
const SPACE_B: &str = "!space-b:example.invalid";

fn space(space_id: &str) -> koushi_state::SpaceSummary {
    koushi_state::SpaceSummary {
        space_id: space_id.to_owned(),
        raw_name: None,
        display_name: space_id.to_owned(),
        avatar: None,
        join_rule: None,
        topic: None,
        child_room_ids: Vec::new(),
        parent_side_child_room_ids: Vec::new(),
        order: None,
    }
}

async fn wait_for_snapshot(
    snapshot_rx: &mut watch::Receiver<VersionedAppStateSnapshot>,
    predicate: impl Fn(&AppState) -> bool,
) {
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if predicate(&snapshot_rx.borrow_and_update().state) {
                break;
            }
            snapshot_rx.changed().await.expect("snapshot channel");
        }
    })
    .await
    .expect("expected snapshot state");
}

fn rail(state: &AppState) -> Vec<&str> {
    state
        .spaces
        .iter()
        .map(|space| space.space_id.as_str())
        .collect()
}

#[tokio::test]
async fn reorder_shows_an_echo_and_hands_the_planned_writes_to_the_account_actor() {
    let data_dir = tempfile::tempdir().expect("runtime data directory");
    let state = AppState {
        session: SessionState::Ready(SessionInfo {
            homeserver: "https://example.invalid".to_owned(),
            user_id: "@synthetic:example.invalid".to_owned(),
            device_id: "SYNTHETIC".to_owned(),
            authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
        }),
        spaces: vec![space(SPACE_A), space(SPACE_B)],
        ..AppState::default()
    };
    let (actor, command_tx, action_tx, mut account_rx, _event_rx, mut snapshot_rx, ..) =
        app_actor_event_navigation_fixture(data_dir.path(), state);
    let actor_task = tokio::spawn(actor.run());

    let request_id = RequestId {
        connection_id: RuntimeConnectionId(77),
        sequence: 1,
    };
    command_tx
        .send(CoreCommandEnvelope::Public {
            command: CoreCommand::Room(koushi_protocol::command::RoomCommand::ReorderSpaces {
                request_id,
                space_ids: vec![SPACE_B.to_owned(), SPACE_A.to_owned()],
            }),
            composer_permit: None,
            admission: None,
        })
        .await
        .expect("reorder command");

    wait_for_snapshot(&mut snapshot_rx, |state| rail(state) == [SPACE_B, SPACE_A]).await;

    // Both Spaces lacked an order: only the one moved ahead of the room-ID
    // tail needs a write.
    let writes = loop {
        match tokio::time::timeout(Duration::from_secs(5), account_rx.recv())
            .await
            .expect("account message")
            .expect("account channel")
        {
            AccountMessage::WriteSpaceOrders {
                request_id: forwarded,
                writes,
            } => {
                assert_eq!(forwarded, request_id);
                break writes;
            }
            _ => continue,
        }
    };
    assert_eq!(writes.len(), 1);
    assert_eq!(writes[0].space_id, SPACE_B);

    // The write failed: the echo ends and the synced (room-ID) order returns.
    action_tx
        .send(vec![AppAction::SpaceOrderWriteFailed {
            space_id: writes[0].space_id.clone(),
            order: writes[0].order.clone(),
        }])
        .await
        .expect("write failure");
    wait_for_snapshot(&mut snapshot_rx, |state| rail(state) == [SPACE_A, SPACE_B]).await;

    actor_task.abort();
}

#[tokio::test]
async fn the_first_live_room_list_seeds_the_old_local_order_through_the_account_actor() {
    let data_dir = tempfile::tempdir().expect("runtime data directory");
    let mut state = AppState {
        session: SessionState::Ready(SessionInfo {
            homeserver: "https://example.invalid".to_owned(),
            user_id: "@synthetic:example.invalid".to_owned(),
            device_id: "SYNTHETIC".to_owned(),
            authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
        }),
        ..AppState::default()
    };
    state.navigation.legacy_space_order = vec![SPACE_B.to_owned(), SPACE_A.to_owned()];
    state.room_list.readiness = koushi_state::RoomListReadiness::Loading {
        source: koushi_state::RoomListSource::Live,
        generation: 1,
    };
    let (actor, _command_tx, action_tx, mut account_rx, _event_rx, mut snapshot_rx, ..) =
        app_actor_event_navigation_fixture(data_dir.path(), state);
    let actor_task = tokio::spawn(actor.run());

    action_tx
        .send(vec![AppAction::RoomListSnapshotAuthoritative {
            generation: 1,
            source: koushi_state::RoomListSource::Live,
            spaces: vec![space(SPACE_A), space(SPACE_B)],
            rooms: Vec::new(),
            invites: Vec::new(),
        }])
        .await
        .expect("live room list");

    wait_for_snapshot(&mut snapshot_rx, |state| {
        rail(state) == [SPACE_B, SPACE_A] && state.navigation.legacy_space_order.is_empty()
    })
    .await;
    let writes = loop {
        match tokio::time::timeout(Duration::from_secs(5), account_rx.recv())
            .await
            .expect("account message")
            .expect("account channel")
        {
            AccountMessage::WriteSpaceOrders { writes, .. } => break writes,
            _ => continue,
        }
    };
    assert_eq!(writes.len(), 1);
    assert_eq!(writes[0].space_id, SPACE_B);

    actor_task.abort();
}
