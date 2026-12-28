//! The update dialog: what it offers in each state, and when it opens itself.

extern crate gpui_kit as gpui;

use futures::channel::mpsc::{UnboundedSender, unbounded};
#[cfg(not(target_os = "windows"))]
use gpui_kit::base::test_support::texts;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AppContext as _, TestAppContext, VisualTestContext, component::Root};
use koushi_gpui_bridge::{
    accounts::{Accounts, Credentials},
    updates::{
        DesktopUpdateFailureStage as Stage, DesktopUpdateState as State, UpdateMsg, Updates,
    },
};
use koushi_gpui_client::{accounts::AccountTabs, shell::Shell, updates::UpdateCenter};
#[cfg(not(target_os = "windows"))]
use koushi_gpui_client::{
    i18n::{t, tf},
    settings::HELP_REPOSITORY_URL,
};

const ACTIONS: [&str; 5] = [
    "update-check",
    "update-download",
    "update-release-page",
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

fn setup<'a>(
    cx: &'a mut TestAppContext,
    tag: &str,
) -> (UnboundedSender<UpdateMsg>, &'a mut VisualTestContext) {
    cx.update(gpui_kit::init);
    // Core wakes tasks from threads of its own.
    cx.executor().allow_parking();
    let dir =
        std::env::temp_dir().join(format!("koushi-gpui-updates-{tag}-{}", std::process::id()));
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
    (states, cx)
}

#[gpui::test]
fn a_new_version_is_offered_once_and_each_state_has_its_action(cx: &mut TestAppContext) {
    let (states, cx) = setup(cx, "actions");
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

#[cfg(not(target_os = "windows"))]
const TEST_PUBLIC_KEY: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IDE1Q0FGRDU2MTI5ODFENDUKUldSRkhaZ1NWdjNLRlRydzI2VGhma0pldHFwZllUbEd6L1o3Wm5pbVFnUDNtWmc2OVNCWGtiRG0=";
#[cfg(not(target_os = "windows"))]
const TEST_SIGNATURE: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IHNpZ25hdHVyZSBmcm9tIHRhdXJpIHNlY3JldCBrZXkKUlVSRkhaZ1NWdjNLRlZ0MDM2bFUzaEFxT0U5MWNMVUpZZnRtZ0VKOFBXTGwvMDg2aGRFRWZXR094cHNPTGZUeW9nTUFrTlNpbHQzYW9mMHRaWFZJb29lWWtMUDFURUxuRFFZPQp0cnVzdGVkIGNvbW1lbnQ6IHRpbWVzdGFtcDoxNzk4NDU4MTMxCWZpbGU6dGVzdC5iaW4JdmVyc2lvbjoyLjAuMApGTWFxVWVaS3psR1VSd29QUjNsd29jclFPT2tEU1BsNlUrL2xoSDVjMFVRTzRUNnhYVG9EVUI1WlJUQnQwQXBnc1UrcWRTRDVGZzlGdjdTNHZGUVFEUT09Cg==";

#[cfg(not(target_os = "windows"))]
#[gpui::test]
fn notification_only_update_shows_manual_text_and_opens_release_page(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    cx.executor().allow_parking();
    let dir =
        std::env::temp_dir().join(format!("koushi-gpui-updates-manual-{}", std::process::id()));
    let (accounts, events) = Accounts::start(dir, Credentials::Files).unwrap();
    let manifest = serde_json::json!({
        "version": "2.0.0",
        "pub_date": "2026-01-01T00:00:00Z",
        "platforms": {
            "darwin-aarch64": {
                "signature": TEST_SIGNATURE,
                "url": "https://github.com/shinaoka/koushi-matrix/releases/download/v2.0.0/Koushi-macos-arm64.app.tar.gz",
            },
            "linux-x86_64": {
                "signature": TEST_SIGNATURE,
                "url": "https://github.com/shinaoka/koushi-matrix/releases/download/v2.0.0/Koushi-linux-x64.AppImage",
            },
            "windows-x86_64": {
                "signature": TEST_SIGNATURE,
                "url": "https://github.com/shinaoka/koushi-matrix/releases/download/v2.0.0/Koushi-windows-x64-unsigned.exe",
            },
        },
    });
    let (updates, messages) = Updates::start_with_manifests(
        &accounts,
        Some(TEST_PUBLIC_KEY),
        "1.0.0",
        vec![serde_json::to_vec(&manifest).unwrap()],
    );
    assert!(
        !matches!(updates.state(), State::Unsupported { .. }),
        "a build with a key must check for notification-only updates when it cannot replace itself"
    );
    accounts.restore();
    let tabs = cx.new(|cx| AccountTabs::new(accounts, events, cx));
    let start = std::time::Instant::now();
    while tabs.read_with(cx, |tabs, _| tabs.to_show().is_none()) {
        assert!(start.elapsed().as_secs() < 10, "no sign-in tab");
        std::thread::sleep(std::time::Duration::from_millis(5));
        cx.run_until_parked();
    }

    let center = cx.update(|cx| UpdateCenter::start(updates, messages, cx));
    let (_, cx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| Shell::new(tabs, None, window, cx));
        Root::new(view, window, cx)
    });

    let inspect = |cx: &mut VisualTestContext| -> (Vec<&'static str>, Vec<String>) {
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.update(|window, _| {
            let buttons = ACTIONS
                .into_iter()
                .filter(|id| window.try_find(*id).is_some())
                .collect();
            let lines = texts(window)
                .iter()
                .map(|line| line.text().to_string())
                .collect();
            (buttons, lines)
        })
    };

    let start = std::time::Instant::now();
    let (buttons, lines) = loop {
        cx.run_until_parked();
        let (buttons, lines) = inspect(cx);
        if !buttons.is_empty() {
            break (buttons, lines);
        }
        assert!(
            start.elapsed().as_secs() < 10,
            "notification-only update dialog never opened"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    };

    let tag_url = format!("{HELP_REPOSITORY_URL}/releases/tag/v2.0.0");
    assert_eq!(buttons, ["update-release-page", "update-ignore"]);
    let manual_text = tf("settings.updateAvailableManual", &[("version", "2.0.0")]);
    let auto_text = tf("settings.updateAvailable", &[("version", "2.0.0")]);
    assert!(
        lines.iter().any(|line| line == manual_text.as_ref()),
        "{lines:?}"
    );
    assert!(
        !lines.iter().any(|line| line == auto_text.as_ref()),
        "{lines:?}"
    );
    assert_eq!(
        cx.update(|window, _| {
            window
                .find("update-release-page")
                .label()
                .map(str::to_owned)
        }),
        Some(t("settings.updateReleasePage").to_string())
    );

    cx.update(|window, cx| window.click("update-release-page", cx));
    cx.run_until_parked();
    assert_eq!(cx.opened_url().as_deref(), Some(tag_url.as_str()));

    cx.update(|window, cx| window.click("update-ignore", cx));
    cx.run_until_parked();
    let (buttons, _) = inspect(cx);
    assert_eq!(buttons, ["update-release-page"]);

    cx.update(|window, cx| window.click("update-release-page", cx));
    cx.run_until_parked();
    assert_eq!(cx.opened_url().as_deref(), Some(tag_url.as_str()));

    center.read_with(cx, |center, _| center.stop());
}
