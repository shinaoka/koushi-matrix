//! #2829: pinning must reach the homeserver even when the SDK's cached room
//! state is stale, and other clients must see the same pinned list.
//!
//!   node scripts/sandbox.mjs serve --root=ROOT
//!   KOUSHI_GPUI_SANDBOX=ROOT cargo test -p koushi-gpui-bridge --test pin -- --include-ignored

mod common;

use common::{Client, TempDir, fresh_viewer};
use koushi_gpui_bridge::{
    protocol::{
        CoreCommand, DirectMessageMissingPolicy, RoomCommand, TimelineCommand, TimelineItemId,
        TimelineKey,
    },
    state::{AppState, RoomListReadiness, SessionState},
};

fn event_id(client: &Client, key: &TimelineKey, body: &str) -> String {
    match &client.by_body(key, body).expect("message row").id {
        TimelineItemId::Event { event_id } => event_id.clone(),
        other => panic!("expected an event row, got {other:?}"),
    }
}

fn pinned_ids(state: &AppState, room_id: &str) -> Vec<String> {
    state
        .room_interactions
        .get(room_id)
        .map(|interactions| {
            interactions
                .pinned_events
                .iter()
                .map(|event| event.event_id.clone())
                .collect()
        })
        .unwrap_or_default()
}

fn pin(client: &Client, room_id: &str, event_id: &str) {
    client.bridge.send(|request_id| {
        CoreCommand::Room(RoomCommand::PinEvent {
            request_id,
            room_id: room_id.to_owned(),
            event_id: event_id.to_owned(),
        })
    });
}

fn unpin(client: &Client, room_id: &str, event_id: &str) {
    client.bridge.send(|request_id| {
        CoreCommand::Room(RoomCommand::UnpinEvent {
            request_id,
            room_id: room_id.to_owned(),
            event_id: event_id.to_owned(),
        })
    });
}

fn user_id(state: &AppState) -> String {
    match &state.session {
        SessionState::Ready(info) => info.user_id.clone(),
        _ => panic!("not signed in"),
    }
}

#[test]
#[ignore = "needs scripts/sandbox.mjs"]
fn pin_uses_server_state_and_other_clients_see_it() {
    let dir_a = TempDir::new("pin-a");
    let dir_b = TempDir::new("pin-b");
    let mut a = Client::start(&dir_a.0);
    let mut b = Client::start(&dir_b.0);
    let _ = a.sign_in_new(&fresh_viewer("pin-a"));
    let _ = b.sign_in_new(&fresh_viewer("pin-b"));
    let authoritative = |state: &AppState| {
        matches!(
            state.room_list.readiness,
            RoomListReadiness::Ready { generation, .. } if generation > 0
        )
    };
    let state_a = a.until("A room list authoritative", |_, state| authoritative(state));
    let state_b = b.until("B room list authoritative", |_, state| authoritative(state));
    let user_a = user_id(&state_a);
    let user_b = user_id(&state_b);

    // A private room created by A so both clients can write room state: the
    // creator is an administrator, and A gives B the moderator power level.
    a.bridge.send(|request_id| {
        CoreCommand::Room(RoomCommand::StartDirectMessage {
            request_id,
            user_id: user_b.clone(),
            missing: DirectMessageMissingPolicy::Create,
        })
    });
    let mut created = None;
    let state_a = a.until("A created the room", |_, state| {
        created = state
            .rooms
            .iter()
            .find(|room| room.dm_user_ids.iter().any(|id| id == &user_b))
            .map(|room| room.room_id.clone());
        created.is_some()
    });
    let room_id = created.expect("the new room id");
    b.until("B invited to the room", |_, state| {
        state.invites.iter().any(|invite| invite.room_id == room_id)
    });
    b.bridge.send(|request_id| {
        CoreCommand::Room(RoomCommand::AcceptInvite {
            request_id,
            room_id: room_id.clone(),
        })
    });
    let state_b = b.until("B joined the room", |_, state| {
        state.rooms.iter().any(|room| room.room_id == room_id)
    });
    let key_a = a.open_id(&state_a, &room_id);
    let key_b = b.open_id(&state_b, &room_id);
    a.until("A opened the room", |client, _| {
        client.views[&key_a].model.loaded
    });
    b.until("B opened the room", |client, _| {
        client.views[&key_b].model.loaded
    });

    let initial = pinned_ids(&state_b, &room_id);
    let target_body = format!("pin target from {user_a}");
    let existing_body = format!("already pinned from {user_a}");
    b.say(&key_b, &target_body);
    b.until("B sent the target", |client, _| {
        client.sent(&key_b, &target_body).is_some()
    });
    b.say(&key_b, &existing_body);
    b.until("B sent the existing pin", |client, _| {
        client.sent(&key_b, &existing_body).is_some()
    });
    let target_id = event_id(&b, &key_b, &target_body);
    let existing_id = event_id(&b, &key_b, &existing_body);
    a.until("A received the target", |client, _| {
        client.has(&key_a, &target_body)
    });
    a.until("A received the existing pin", |client, _| {
        client.has(&key_a, &existing_body)
    });

    // A pins the existing message first, then the target; A's sync caches both
    // in its room state.
    pin(&a, &room_id, &existing_id);
    a.until("existing pin on A", |_, state| {
        pinned_ids(state, &room_id).contains(&existing_id)
    });
    pin(&a, &room_id, &target_id);
    a.until("target pin on A", |_, state| {
        pinned_ids(state, &room_id).contains(&target_id)
    });
    // A later message from B proves A's sync processed a response after both
    // pin writes, so the SDK's cached pinned list has the target.
    let marker = format!("sync marker from {user_b}");
    b.say(&key_b, &marker);
    a.until("A synced past the pins", |client, _| {
        client.has(&key_a, &marker)
    });

    // Leave the room's timeline subscription so its state stops arriving over
    // sync, then unpin the target. The SDK cache still says the target is
    // pinned while the server no longer has it, and the refresh after the
    // unpin shows the UI list without it.
    a.bridge.send(|request_id| {
        CoreCommand::Timeline(TimelineCommand::Unsubscribe {
            request_id,
            key: key_a.clone(),
        })
    });
    std::thread::sleep(std::time::Duration::from_secs(2));
    unpin(&a, &room_id, &target_id);
    a.until("target unpinned on A", |_, state| {
        !pinned_ids(state, &room_id).contains(&target_id)
    });
    b.until("target unpinned on B", |_, state| {
        !pinned_ids(state, &room_id).contains(&target_id)
    });

    // Re-entering the room refreshes A's pinned list from the server, so the UI
    // offers Pin for the target again while the SDK cache is still stale.
    let other = Client::room_id(&state_a, "Long history");
    a.bridge.select_room(other.clone());
    a.until("A selected another room", |_, state| {
        state.navigation.active_room_id.as_deref() == Some(other.as_str())
    });
    a.bridge.select_room(room_id.clone());
    a.until("A re-entered the room", |_, state| {
        state.navigation.active_room_id.as_deref() == Some(room_id.as_str())
            && !pinned_ids(state, &room_id).contains(&target_id)
    });

    pin(&a, &room_id, &target_id);
    let converged = a.try_until(
        "target pin reached the server",
        std::time::Duration::from_secs(20),
        |_, state| pinned_ids(state, &room_id).contains(&target_id),
    );
    assert!(
        converged.is_some(),
        "pinning from a client with stale cached state must write the server state; \
         A pinned list is {:?}",
        pinned_ids(&a.bridge.snapshot(), &room_id)
    );
    let state_a = a.bridge.snapshot();
    let a_pins = pinned_ids(&state_a, &room_id);
    assert_eq!(a_pins.iter().filter(|id| *id == &target_id).count(), 1);
    assert!(a_pins.contains(&existing_id), "existing pin must survive");
    for id in &initial {
        assert!(a_pins.contains(id), "pre-existing pin {id} must survive");
    }

    // The second client independently observes the same room state.
    let state_b = b.until("target pin on B", |_, state| {
        pinned_ids(state, &room_id).contains(&target_id)
    });
    let b_pins = pinned_ids(&state_b, &room_id);
    assert_eq!(b_pins.iter().filter(|id| *id == &target_id).count(), 1);
    assert!(
        b_pins.contains(&existing_id),
        "existing pin must survive on B"
    );
    for id in &initial {
        assert!(
            b_pins.contains(id),
            "pre-existing pin {id} must survive on B"
        );
    }

    // After A re-enters the room, its count and list match B.
    a.bridge.select_room(other);
    a.until("A left the room again", |_, state| {
        state.navigation.active_room_id != Some(room_id.clone())
    });
    a.bridge.select_room(room_id.clone());
    let state_a = a.until("A re-entered after pin", |_, state| {
        state.navigation.active_room_id.as_deref() == Some(room_id.as_str())
            && pinned_ids(state, &room_id).len() == b_pins.len()
    });
    let mut expected = b_pins.clone();
    let mut actual = pinned_ids(&state_a, &room_id);
    expected.sort();
    actual.sort();
    assert_eq!(actual, expected);

    a.bridge.shutdown();
    b.bridge.shutdown();
}
