//! Managing rooms and spaces: the directory pane, the space members panel and
//! the pure rules around them, in windows of a few widths.

extern crate gpui_kit as gpui;

use std::sync::Arc;

use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{
    AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, Styled as _,
    TestAppContext, Window, component::Root, div, px,
};
use koushi_gpui_bridge::{
    Bridge, BridgeMsg,
    state::{AppState, DirectoryQueryState, SpaceMembersState},
};
use koushi_gpui_client::{
    explore::{Explore, Target, parse_target},
    room_manage::can_report,
    space_members::{SpaceMembers, busy, failure_id, matching},
    store::Store,
};

const LONG: &str = "A room name that is far too long for the narrow pane it has to be shown in";

struct Pane<V: 'static + Render>(Entity<V>, f32);

impl<V: 'static + Render> Render for Pane<V> {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().w(px(self.1)).h(px(600.)).child(self.0.clone())
    }
}

fn store(state: AppState, cx: &mut TestAppContext) -> Entity<Store> {
    cx.update(gpui_kit::init);
    let dir = std::env::temp_dir().join(format!(
        "koushi-gpui-rooms-{}-{}",
        std::process::id(),
        rand_suffix()
    ));
    let (bridge, rx) = Bridge::start(dir).unwrap();
    drop(rx);
    let msgs = futures::stream::iter(vec![BridgeMsg::State(Arc::new(state))]);
    cx.new(|cx| Store::new(bridge, msgs, cx))
}

fn rand_suffix() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos()
}

fn settle(cx: &mut gpui_kit::VisualTestContext) {
    for _ in 0..4 {
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });
    }
}

fn directory(rooms: usize) -> AppState {
    let mut state = AppState::default();
    let rooms: Vec<_> = (0..rooms)
        .map(|i| {
            serde_json::json!({
                "room_id": format!("!room{i}:example.invalid"),
                "canonical_alias": format!("#room{i}:example.invalid"),
                "room_type": if i == 1 { serde_json::json!("m.space") } else { serde_json::Value::Null },
                "name": LONG,
                "topic": LONG,
                "avatar_url": null,
                "joined_members": 3 + i,
                "world_readable": true,
                "guest_can_join": true,
            })
        })
        .collect();
    state.directory.query = serde_json::from_value::<DirectoryQueryState>(serde_json::json!({
        "kind": "results",
        "request_id": 1,
        "query": {"term": null, "server_name": null, "limit": 20, "since": null},
        "rooms": rooms,
        "next_batch": "more",
    }))
    .unwrap();
    state
}

#[gpui::test]
fn directory_results_stay_inside_a_narrow_pane(cx: &mut TestAppContext) {
    let store = store(directory(3), cx);
    let (_root, cx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| Explore::new(store.clone(), false, window, cx));
        let pane = cx.new(|_| Pane(view, 420.));
        Root::new(pane, window, cx)
    });
    settle(cx);
    let bounds = |cx: &mut gpui_kit::VisualTestContext, id: &'static str| {
        cx.update(|window, _| window.find(id).bounds())
    };
    for id in [
        "directory-!room0:example.invalid",
        "directory-!room1:example.invalid",
        "directory-join-!room0:example.invalid",
        "directory-more",
        "directory-search",
        "directory-preview",
    ] {
        let found = bounds(cx, id);
        assert!(found.right() <= px(420.), "{id} passes the pane: {found:?}");
    }
    assert!(bounds(cx, "directory-!room0:example.invalid").size.width >= px(300.));
}

#[gpui::test]
fn the_directory_shows_nothing_but_what_core_gave(cx: &mut TestAppContext) {
    let store = store(AppState::default(), cx);
    let (_root, cx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| Explore::new(store.clone(), true, window, cx));
        let pane = cx.new(|_| Pane(view, 800.));
        Root::new(pane, window, cx)
    });
    settle(cx);
    let rows = cx.update(|window, _| window.find_all("directory-!room0:example.invalid").len());
    assert_eq!(rows, 0);
    // The forms are there.
    cx.update(|window, _| {
        window.find("directory-search");
        window.find("directory-preview");
    });
}

#[gpui::test]
fn space_members_rows_fill_the_panel(cx: &mut TestAppContext) {
    let mut state = AppState::default();
    state.space_members = serde_json::from_value::<SpaceMembersState>(serde_json::json!({
        "selected_space_id": "!space:example.invalid",
        "generation": 1,
        "space_joined": [member("@a:example.invalid", "joined"), member("@b:example.invalid", "joined")],
        "space_invited": [member("@c:example.invalid", "invited")],
        "child_room_only": [member("@d:example.invalid", "child")],
        "child_room_count": 1,
        "complete_child_room_count": 1,
        "incomplete_child_room_count": 0,
        "can_edit_roles": false,
        "operation": {"kind": "idle"},
    }))
    .unwrap();
    let store = store(state, cx);
    let (_root, cx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| {
            SpaceMembers::new(
                store.clone(),
                "!space:example.invalid".into(),
                false,
                window,
                cx,
            )
        });
        let pane = cx.new(|_| Pane(view, 360.));
        Root::new(pane, window, cx)
    });
    settle(cx);
    for user in [
        "@a:example.invalid",
        "@c:example.invalid",
        "@d:example.invalid",
    ] {
        let found = cx.update(|window, _| {
            window
                .find(gpui_kit::SharedString::from(format!("space-member-{user}")))
                .bounds()
        });
        assert!(
            found.right() <= px(360.),
            "{user} passes the panel: {found:?}"
        );
        assert!(found.size.width >= px(300.), "{user} is short: {found:?}");
    }
    // A child-room-only person can be invited, an invited one cancelled.
    cx.update(|window, _| {
        window.find("invite-@d:example.invalid");
        window.find("cancel-@c:example.invalid");
    });
}

fn member(user: &str, kind: &str) -> serde_json::Value {
    serde_json::json!({
        "user_id": user,
        "display_name": null,
        "display_label": format!("{LONG} {user}"),
        "original_display_label": "",
        "avatar_url": null,
        "power_level": 0,
        "role": "user",
        "membership": match kind { "joined" => "space_joined", "invited" => "space_invited", _ => "child_room_only" },
        "child_room_ids": [],
        "invite_pending": false,
        "role_options": [],
    })
}

#[test]
fn addresses_and_links_name_what_to_preview() {
    assert!(matches!(
        parse_target("#a:example.org"),
        Target::Room { .. }
    ));
    assert_eq!(parse_target("@a:example.org"), Target::User);
    assert_eq!(parse_target("nonsense"), Target::Unrecognised);
}

#[test]
fn a_report_needs_a_reason() {
    assert!(!can_report("   "));
    assert!(can_report(" spam "));
}

#[test]
fn space_member_search_matches_label_and_id() {
    let state: SpaceMembersState = serde_json::from_value(serde_json::json!({
        "selected_space_id": "!s:example.invalid", "generation": 1,
        "space_joined": [member("@anna:example.invalid", "joined"), member("@bob:example.invalid", "joined")],
        "space_invited": [], "child_room_only": [],
        "child_room_count": 0, "complete_child_room_count": 0, "incomplete_child_room_count": 0,
        "can_edit_roles": false, "operation": {"kind": "idle"},
    }))
    .unwrap();
    assert_eq!(matching(&state.space_joined, "").len(), 2);
    assert_eq!(matching(&state.space_joined, " ANNA ").len(), 1);
    assert_eq!(matching(&state.space_joined, "zzz").len(), 0);
    assert!(!busy(&state));
    assert_eq!(failure_id(&state), None);
}

#[test]
fn a_failed_invite_and_a_failed_load_say_different_things() {
    let mut state = SpaceMembersState::default();
    state.operation = serde_json::from_value(serde_json::json!({
        "kind": "failed", "request_id": 1, "space_id": "!s:x", "user_id": "@a:x",
        "generation": 1, "failureKind": "forbidden",
    }))
    .unwrap();
    assert_eq!(failure_id(&state), Some("spaceMembers.inviteFailed"));
    state.operation = serde_json::from_value(serde_json::json!({
        "kind": "failed", "request_id": 1, "space_id": "!s:x", "user_id": null,
        "generation": 1, "failureKind": "network",
    }))
    .unwrap();
    assert_eq!(failure_id(&state), Some("spaceMembers.loadFailed"));
}
