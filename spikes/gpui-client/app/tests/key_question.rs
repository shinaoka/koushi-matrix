//! The question where the recovery key is: when it shows, and how it goes away.

extern crate gpui_kit as gpui;

use std::sync::Arc;

use futures::channel::mpsc::unbounded;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AppContext as _, TestAppContext, component::Root};
use koushi_gpui_bridge::{
    Bridge, BridgeMsg,
    state::{
        AppState, SecureBackupGateState, SessionAuthenticationMethod, SessionInfo, SessionState,
    },
};
use koushi_gpui_client::{key_question::KeyQuestion, store::Store};

#[gpui::test]
fn it_waits_for_a_working_key_and_can_be_put_off(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    // Core wakes tasks from threads of its own.
    cx.executor().allow_parking();
    let dir = std::env::temp_dir().join(format!("koushi-gpui-question-{}", std::process::id()));
    let (bridge, rx) = Bridge::start(dir).unwrap();
    drop(rx);
    let (states, msgs) = unbounded();
    let store = cx.new(|cx| Store::new(bridge, msgs, cx));
    let (_, cx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| KeyQuestion::new(store, cx));
        Root::new(view, window, cx)
    });
    let mut asked = |state: &AppState| {
        let message = BridgeMsg::State(Arc::new(state.clone()));
        states.unbounded_send(message).unwrap();
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let shown = cx.update(|window, _| window.try_find("key-question").is_some());
        if shown {
            cx.update(|window, cx| window.click("key-question-later", cx));
        }
        shown
    };

    let mut state = AppState {
        session: SessionState::Ready(SessionInfo {
            homeserver: "https://example.invalid".into(),
            user_id: "@member:example.invalid".into(),
            device_id: "DEVICE".into(),
            authentication_method: SessionAuthenticationMethod::Unknown,
        }),
        ..AppState::default()
    };
    state.e2ee_trust.key_management.recovery_key_question = Some(1);
    state.secure_backup_gate = SecureBackupGateState::SetupRequired;
    assert!(!asked(&state), "there is no key to look for yet");
    state.secure_backup_gate = SecureBackupGateState::Ready;
    assert!(asked(&state));
    assert!(!asked(&state), "put off until the next start");
    state.e2ee_trust.key_management.recovery_key_question = Some(2);
    assert!(asked(&state), "the next question is a new one");
}
