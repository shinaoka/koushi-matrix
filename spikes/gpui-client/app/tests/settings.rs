//! The settings dialog: which pages each dialog lists, and that the switches
//! show what Core's snapshot says, so a change Core did not confirm never looks
//! saved.

extern crate gpui_kit as gpui;

use std::sync::Arc;

use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{
    AppContext as _, Context, Entity, IntoElement, Render, TestAppContext, VisualTestContext,
    Window, component::Root, div,
};
use koushi_gpui_bridge::{
    Bridge, BridgeMsg,
    protocol::{AppCommand, CoreCommand, RequestId, RuntimeConnectionId},
    state::{AppState, AuthSecret},
};
use koushi_gpui_client::{
    notifications::Permission,
    settings::{NotificationsPage, Page, SettingsDialog},
    store::Store,
};

struct Empty;

impl Render for Empty {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

fn open<'a>(
    cx: &'a mut TestAppContext,
    tag: &'static str,
    state: AppState,
    page: Page,
) -> (Entity<Store>, &'a mut VisualTestContext) {
    cx.update(gpui_kit::init);
    // Core wakes tasks from threads of its own.
    cx.executor().allow_parking();
    let dir =
        std::env::temp_dir().join(format!("koushi-gpui-settings-{tag}-{}", std::process::id()));
    let (bridge, rx) = Bridge::start(dir).unwrap();
    drop(rx);
    let msgs = futures::stream::iter(vec![BridgeMsg::State(Arc::new(state))]);
    let store = cx.new(|cx| Store::new(bridge, msgs, cx));
    let (_root, cx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|_| Empty);
        Root::new(view, window, cx)
    });
    let shared = store.clone();
    cx.update(|window, cx| {
        SettingsDialog::open_page(shared, page, window, cx);
    });
    for _ in 0..4 {
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });
    }
    (store, cx)
}

fn exists(cx: &mut VisualTestContext, id: &'static str) -> bool {
    cx.update(|window, _| window.try_find(id).is_some())
}

#[gpui::test]
fn each_dialog_lists_its_own_pages(cx: &mut TestAppContext) {
    let (_store, cx) = open(cx, "nav", AppState::default(), Page::Privacy);
    for id in [
        "settings-account",
        "settings-sessions",
        "settings-notifications",
        "settings-privacy",
        "settings-encryption",
        "settings-search",
        "settings-scope",
    ] {
        assert!(exists(cx, id), "{id} is in the account settings");
    }
    for id in ["settings-appearance", "settings-keyboard", "settings-help"] {
        assert!(!exists(cx, id), "{id} belongs to the app settings");
    }
}

#[gpui::test]
fn the_app_dialog_lists_the_app_pages(cx: &mut TestAppContext) {
    let (_store, cx) = open(cx, "app", AppState::default(), Page::Appearance);
    for id in [
        "settings-appearance",
        "settings-preferences",
        "settings-keyboard",
        "settings-search",
        "settings-help",
    ] {
        assert!(exists(cx, id), "{id} is in the app settings");
    }
    assert!(!exists(cx, "settings-privacy"));
}

fn checked(cx: &mut VisualTestContext, id: &'static str) -> Option<bool> {
    cx.update(|window, _| window.find(id).checked())
}

#[gpui::test]
fn the_privacy_switches_follow_the_snapshot(cx: &mut TestAppContext) {
    let mut state = AppState::default();
    state.settings.values.notifications.send_read_receipts = false;
    state
        .settings
        .values
        .notifications
        .send_typing_notifications = true;
    state.settings.values.display.url_previews_enabled = true;
    state.settings.values.display.encrypted_url_previews_enabled = false;
    let (_store, cx) = open(cx, "privacy", state, Page::Privacy);
    assert_eq!(checked(cx, "send-receipts"), Some(false));
    assert_eq!(checked(cx, "send-typing"), Some(true));
    assert_eq!(checked(cx, "url-previews"), Some(true));
    assert_eq!(checked(cx, "url-previews-encrypted"), Some(false));
}

#[gpui::test]
fn a_switch_flipped_without_core_confirming_does_not_stay_flipped(cx: &mut TestAppContext) {
    let mut state = AppState::default();
    state.settings.values.notifications.send_read_receipts = true;
    let (_store, cx) = open(cx, "unconfirmed", state, Page::Privacy);
    assert_eq!(checked(cx, "send-receipts"), Some(true));
    // The click asks Core; with no Core confirmation the next frame still shows
    // Core's value.
    cx.update(|window, cx| window.click("send-receipts", cx));
    for _ in 0..3 {
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });
    }
    assert_eq!(checked(cx, "send-receipts"), Some(true));
}

#[gpui::test]
fn the_notification_switches_follow_the_snapshot(cx: &mut TestAppContext) {
    let mut state = AppState::default();
    let n = &mut state.settings.values.notifications;
    n.desktop_notifications = true;
    n.message_previews = false;
    n.sound = false;
    n.badges = true;
    let (_store, cx) = open(cx, "notify", state, Page::Notifications);
    assert_eq!(checked(cx, "notify-desktop"), Some(true));
    assert_eq!(checked(cx, "notify-previews"), Some(false));
    assert_eq!(checked(cx, "notify-sound"), Some(false));
    assert_eq!(checked(cx, "notify-badge"), Some(true));
}

/// Without the system's permission neither a banner nor the badge appears, so
/// the page says so and leads to where it is given.
#[gpui::test]
fn a_missing_system_permission_is_said_where_the_switches_are(cx: &mut TestAppContext) {
    let (store, cx) = open(cx, "permission", AppState::default(), Page::Notifications);
    assert!(!exists(cx, "notify-permission"));
    let page = cx.update(|window, cx| cx.new(|cx| NotificationsPage::new(store, window, cx)));
    let shown = page.clone();
    let (_root, cx) = cx.add_window_view(|window, cx| Root::new(shown, window, cx));
    for (permission, said) in [
        (Permission::Denied, true),
        (Permission::Undecided, true),
        (Permission::Allowed, false),
        (Permission::Unknown, false),
    ] {
        page.update(cx, |page, cx| page.set_permission(permission, cx));
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });
        assert_eq!(exists(cx, "notify-permission"), said, "{permission:?}");
    }
}

#[gpui::test]
fn a_sink_secret_never_shows_in_the_command_text(_cx: &mut TestAppContext) {
    let command = CoreCommand::App(AppCommand::SetNotificationDeliverySecret {
        request_id: RequestId {
            connection_id: RuntimeConnectionId(1),
            sequence: 1,
        },
        sink_id: "sink".into(),
        secret: AuthSecret::new(String::from("hunter2-example-secret")),
    });
    let shown = format!("{command:?}");
    assert!(!shown.contains("hunter2"), "{shown}");
}

#[gpui::test]
fn the_help_copy_button_writes_only_the_repository_address(cx: &mut TestAppContext) {
    let (_store, cx) = open(cx, "help", AppState::default(), Page::Help);
    cx.update(|window, cx| window.click("help-copy-url", cx));
    cx.run_until_parked();
    let copied = cx.read_from_clipboard().and_then(|item| item.text());
    assert_eq!(
        copied.as_deref(),
        Some("https://github.com/shinaoka/koushi-matrix")
    );
}

fn settle(cx: &mut VisualTestContext) {
    for _ in 0..4 {
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });
    }
}

#[gpui::test]
fn the_sink_editor_shows_core_s_preview(cx: &mut TestAppContext) {
    let (_store, cx) = open(cx, "preview", AppState::default(), Page::Notifications);
    cx.update(|window, cx| window.click("notifications-tab-1", cx));
    settle(cx);
    cx.update(|window, cx| window.click("sink-add", cx));
    settle(cx);
    cx.update(|window, cx| window.click(("sink-kind", 0usize), cx));
    settle(cx);
    assert!(exists(cx, "sink-preview"), "the editor shows a preview");
}

/// A settings dialog on a new destination of the `kind`-th service, with the
/// way to answer for Core.
fn new_sink_editor<'a>(
    cx: &'a mut TestAppContext,
    tag: &'static str,
    kind: usize,
) -> (
    Entity<Store>,
    futures::channel::mpsc::UnboundedSender<BridgeMsg>,
    &'a mut VisualTestContext,
) {
    cx.update(gpui_kit::init);
    cx.executor().allow_parking();
    let dir =
        std::env::temp_dir().join(format!("koushi-gpui-settings-{tag}-{}", std::process::id()));
    let (bridge, rx) = Bridge::start(dir).unwrap();
    drop(rx);
    let (tx, msgs) = futures::channel::mpsc::unbounded();
    tx.unbounded_send(BridgeMsg::State(Arc::new(AppState::default())))
        .unwrap();
    let store = cx.new(|cx| Store::new(bridge, msgs, cx));
    let (_root, cx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|_| Empty);
        Root::new(view, window, cx)
    });
    let shared = store.clone();
    cx.update(|window, cx| SettingsDialog::open_page(shared, Page::Notifications, window, cx));
    settle(cx);
    cx.update(|window, cx| window.click("notifications-tab-1", cx));
    settle(cx);
    cx.update(|window, cx| window.click("sink-add", cx));
    settle(cx);
    cx.update(|window, cx| window.click(("sink-kind", kind), cx));
    settle(cx);
    (store, tx, cx)
}

#[gpui::test]
fn the_advanced_part_holds_the_endpoint(cx: &mut TestAppContext) {
    let (_store, _tx, cx) = new_sink_editor(cx, "advanced", 0);
    assert!(!exists(cx, "sink-endpoint"));
    cx.update(|window, cx| window.click("sink-advanced", cx));
    settle(cx);
    assert!(exists(cx, "sink-endpoint"));
}
