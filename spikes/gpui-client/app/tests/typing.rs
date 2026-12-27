//! Typing goes to the message box from anywhere, except from another field.

extern crate gpui_kit as gpui;

use std::sync::Arc;

use gpui_kit::{
    AppContext as _, Entity, MouseButton, TestAppContext, VisualTestContext,
    component::Root,
    test::{TestEventExt as _, TestQueryExt as _},
};
use koushi_gpui_bridge::{
    Bridge, BridgeMsg,
    state::{AppState, RoomSummary, SessionInfo, SessionState},
};
use koushi_gpui_client::{
    app::KoushiApp,
    panels::{self, Panel},
    store::Store,
};

const ROOM: &str = "!room:example.invalid";

fn open<'a>(
    cx: &'a mut TestAppContext,
    tag: &str,
) -> (Entity<KoushiApp>, &'a mut VisualTestContext) {
    cx.update(gpui_kit::init);
    // Core wakes tasks from threads of its own.
    cx.executor().allow_parking();
    let dir = std::env::temp_dir().join(format!("koushi-gpui-typing-{tag}-{}", std::process::id()));
    let (bridge, rx) = Bridge::start(dir).unwrap();
    drop(rx);
    let mut state = AppState::default();
    state.session = SessionState::Ready(SessionInfo {
        homeserver: "http://127.0.0.1:1".into(),
        user_id: "@me:example.invalid".into(),
        device_id: "DEVICE".into(),
        authentication_method: Default::default(),
    });
    let room: RoomSummary = serde_json::from_value(serde_json::json!({
        "room_id": ROOM,
        "display_name": "Room",
        "display_label": "Room",
        "is_dm": false,
        "unread_count": 0,
        "notification_count": 0,
        "highlight_count": 0,
        "parent_space_ids": [],
    }))
    .unwrap();
    state.rooms = vec![room].into();
    state.navigation.active_room_id = Some(ROOM.into());
    let msgs = futures::stream::iter(vec![BridgeMsg::State(Arc::new(state))]);
    let store = cx.new(|cx| Store::new(bridge, msgs, cx));
    let mut app = None;
    let (_root, vcx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| KoushiApp::new(store, None, window, cx));
        app = Some(view.clone());
        Root::new(view, window, cx)
    });
    settle(vcx);
    (app.unwrap(), vcx)
}

fn settle(vcx: &mut VisualTestContext) {
    for _ in 0..4 {
        vcx.run_until_parked();
        vcx.update(|window, cx| window.draw(cx).clear(cx));
    }
}

/// Clicks the field whose hint is the catalogue text `id`.
fn click(vcx: &mut VisualTestContext, id: &str) {
    let hint = koushi_gpui_client::i18n::t(id);
    vcx.update(|window, cx| {
        let centre = window.find_by_label(&hint).bounds().center();
        window.pointer_down(centre, MouseButton::Left, cx);
        window.pointer_up(centre, MouseButton::Left, cx);
    });
    settle(vcx);
}

fn press(vcx: &mut VisualTestContext, keys: &str) {
    for key in keys.split(' ') {
        vcx.simulate_keystrokes(key);
        settle(vcx);
    }
}

fn composer_text(app: &Entity<KoushiApp>, vcx: &mut VisualTestContext) -> String {
    app.read_with(vcx, |app, cx| {
        app.room_composer()
            .expect("the room is open")
            .read(cx)
            .text(cx)
    })
}

#[gpui::test]
fn typing_with_no_field_focused_goes_to_the_message_box(cx: &mut TestAppContext) {
    let (app, vcx) = open(cx, "box");
    vcx.update(|window, cx| window.blur(cx));
    press(vcx, "h i");
    assert_eq!(composer_text(&app, vcx), "hi");
}

#[gpui::test]
fn typing_in_the_room_filter_stays_there(cx: &mut TestAppContext) {
    let (app, vcx) = open(cx, "filter");
    click(vcx, "roomList.filterConversationsPlaceholder");
    press(vcx, "h i");
    assert_eq!(composer_text(&app, vcx), "");
}

#[gpui::test]
fn typing_in_a_panel_stays_there_and_escape_closes_it(cx: &mut TestAppContext) {
    let (app, vcx) = open(cx, "panel");
    vcx.update(|_, cx| {
        panels::open(
            Panel::People {
                room_id: ROOM.into(),
            },
            cx,
        )
    });
    settle(vcx);
    click(vcx, "people.searchMembers");
    press(vcx, "h i");
    assert_eq!(composer_text(&app, vcx), "");
    assert!(app.read_with(vcx, |app, _| app.panel_open()));
    press(vcx, "escape");
    assert!(!app.read_with(vcx, |app, _| app.panel_open()));
}
