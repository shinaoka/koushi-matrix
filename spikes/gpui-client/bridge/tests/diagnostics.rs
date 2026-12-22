//! The diagnostics report of a real session.

mod common;

use std::{sync::mpsc, time::Duration};

use common::*;
use koushi_gpui_bridge::state::SessionState;

#[test]
#[ignore = "needs scripts/sandbox.mjs"]
fn the_report_of_a_used_session_holds_no_private_data() {
    let dir = TempDir::new("report");
    let mut client = Client::start(&dir.0);
    let (state, _) = client.sign_in_new(&fresh_viewer("report"));
    let key = client.open(&state, "General");
    client.until("room loaded", |client, _| client.views[&key].model.loaded);
    let words = "Words nobody may find in a report";
    client.say(&key, words);
    client.until("sent", |client, _| client.sent(&key, words).is_some());

    let (tx, rx) = mpsc::channel();
    client
        .bridge
        .diagnostics_report("0.0.0 test".into(), move |report| {
            let _ = tx.send(report);
        });
    let report = rx.recv_timeout(Duration::from_secs(20)).unwrap();
    assert!(report.contains("Session: ready"));
    assert!(report.contains("core.timeline_residency stage=summary"));

    let state = client.bridge.snapshot();
    let SessionState::Ready(me) = &state.session else {
        panic!("signed out");
    };
    let mut private = vec![
        words.to_owned(),
        me.user_id.clone(),
        me.device_id.clone(),
        me.homeserver.clone(),
        dir.0.display().to_string(),
        "Thread root".to_owned(),
        "Member 1".to_owned(),
    ];
    for room in &state.rooms {
        private.push(room.room_id.clone());
        // Short names such as "Rows" are ordinary words of the log.
        if room.display_label.contains(' ') {
            private.push(room.display_label.clone());
        }
    }
    for value in private {
        assert!(!report.contains(&value), "the report holds private data");
    }
    // Whatever looks like a Matrix identifier.
    for line in report.lines() {
        assert!(
            !line
                .split([' ', '='])
                .any(|word| word.starts_with(['!', '@', '$', '#']) && word.contains(':')),
            "an identifier in the report"
        );
    }
    client.bridge.shutdown();
}
