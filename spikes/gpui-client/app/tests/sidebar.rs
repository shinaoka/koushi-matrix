//! The room list in a narrow column: every kind of row fills it, a long name
//! gives way to the trailing part, and an invitation's buttons end at the
//! right edge.

extern crate gpui_kit as gpui;

use std::sync::Arc;

use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{
    AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, Styled as _,
    TestAppContext, Window, component::Root, div, px,
};
use koushi_gpui_bridge::{
    Bridge, BridgeMsg,
    state::{AppState, InvitePreview, RoomSummary},
};
use koushi_gpui_client::{sidebar::Sidebar, store::Store};

const WIDTH: f32 = 240.;
const LONG: &str = "A room name that is far too long for the narrow column it has to be shown in";

struct Column(Entity<Sidebar>);

impl Render for Column {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().w(px(WIDTH)).h(px(700.)).child(self.0.clone())
    }
}

fn room(index: usize, name: &str, dm: bool) -> RoomSummary {
    serde_json::from_value(serde_json::json!({
        "room_id": format!("!room{index}:example.invalid"),
        "display_name": name,
        "display_label": name,
        "is_dm": dm,
        "unread_count": 3,
        "notification_count": 3,
        "highlight_count": 0,
        "parent_space_ids": [],
        "recency_stamp": 1_700_000_000_000u64 + index as u64,
    }))
    .unwrap()
}

fn invite() -> InvitePreview {
    serde_json::from_value(serde_json::json!({
        "room_id": "!invite:example.invalid",
        "display_name": LONG,
        "topic": null,
        "inviter_display_name": "Someone with a long name too, to be sure",
        "is_dm": false,
    }))
    .unwrap()
}

#[gpui::test]
fn every_row_fills_the_column(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let dir = std::env::temp_dir().join(format!("koushi-gpui-sidebar-{}", std::process::id()));
    let (bridge, rx) = Bridge::start(dir).unwrap();
    drop(rx);
    let mut state = AppState::default();
    // More than a section shows at once, so that the "show more" row exists.
    state.rooms = (0..8)
        .map(|i| room(i, if i == 7 { LONG } else { "Short" }, false))
        .collect();
    state.invites = vec![invite()];
    let msgs = futures::stream::iter(vec![BridgeMsg::State(Arc::new(state))]);
    let store = cx.new(|cx| Store::new(bridge, msgs, cx));
    let (_root, cx) = cx.add_window_view(|window, cx| {
        let sidebar = cx.new(|cx| Sidebar::new(store.clone(), window, cx));
        let column = cx.new(|_| Column(sidebar));
        Root::new(column, window, cx)
    });
    for _ in 0..4 {
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });
    }
    let bounds = |cx: &mut gpui_kit::VisualTestContext, id: &'static str| {
        cx.update(|window, _| window.find(id).bounds())
    };
    let mut kinds = 0;
    for id in [
        "room-rooms-!room7:example.invalid",
        "room-rooms-!room6:example.invalid",
        "more-rooms",
        "invite-!invite:example.invalid",
    ] {
        let row = bounds(cx, id);
        // The list's own padding is the only thing between a row and the edge.
        assert!(
            row.size.width >= px(WIDTH - 12.) && row.right() <= px(WIDTH),
            "{id} is {:?} wide",
            row.size.width
        );
        kinds += 1;
    }
    assert_eq!(kinds, 4);
    let row = bounds(cx, "invite-!invite:example.invalid");
    for button in [
        "accept-!invite:example.invalid",
        "decline-!invite:example.invalid",
    ] {
        let button = bounds(cx, button);
        assert!(button.right() <= row.right(), "{button:?} passes the row");
    }
    let decline = bounds(cx, "decline-!invite:example.invalid");
    assert!(
        decline.right() >= row.right() - px(12.),
        "decline sits at the right edge, not in the middle"
    );
}
