//! #2829: pinning must reach the homeserver even when the SDK's cached room
//! state is stale, and other clients must see the same pinned list.
//!
//!   node scripts/sandbox.mjs serve --root=ROOT
//!   KOUSHI_GPUI_SANDBOX=ROOT cargo test -p koushi-gpui-bridge --test pin -- --include-ignored

mod common;

use common::{Client, TempDir, fresh_viewer};
use koushi_gpui_bridge::{
    protocol::{CoreCommand, RoomCommand, SyncCommand, TimelineItemId, TimelineKey},
    state::{AppState, SyncState},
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

#[test]
#[ignore = "needs scripts/sandbox.mjs"]
fn pin_uses_server_state_and_other_clients_see_it() {
    let dir_a = TempDir::new("pin-a");
    let dir_b = TempDir::new("pin-b");
    let mut a = Client::start(&dir_a.0);
    let mut b = Client::start(&dir_b.0);
    let (state_a, _) = a.sign_in_new(&fresh_viewer("pin-a"));
    let (state_b, _) = b.sign_in_new(&fresh_viewer("pin-b"));
    let room_a = Client::room_id(&state_a, "General");
    let room_b = Client::room_id(&state_b, "General");
    let key_a = a.open(&state_a, "General");
    let key_b = b.open(&state_b, "General");
    a.until("A opened General", |client, _| client.views[&key_a].model.loaded);
    b.until("B opened General", |client, _| client.views[&key_b].model.loaded);
    let initial = pinned_ids(&state_b, &room_b);

    let who = match &state_b.session {
        koushi_gpui_bridge::state::SessionState::Ready(info) => info.user_id.clone(),
        _ => panic!("B is not signed in"),
    };
    let target_body = format!("pin target from {who}");
    let existing_body = format!("already pinned from {who}");
    b.say(&key_b, &target_body);
    b.until("B sent the target", |client, _| {
        client.sent(&key_b, &target_body).is_some()
    });
    b.say(&key_b, &existing_body);
    let state_b = b.until("B sent the existing pin", |client, _| {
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

    // B pins the existing message first, then the target; A's sync caches both
    // in its room state.
    pin(&b, &room_b, &existing_id);
    b.until("existing pin on B", |_, state| {
        pinned_ids(state, &room_b).contains(&existing_id)
    });
    a.until("existing pin on A", |_, state| {
        pinned_ids(state, &room_a).contains(&existing_id)
    });
    pin(&b, &room_b, &target_id);
    b.until("target pin on B", |_, state| {
        pinned_ids(state, &room_b).contains(&target_id)
    });
    a.until("target pin on A", |_, state| {
        pinned_ids(state, &room_a).contains(&target_id)
    });

    // Stop A's sync, then have B unpin the target. A's room state cache still
    // says the target is pinned while the server no longer has it.
    a.bridge.send(|request_id| {
        CoreCommand::Sync(SyncCommand::Stop { request_id })
    });
    a.until("A sync stopped", |_, state| {
        matches!(state.sync, SyncState::Stopped)
    });
    unpin(&b, &room_b, &target_id);
    b.until("target unpinned on B", |_, state| {
        !pinned_ids(state, &room_b).contains(&target_id)
    });

    // Re-entering the room refreshes A's pinned list from the server, so the UI
    // offers Pin for the target again while the SDK cache is still stale.
    let other = Client::room_id(&state_a, "Long history");
    a.bridge.select_room(other);
    a.until("A selected another room", |_, state| {
        state.navigation.active_room_id.as_deref() == Some(
            state_a
                .rooms
                .iter()
                .find(|room| room.display_label == "Long history")
                .map(|room| room.room_id.as_str())
                .expect("Long history room"),
        )
    });
    a.bridge.select_room(room_a.clone());
    a.until("A re-entered General", |_, state| {
        state.navigation.active_room_id.as_deref() == Some(room_a.as_str())
            && !pinned_ids(state, &room_a).contains(&target_id)
    });

    pin(&a, &room_a, &target_id);
    let converged = a.try_until("target pin reached the server", std::time::Duration::from_secs(20), |_, state| {
        pinned_ids(state, &room_a).contains(&target_id)
    });
    assert!(
        converged.is_some(),
        "pinning from a client with stale cached state must write the server state; \
         A pinned list is {:?}",
        pinned_ids(&a.bridge.snapshot(), &room_a)
    );
    let state_a = a.bridge.snapshot();
    let a_pins = pinned_ids(&state_a, &room_a);
    assert_eq!(a_pins.iter().filter(|id| *id == &target_id).count(), 1);
    assert!(a_pins.contains(&existing_id), "existing pin must survive");
    for id in &initial {
        assert!(a_pins.contains(id), "pre-existing pin {id} must survive");
    }

    // The second client independently observes the same room state.
    let state_b = b.until("target pin on B", |_, state| {
        pinned_ids(state, &room_b).contains(&target_id)
    });
    let b_pins = pinned_ids(&state_b, &room_b);
    assert_eq!(b_pins.iter().filter(|id| *id == &target_id).count(), 1);
    assert!(b_pins.contains(&existing_id), "existing pin must survive on B");
    for id in &initial {
        assert!(b_pins.contains(id), "pre-existing pin {id} must survive on B");
    }

    // After A resumes sync and re-enters the room, its count and list match B.
    a.bridge.send(|request_id| {
        CoreCommand::Sync(SyncCommand::Start { request_id })
    });
    a.until("A sync running", |_, state| {
        matches!(state.sync, SyncState::Running)
    });
    a.bridge.select_room(other);
    a.until("A left General again", |_, state| {
        state.navigation.active_room_id != Some(room_a.clone())
    });
    a.bridge.select_room(room_a.clone());
    let state_a = a.until("A re-entered after pin", |_, state| {
        state.navigation.active_room_id.as_deref() == Some(room_a.as_str())
            && pinned_ids(state, &room_a).len() == b_pins.len()
    });
    let mut expected = b_pins.clone();
    let mut actual = pinned_ids(&state_a, &room_a);
    expected.sort();
    actual.sort();
    assert_eq!(actual, expected);

    a.bridge.shutdown();
    b.bridge.shutdown();
}
