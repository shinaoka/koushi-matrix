//! End-to-end check of the bridge against the disposable local homeserver:
//! sign in, read a long history, page back and forth, send, restart.
//!
//!   node scripts/sandbox.mjs serve --root=ROOT
//!   KOUSHI_GPUI_SANDBOX=ROOT cargo test -p koushi-gpui-bridge -- --include-ignored
//!
//! See `common` for how accounts are made.

mod common;

use std::time::{Duration, Instant};

use common::{Client, TempDir, login_for};
use koushi_gpui_bridge::{
    protocol::{PaginationDirection, PaginationState, TimelineItemId, TimelineKey},
    state::{ComposerDocument, SessionState},
};

fn first_event(client: &Client, key: &TimelineKey) -> Option<TimelineItemId> {
    client
        .items(key)
        .iter()
        .map(|item| &item.id)
        .find(|id| matches!(id, TimelineItemId::Event { .. }))
        .cloned()
}

fn last_event(client: &Client, key: &TimelineKey) -> Option<TimelineItemId> {
    client
        .items(key)
        .iter()
        .map(|item| &item.id)
        .rfind(|id| matches!(id, TimelineItemId::Event { .. }))
        .cloned()
}

#[test]
#[ignore = "needs scripts/sandbox.mjs"]
fn sign_in_read_send_and_restore() {
    let login = login_for("e2e");
    let dir = TempDir::new("e2e");

    let mut client = Client::start(&dir.0);
    let (state, _recovery_key) = client.sign_in_new(&login);
    assert!(
        state
            .invites
            .iter()
            .any(|invite| invite.display_name == "Pending invitation")
    );

    let key = client.open(&state, "Long history");
    client.until("newest history message", |client, _| {
        client.has(&key, "History message #400")
    });
    let newest = last_event(&client, &key);
    while !client.has(&key, "History message #1") {
        // The window is bounded, so an older page can push out newer rows: only
        // the first event tells that it arrived.
        let first = first_event(&client, &key);
        assert_ne!(client.views[&key].model.back, PaginationState::EndReached);
        let mut asked = None::<Instant>;
        client.until("one older page", |client, _| {
            let back = client.views[&key].model.back.clone();
            // Core can settle a page without new rows while it repairs a gap;
            // like the timeline view, ask again after a short pause.
            if back == PaginationState::Idle
                && asked.is_none_or(|at| at.elapsed() > Duration::from_millis(150))
            {
                asked = Some(Instant::now());
                client
                    .bridge
                    .paginate(key.clone(), PaginationDirection::Backward);
            }
            first_event(client, &key) != first || back == PaginationState::EndReached
        });
    }

    eprintln!(
        "rows in the window at the start of the room: {}",
        client.views[&key].rows
    );
    assert!(!client.views[&key].model.at_live_end());
    client.bridge.return_to_live(key.clone());
    // Every viewer who joined since adds a line, so the seeded messages may be
    // above the window by now.
    client.until("return to live", |client, _| {
        client.views[&key].model.at_live_end() && last_event(client, &key) == newest
    });

    let body = "Sent by the bridge test 送信テスト";
    client
        .bridge
        .send_message(key.clone(), ComposerDocument::from_plain_text(body), None);
    client.until("sent message", |client, _| {
        client.sent(&key, body).is_some()
    });

    client.bridge.shutdown();
    drop(client);
    let mut client = Client::start(&dir.0);
    client.bridge.restore_last_session();
    let state = client.until("restored rooms", |_, state| {
        matches!(state.session, SessionState::Ready(_)) && state.rooms.len() >= 4
    });
    let key = client.open(&state, "Long history");
    client.until("restored message", |client, _| client.has(&key, body));
    client.bridge.shutdown();
}
