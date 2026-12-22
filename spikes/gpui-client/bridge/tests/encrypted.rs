//! An encrypted room read on a second device that is verified with the
//! account's recovery key. Needs the sandbox; see `features.rs`.

mod common;

use common::{Client, TempDir, fresh_viewer};
use koushi_gpui_bridge::{
    protocol::{CoreCommand, CreateRoomOptions, RoomCommand},
    state::ComposerDocument,
};

#[test]
#[ignore = "needs scripts/sandbox.mjs"]
fn a_second_device_reads_an_encrypted_room_after_recovery() {
    let login = fresh_viewer("enc");
    let (first_dir, second_dir) = (TempDir::new("enc-a"), TempDir::new("enc-b"));
    let mut first = Client::start(&first_dir.0);
    let (state, recovery_key) = first.sign_in_new(&login);

    let name = "Encrypted bridge test room";
    first.bridge.send(|request_id| {
        CoreCommand::Room(RoomCommand::CreateRoom {
            request_id,
            options: CreateRoomOptions {
                name: name.to_owned(),
                topic: None,
                alias_localpart: None,
                encrypted: true,
                invited_only: true,
                visibility: Default::default(),
                parent_space: None,
                access_policy: None,
                history: None,
            },
        })
    });
    let _ = state;
    let state = first.until("encrypted room listed", |_, state| {
        state.rooms.iter().any(|room| room.display_label == name)
    });
    assert!(
        state
            .rooms
            .iter()
            .find(|room| room.display_label == name)
            .unwrap()
            .is_encrypted
    );
    let key = first.open(&state, name);
    first.until("room loaded", |client, _| client.views[&key].model.loaded);
    let (before, after) = ("Sent before the second device", "Sent after it signed in");
    first
        .bridge
        .send_message(key.clone(), ComposerDocument::from_plain_text(before), None);
    first.until("sent", |client, _| client.sent(&key, before).is_some());

    let mut second = Client::start(&second_dir.0);
    let state = second.sign_in_recovering(&login, &recovery_key);
    let second_key = second.open(&state, name);
    let found = second.try_until(
        "message decrypted on the second device",
        std::time::Duration::from_secs(40),
        |client, _| client.has(&second_key, before),
    );
    let items = second.items(&second_key);
    let undecryptable = items
        .iter()
        .filter(|i| i.unable_to_decrypt.is_some())
        .count();
    assert!(
        found.is_some(),
        "the earlier message was not readable: {} rows, {undecryptable} undecryptable",
        items.len()
    );

    // And the other direction, after both devices are in the room.
    first
        .bridge
        .send_message(key.clone(), ComposerDocument::from_plain_text(after), None);
    second.until("later message decrypted", |client, _| {
        client.has(&second_key, after)
    });
    second.bridge.shutdown();
    first.bridge.shutdown();
}
