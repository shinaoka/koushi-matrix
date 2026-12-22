//! The update dialog: what it offers in each state, and when it opens itself.

extern crate gpui_kit as gpui;

use futures::channel::mpsc::unbounded;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AppContext as _, TestAppContext, component::Root};
use koushi_gpui_bridge::{
    accounts::{Accounts, Credentials},
    updates::{
        DesktopUpdateFailureStage as Stage, DesktopUpdateState as State, UpdateMsg, Updates,
    },
};
use koushi_gpui_client::{accounts::AccountTabs, shell::Shell, updates::UpdateCenter};

const ACTIONS: [&str; 4] = [
    "update-check",
    "update-download",
    "update-ignore",
    "update-restart",
];

fn available(ignored: bool) -> State {
    State::Available {
        version: "2.0.0".into(),
        generation: 1,
        notification_only: false,
        release_url: None,
        ignored,
        check_failed: false,
    }
}

#[gpui::test]
fn a_new_version_is_offered_once_and_each_state_has_its_action(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    // Core wakes tasks from threads of its own.
    cx.executor().allow_parking();
    let dir = std::env::temp_dir().join(format!("koushi-gpui-updates-{}", std::process::id()));
    let (accounts, events) = Accounts::start(dir, Credentials::Files).unwrap();
    let (updates, _) = Updates::start(&accounts, None, "1.0.0");
    assert!(
        matches!(updates.state(), State::Unsupported { .. }),
        "a build without a key never asks for updates"
    );
    let (states, messages) = unbounded();
    cx.update(|cx| UpdateCenter::start(updates, messages, cx));
    accounts.restore();
    let tabs = cx.new(|cx| AccountTabs::new(accounts, events, cx));
    let start = std::time::Instant::now();
    while tabs.read_with(cx, |tabs, _| tabs.to_show().is_none()) {
        assert!(start.elapsed().as_secs() < 10, "no sign-in tab");
        std::thread::sleep(std::time::Duration::from_millis(5));
        cx.run_until_parked();
    }
    let (_, cx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| Shell::new(tabs, None, window, cx));
        Root::new(view, window, cx)
    });
    let mut shown = |state: State| -> Vec<&'static str> {
        states.unbounded_send(UpdateMsg::State(state)).unwrap();
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.update(|window, _| {
            let shown = |id: &&'static str| window.try_find(*id).is_some();
            ACTIONS.into_iter().filter(shown).collect()
        })
    };
    let version = || "2.0.0".to_owned();

    assert!(shown(State::Checking).is_empty(), "a check shows nothing");
    assert!(shown(available(true)).is_empty(), "the user said no to it");
    assert!(shown(State::Checking).is_empty());
    assert_eq!(
        shown(available(false)),
        ["update-download", "update-ignore"]
    );
    assert_eq!(shown(available(true)), ["update-download"]);
    assert!(shown(State::Downloading { version: version() }).is_empty());
    assert_eq!(
        shown(State::Ready { version: version() }),
        ["update-restart"]
    );
    assert!(shown(State::Installing { version: version() }).is_empty());
    let stage = Stage::Install;
    assert_eq!(shown(State::Failed { stage }), ["update-check"]);
}
