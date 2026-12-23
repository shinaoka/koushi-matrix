//! The account, sessions and image-pack pages: what their buttons do, and that
//! a refusal shows next to the button that caused it.

extern crate gpui_kit as gpui;

use std::sync::Arc;

use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{
    AppContext as _, Context, Entity, IntoElement, Render, TestAppContext, VisualTestContext,
    Window, component::Root, div,
};
use koushi_gpui_bridge::{Bridge, BridgeMsg, state::AppState};
use koushi_gpui_client::{
    settings::{Page, SettingsDialog},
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
    let dir = std::env::temp_dir().join(format!(
        "koushi-gpui-settings-account-{tag}-{}",
        std::process::id()
    ));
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

fn exists(cx: &mut VisualTestContext, id: impl Into<gpui_kit::ElementId>) -> bool {
    let id = id.into();
    cx.update(|window, _| window.try_find(id).is_some())
}

/// Wheels the page of the dialog while the pointer is over `over`, which has
/// to be on show, until the controls further down are.
fn scroll_down(cx: &mut VisualTestContext, over: &'static str, by: f32) {
    cx.update(|window, cx| {
        window.scroll(
            over,
            gpui_kit::ScrollDelta::Pixels(gpui_kit::point(gpui_kit::px(0.), gpui_kit::px(-by))),
            cx,
        );
    });
    for _ in 0..2 {
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });
    }
}

fn signed_in() -> AppState {
    let mut state = AppState::default();
    state.session = serde_json::from_value(serde_json::json!({
        "Ready": {
            "homeserver": "https://hs.example.invalid",
            "user_id": "@me:example.invalid",
            "device_id": "DEVICE1",
        }
    }))
    .unwrap();
    state.account_management_url =
        serde_json::from_value(serde_json::json!("https://account.example.invalid/manage"))
            .unwrap();
    state
}

#[gpui::test]
fn copy_device_id_writes_only_the_device_id(cx: &mut TestAppContext) {
    let (_store, cx) = open(cx, "copy", signed_in(), Page::Sessions);
    scroll_down(cx, "session-details", 4000.);
    cx.update(|window, cx| window.click("copy-device-id", cx));
    cx.run_until_parked();
    let copied = cx.read_from_clipboard().and_then(|item| item.text());
    assert_eq!(copied.as_deref(), Some("DEVICE1"));
}

#[gpui::test]
fn manage_account_opens_the_address_core_gave(cx: &mut TestAppContext) {
    let (_store, cx) = open(cx, "manage", signed_in(), Page::Account);
    cx.update(|window, cx| window.click("manage-account", cx));
    cx.run_until_parked();
    assert_eq!(
        cx.opened_url().as_deref(),
        Some("https://account.example.invalid/manage")
    );
}

#[gpui::test]
fn without_an_account_address_there_is_no_manage_button(cx: &mut TestAppContext) {
    let mut state = signed_in();
    state.account_management_url = None;
    let (_store, cx) = open(cx, "nomanage", state, Page::Account);
    assert!(!exists(cx, "manage-account"));
}

fn with_account_pack(mut state: AppState) -> AppState {
    state.image_packs = serde_json::from_value(serde_json::json!({
        "account_pack": {
            "scope": {"kind": "account"},
            "images": {},
        },
    }))
    .unwrap();
    state
}

#[gpui::test]
fn adding_an_image_without_a_short_code_says_so_at_the_button(cx: &mut TestAppContext) {
    let (_store, cx) = open(cx, "pack", with_account_pack(signed_in()), Page::Account);
    assert!(!exists(cx, "image-pack-add-problem"));
    scroll_down(cx, "avatar-upload", 1500.);
    cx.update(|window, cx| window.click(("image-pack-add", 0usize), cx));
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
    assert!(exists(cx, "image-pack-add-problem"));
}
