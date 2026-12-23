use std::sync::Arc;

use futures::{channel::mpsc, stream};
use gpui_kit::{
    AppContext as _, Entity, TestAppContext, VisualTestContext,
    base::test_support::texts,
    component::{Root, WindowExt as _},
    test::TestWindowExt as _,
};
use koushi_gpui_bridge::{
    Bridge, BridgeMsg,
    accounts::{AccountTabId, Accounts, Credentials},
    state::{AppState, SessionInfo, SessionState},
};

use super::Shell;
use crate::{
    accounts::AccountTabs,
    i18n::t,
    notification_permission::{CONSEQUENCES, Permission, Status},
    settings::{Page, SettingsDialog},
    store::Store,
};

const LATER: &str = "notification-notice-later";
const NEVER: &str = "notification-notice-never";
const SWITCHES: [&str; 3] = ["notify-desktop", "notify-sound", "notify-badge"];

struct Case {
    tabs: Entity<AccountTabs>,
    store: Entity<Store>,
    snapshots: mpsc::UnboundedSender<BridgeMsg>,
}

impl Case {
    fn open<'a>(cx: &'a mut TestAppContext, tag: &str) -> (Self, &'a mut VisualTestContext) {
        cx.update(gpui_kit::init);
        cx.executor().allow_parking();
        let dir = std::env::temp_dir().join(format!("koushi-notice-{tag}-{}", std::process::id()));
        let (accounts, _) = Accounts::start(dir.join("accounts"), Credentials::Files).unwrap();
        let tabs = cx.new(|cx| AccountTabs::new(accounts, stream::empty(), cx));
        let (bridge, _) = Bridge::start(dir.join("store")).unwrap();
        let (snapshots, rx) = mpsc::unbounded();
        let store = cx.new(|cx| Store::new(bridge, rx, cx));
        let (_, cx) = cx.add_window_view(|window, cx| {
            let view = cx.new(|cx| {
                let mut shell = Shell::new(tabs.clone(), None, window, cx);
                shell.mount(
                    AccountTabId::from_string("test".into()),
                    store.clone(),
                    None,
                    window,
                    cx,
                );
                shell
            });
            Root::new(view, window, cx)
        });
        (
            Self {
                tabs,
                store,
                snapshots,
            },
            cx,
        )
    }

    fn snapshot(
        &self,
        signed_in: bool,
        [banner, sound, badge]: [bool; 3],
        cx: &mut VisualTestContext,
    ) {
        let mut state = AppState::default();
        if signed_in {
            state.session = SessionState::Ready(SessionInfo {
                homeserver: "http://127.0.0.1:1".into(),
                user_id: "@me:example.invalid".into(),
                device_id: "DEVICE".into(),
                authentication_method: Default::default(),
            });
        }
        let n = &mut state.settings.values.notifications;
        n.desktop_notifications = banner;
        n.sound = sound;
        n.badges = badge;
        self.snapshots
            .unbounded_send(BridgeMsg::State(Arc::new(state)))
            .unwrap();
        draw(cx);
    }

    fn permission(&self, status: Status, items: [Option<bool>; 3], cx: &mut VisualTestContext) {
        self.tabs.update(cx, |tabs, cx| {
            tabs.observe_permission(Permission { status, items }, cx)
        });
        draw(cx);
    }
}

fn draw(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    cx.update(|window, cx| window.draw(cx).clear(cx));
}

fn notice(cx: &mut VisualTestContext, expected: [bool; 3]) {
    cx.update(|window, _| {
        for id in ["notification-notice-settings", LATER, NEVER] {
            assert_eq!(
                window.try_find(id).is_some(),
                expected.contains(&true),
                "{id}"
            );
        }
        let painted = texts(window);
        for (key, shown) in CONSEQUENCES.into_iter().zip(expected) {
            assert_eq!(
                painted
                    .iter()
                    .any(|line| line.visible() && line.text() == t(key).as_ref()),
                shown,
                "{key}"
            );
        }
    });
}

#[gpui::test]
fn the_main_notice_tracks_the_signed_in_accounts_switches_and_live_permission(
    cx: &mut TestAppContext,
) {
    let (case, cx) = Case::open(cx, "live");
    case.snapshot(false, [true; 3], cx);
    case.permission(Status::Denied, [None; 3], cx);
    notice(cx, [false; 3]);
    case.snapshot(true, [true; 3], cx);
    notice(cx, [true; 3]);

    let focus = cx.update(|window, cx| {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        focus
    });
    for status in [Status::Unknown, Status::Undecided] {
        case.permission(status, [None; 3], cx);
        notice(cx, [false; 3]);
    }
    case.permission(Status::Allowed, [Some(true), Some(false), None], cx);
    notice(cx, [false, true, false]);
    case.permission(Status::Allowed, [Some(true); 3], cx);
    notice(cx, [false; 3]);
    case.permission(Status::Allowed, [Some(true), Some(false), None], cx);
    notice(cx, [false, true, false]);
    cx.update(|window, _| assert!(focus.is_focused(window)));

    cx.update(|window, cx| {
        SettingsDialog::open_page(case.store.clone(), Page::Notifications, window, cx)
    });
    draw(cx);
    case.permission(Status::Allowed, [Some(true), Some(false), None], cx);
    cx.update(|window, cx| {
        assert_eq!(window.find("notify-sound").checked(), Some(true));
        window.click("notify-sound", cx);
    });
    // The next Core snapshot confirms the in-app switch change.
    case.snapshot(true, [true, false, true], cx);
    cx.update(|window, cx| {
        assert_eq!(window.find("notify-sound").checked(), Some(false));
        window.close_all_dialogs(cx);
    });
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(1));
    draw(cx);
    notice(cx, [false; 3]);
}

#[gpui::test]
fn not_now_hides_the_notice_for_this_run_even_after_a_grant_and_loss(cx: &mut TestAppContext) {
    let (case, cx) = Case::open(cx, "later");
    case.snapshot(true, [true; 3], cx);
    case.permission(Status::Denied, [None; 3], cx);
    notice(cx, [true; 3]);
    cx.update(|window, cx| window.click(LATER, cx));
    draw(cx);
    notice(cx, [false; 3]);
    case.permission(Status::Allowed, [Some(true); 3], cx);
    case.permission(Status::Denied, [None; 3], cx);
    notice(cx, [false; 3]);
}

#[gpui::test]
fn dont_remind_me_hides_only_shown_items_until_they_are_granted(cx: &mut TestAppContext) {
    let (case, cx) = Case::open(cx, "never");
    case.snapshot(true, [true, false, false], cx);
    case.permission(Status::Denied, [None; 3], cx);
    notice(cx, [true, false, false]);
    cx.update(|window, cx| window.click(NEVER, cx));
    draw(cx);
    notice(cx, [false; 3]);
    case.snapshot(true, [true; 3], cx);
    notice(cx, [false, true, true]);
    case.permission(Status::Unknown, [None; 3], cx);
    case.permission(Status::Denied, [None; 3], cx);
    notice(cx, [false, true, true]);
    case.permission(Status::Allowed, [Some(true); 3], cx);
    notice(cx, [false; 3]);
    case.permission(Status::Denied, [None; 3], cx);
    notice(cx, [true; 3]);
}

#[gpui::test]
fn a_missing_system_permission_is_said_where_the_switches_are(cx: &mut TestAppContext) {
    let (case, cx) = Case::open(cx, "settings");
    // Settings explains OS blocks even with the local switches off. This also
    // keeps the same consequence text out of the Shell behind the dialog.
    case.snapshot(false, [false; 3], cx);
    cx.update(|window, cx| {
        SettingsDialog::open_page(case.store.clone(), Page::Notifications, window, cx)
    });
    draw(cx);
    for (status, items, action) in [
        (Status::Unknown, [None; 3], None),
        (
            Status::Undecided,
            [None; 3],
            Some("settings.notificationOsPermissionAllow"),
        ),
        (
            Status::Denied,
            [None; 3],
            Some("settings.notificationOsPermissionOpenSettings"),
        ),
        (Status::Allowed, [Some(true); 3], None),
    ] {
        case.permission(status, items, cx);
        cx.update(|window, _| {
            let button = window.try_find("notify-permission");
            assert_eq!(
                button.as_ref().and_then(|button| button.label()),
                action.map(t).as_deref()
            );
        });
    }
    for blocked in 0..3 {
        let items = std::array::from_fn(|i| Some(i != blocked));
        case.permission(Status::Allowed, items, cx);
        cx.update(|window, _| {
            let button = window.find("notify-permission");
            assert_eq!(
                button.label(),
                Some(t("settings.notificationOsPermissionOpenSettings").as_ref())
            );
            let painted = texts(window);
            let switches = SWITCHES.map(|id| window.find(id).bounds().center().y);
            for (index, key) in CONSEQUENCES.into_iter().enumerate() {
                let line = painted
                    .iter()
                    .find(|line| line.visible() && line.text() == t(key).as_ref());
                assert_eq!(line.is_some(), index == blocked, "{key}");
                if let Some(line) = line {
                    let y = line.bounds().center().y;
                    let nearest = (0..3)
                        .min_by(|&a, &b| {
                            (y - switches[a])
                                .abs()
                                .partial_cmp(&(y - switches[b]).abs())
                                .unwrap()
                        })
                        .unwrap();
                    assert_eq!(nearest, blocked, "{key} is next to the affected switch");
                }
            }
        });
    }
}
