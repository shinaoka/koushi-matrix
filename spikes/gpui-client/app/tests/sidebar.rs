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
    state::{AppState, RoomSummary, SIDEBAR_HOME_SCOPE_KEY, SyncState},
};
use koushi_gpui_client::{
    sidebar::Sidebar,
    store::{DispatchedCommand, Store},
};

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

#[gpui::test]
fn every_row_fills_the_column(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    // Core wakes tasks from threads of its own.
    cx.executor().allow_parking();
    let dir = std::env::temp_dir().join(format!("koushi-gpui-sidebar-{}", std::process::id()));
    let (bridge, rx) = Bridge::start(dir).unwrap();
    drop(rx);
    let mut state = AppState::default();
    // More than a section shows at once, so that the "show more" row exists.
    state.rooms = (0..8)
        .map(|i| room(i, if i == 7 { LONG } else { "Short" }, false))
        .collect::<Vec<_>>()
        .into();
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
    ] {
        let row = bounds(cx, id);
        // The list's own padding is the only thing between a row and the edge.
        assert!(
            row.size.width >= px(WIDTH - 24.) && row.right() <= px(WIDTH),
            "{id} is {:?} wide",
            row.size.width
        );
        kinds += 1;
    }
    assert_eq!(kinds, 3);
}

/// #2891: the sidebar's first frame already follows the default Compact
/// density rather than waiting for a settings update.
#[gpui::test]
fn a_fresh_profile_opens_the_sidebar_in_compact_density(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    // Core wakes tasks from threads of its own.
    cx.executor().allow_parking();
    let dir = std::env::temp_dir().join(format!(
        "koushi-gpui-sidebar-density-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    let (bridge, rx) = Bridge::start(dir).unwrap();
    drop(rx);
    let mut state = AppState::default();
    state.rooms = vec![room(0, "Short", false)].into();
    let msgs = futures::stream::iter(vec![BridgeMsg::State(Arc::new(state))]);
    let store = cx.new(|cx| Store::new(bridge, msgs, cx));
    cx.run_until_parked();
    let (_root, cx) = cx.add_window_view(|window, cx| {
        let sidebar = cx.new(|cx| Sidebar::new(store.clone(), window, cx));
        let column = cx.new(|_| Column(sidebar));
        Root::new(column, window, cx)
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
    let height = cx.update(|window, _| {
        window
            .find("room-rooms-!room0:example.invalid")
            .bounds()
            .size
            .height
    });
    assert_eq!(
        height,
        px(32.),
        "a fresh profile renders sidebar rows in Compact density on the first frame"
    );
}

/// The control that folds a section back is beside its title, not below its
/// last room; the row at the end is only for showing more.
#[gpui::test]
fn an_unfolded_section_folds_from_its_header(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    // Core wakes tasks from threads of its own.
    cx.executor().allow_parking();
    let dir = std::env::temp_dir().join(format!("koushi-gpui-fold-{}", std::process::id()));
    let (bridge, rx) = Bridge::start(dir).unwrap();
    drop(rx);
    let mut state = AppState::default();
    state.rooms = (0..8)
        .map(|i| room(i, "Short", false))
        .collect::<Vec<_>>()
        .into();
    let mut unfolded = state.clone();
    unfolded
        .settings
        .values
        .sidebar
        .scope_preferences
        .entry(SIDEBAR_HOME_SCOPE_KEY.to_owned())
        .or_default()
        .rooms
        .expanded = true;
    let (states, msgs) = futures::channel::mpsc::unbounded();
    let store = cx.new(|cx| Store::new(bridge, msgs, cx));
    let (_root, cx) = cx.add_window_view(|window, cx| {
        let sidebar = cx.new(|cx| Sidebar::new(store.clone(), window, cx));
        let column = cx.new(|_| Column(sidebar));
        Root::new(column, window, cx)
    });
    let show = |state: &AppState, cx: &mut gpui_kit::VisualTestContext| {
        states
            .unbounded_send(BridgeMsg::State(Arc::new(state.clone())))
            .unwrap();
        for _ in 0..4 {
            cx.run_until_parked();
            cx.update(|window, cx| {
                window.draw(cx).clear(cx);
            });
        }
    };
    let there = |cx: &mut gpui_kit::VisualTestContext, id: &'static str| {
        cx.update(|window, _| window.try_find(id).is_some())
    };
    show(&state, cx);
    assert!(there(cx, "more-rooms") && !there(cx, "fold-rooms"));

    show(&unfolded, cx);
    assert!(there(cx, "fold-rooms") && !there(cx, "more-rooms"));
    let (title, fold, add) = cx
        .update(|window, _| {
            ["section-toggle-rooms", "fold-rooms", "add-room"].map(|id| window.find(id).bounds())
        })
        .into();
    assert!(fold.left() >= title.right() && fold.left() - title.right() < px(16.));
    assert!(fold.right() < add.left() && fold.top() < title.bottom());
}

/// #2894: sync that keeps failing says so once and offers a retry, both while
/// the restarts are paused and after they ended; the retry restarts sync.
#[gpui::test]
fn stalled_and_failed_sync_offer_a_retry_that_restarts_sync(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    // Core wakes tasks from threads of its own.
    cx.executor().allow_parking();
    let dir = std::env::temp_dir().join(format!("koushi-gpui-sync-retry-{}", std::process::id()));
    let (bridge, rx) = Bridge::start(dir).unwrap();
    drop(rx);
    let (states, msgs) = futures::channel::mpsc::unbounded();
    let store = cx.new(|cx| Store::new(bridge, msgs, cx));
    let (_root, cx) = cx.add_window_view(|window, cx| {
        let sidebar = cx.new(|cx| Sidebar::new(store.clone(), window, cx));
        let column = cx.new(|_| Column(sidebar));
        Root::new(column, window, cx)
    });
    let reconnecting = |reason: &str| SyncState::Reconnecting {
        reason: reason.into(),
    };
    let failed = |reason: &str| SyncState::Failed {
        reason: reason.into(),
    };
    for (sync, retry) in [
        (SyncState::Running, false),
        (reconnecting("network_offline"), false),
        (reconnecting("sync_stalled"), true),
        (failed("sync_failed_internal"), true),
        (failed("sync_failed_auth"), false),
    ] {
        let mut state = AppState::default();
        state.sync = sync.clone();
        states
            .unbounded_send(BridgeMsg::State(Arc::new(state)))
            .unwrap();
        for _ in 0..4 {
            cx.run_until_parked();
            cx.update(|window, cx| {
                window.draw(cx).clear(cx);
            });
        }
        let button = cx.update(|window, _| window.try_find("sync-retry").map(|it| it.bounds()));
        assert_eq!(button.is_some(), retry, "{sync:?}");
        let Some(button) = button else { continue };
        assert!(button.right() <= px(WIDTH), "{sync:?}: {button:?}");

        store.update(cx, |store, _| store.clear_dispatched_commands());
        cx.update(|window, cx| window.click("sync-retry", cx));
        cx.run_until_parked();
        let commands = store.read_with(cx, |store, _| store.dispatched_commands().to_vec());
        assert!(
            matches!(
                commands.as_slice(),
                [DispatchedCommand::Other(command)] if command.starts_with("Sync(Restart")
            ),
            "{sync:?}: {commands:?}"
        );
    }
}

/// The menu offers the person only where there is exactly one.
#[test]
fn only_a_chat_with_one_person_has_a_person() {
    let mut state = AppState::default();
    state.rooms = vec![
        room(0, "Alone", true),
        room(1, "One", true),
        room(2, "Two", true),
        room(3, "Not a chat", false),
    ]
    .into();
    let people = ["@one:example.invalid", "@two:example.invalid"].map(str::to_owned);
    state.rooms[1].dm_user_ids = people[..1].to_vec();
    state.rooms[2].dm_user_ids = people.to_vec();
    state.rooms[3].dm_user_ids = people[..1].to_vec();
    let peer = |index: usize| {
        koushi_gpui_client::avatar::dm_peer(&state, &format!("!room{index}:example.invalid"))
    };
    assert_eq!(
        [0, 1, 2, 3].map(peer),
        [None, Some("@one:example.invalid"), None, None]
    );
}
