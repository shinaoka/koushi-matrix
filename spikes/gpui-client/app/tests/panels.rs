//! The activity view in a narrow pane: its rows fill the width whatever the
//! text, and its header and tabs stay inside it.

extern crate gpui_kit as gpui;

use std::sync::Arc;

use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{
    AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, Styled as _,
    TestAppContext, Window, component::Root, div, px,
};
use koushi_gpui_bridge::{
    Bridge, BridgeMsg,
    state::{ActivityState, AppState, PreviewFormula},
};
use koushi_gpui_client::{panels::activity::ActivityView, store::Store};

const WIDTH: f32 = 360.;
const LONG: &str = "A room name that is far too long for the narrow pane it has to be shown in";

struct Pane(Entity<ActivityView>);

impl Render for Pane {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().w(px(WIDTH)).h(px(600.)).child(self.0.clone())
    }
}

fn row(index: usize, unread: bool, highlight: bool) -> serde_json::Value {
    serde_json::json!({
        "kind": "event",
        "room_id": format!("!room{index}:example.invalid"),
        "event_id": format!("$event{index}:example.invalid"),
        "sender_id": "@someone:example.invalid",
        "room_label": LONG,
        "sender_label": "Someone with a long name too, to be sure",
        "preview": LONG,
        "timestamp_ms": 1_700_000_000_000u64 + index as u64,
        "unread": unread,
        "highlight": highlight,
        "context_label": LONG,
    })
}

#[gpui::test]
fn activity_rows_fill_the_pane(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    // Core wakes tasks from threads of its own.
    cx.executor().allow_parking();
    let dir = std::env::temp_dir().join(format!("koushi-gpui-activity-{}", std::process::id()));
    let (bridge, rx) = Bridge::start(dir).unwrap();
    drop(rx);
    let mut state = AppState::default();
    state.activity = serde_json::from_value::<ActivityState>(serde_json::json!({
        "kind": "open",
        "active_tab": "recent",
        "recent": {"rows": [row(0, true, true), row(1, false, false)], "next_batch": "more"},
        "unread": {"rows": []},
        "mark_read": {"kind": "idle"},
    }))
    .unwrap();
    // The second has several lines, the first a formula among its words.
    if let ActivityState::Open { recent, .. } = &mut state.activity {
        recent.rows[0].preview = Some("A $x^2$ of a sum".into());
        recent.rows[0].preview_formulas = vec![PreviewFormula {
            range: 2..7,
            tex: "x^2".into(),
        }];
        recent.rows[1].preview = Some("Dear all,\n\nthis goes on\nand on".into());
    }
    let msgs = futures::stream::iter(vec![BridgeMsg::State(Arc::new(state))]);
    let store = cx.new(|cx| Store::new(bridge, msgs, cx));
    let (_root, cx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| ActivityView::new(store.clone(), window, cx));
        let pane = cx.new(|_| Pane(view));
        Root::new(pane, window, cx)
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
    for id in ["activity-0", "activity-1", "activity-more"] {
        let found = bounds(cx, id);
        assert!(
            found.right() <= px(WIDTH),
            "{id} passes the pane: {found:?}"
        );
    }
    for id in ["activity-0", "activity-1"] {
        assert!(bounds(cx, id).size.width >= px(WIDTH - 1.), "{id} is short");
    }
    // One line of the message each, whatever it holds.
    for id in ["activity-0", "activity-1"] {
        let height = bounds(cx, id).size.height;
        assert!(height < px(90.), "{id} is {height:?} high");
    }
    for id in ["activity-close", "activity.recent", "activity.unread"] {
        assert!(bounds(cx, id).right() <= px(WIDTH), "{id} passes the pane");
    }
}

/// A message that waits to be sent is edited in the field messages are
/// written in, so its mention and its lines survive the edit.
#[gpui::test]
fn a_scheduled_message_is_edited_with_its_mention(cx: &mut TestAppContext) {
    use koushi_gpui_bridge::state::{
        ComposerDocument, ComposerInline, MentionTarget, ScheduledSendsListState,
    };
    use koushi_gpui_client::{composer::field, panels::scheduled::ScheduledPanel};
    cx.update(gpui_kit::init);
    // Core wakes tasks from threads of its own.
    cx.executor().allow_parking();
    let dir = std::env::temp_dir().join(format!("koushi-gpui-sched-{}", std::process::id()));
    let (bridge, rx) = Bridge::start(dir).unwrap();
    drop(rx);
    let document = ComposerDocument::new(vec![
        ComposerInline::Mention {
            target: MentionTarget::User {
                user_id: "@member1:example.invalid".into(),
                display_label: "Member 1".into(),
            },
            display_label: "Member 1".into(),
        },
        ComposerInline::Text {
            text: " first\nsecond".into(),
        },
    ]);
    let mut state = AppState::default();
    state.scheduled_sends_list =
        serde_json::from_value::<ScheduledSendsListState>(serde_json::json!({
            "kind": "open",
            "scope": {"kind": "home"},
            "capability": "localFallback",
            "items": [{
                "scheduled_id": "s1",
                "room_id": "!room:example.invalid",
                "body": document.plain_body(),
                "document": document,
                "send_at_ms": 4_000_000_000_000u64,
                "handle": {"kind": "local"},
            }],
        }))
        .unwrap();
    let msgs = futures::stream::iter(vec![BridgeMsg::State(Arc::new(state))]);
    let store = cx.new(|cx| Store::new(bridge, msgs, cx));
    let (_root, cx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| ScheduledPanel::new(store.clone(), cx));
        Root::new(view, window, cx)
    });
    let settle = |cx: &mut gpui_kit::VisualTestContext| {
        for _ in 0..4 {
            cx.run_until_parked();
            cx.update(|window, cx| window.draw(cx).clear(cx));
        }
    };
    settle(cx);
    cx.update(|window, cx| {
        let edit = gpui_kit::SharedString::from("sched-edit-s1");
        window.click(edit, cx);
    });
    settle(cx);
    cx.update(|window, _| {
        window.find(("message-field", 1usize));
        window.find(("mention", 1usize));
    });
    cx.update(|window, cx| {
        let at = window.find(("message-field", 1usize)).bounds();
        assert!(at.size.height > px(80.), "the field is flat: {at:?}");
        assert!(field::focused(window, cx).is_some(), "not ready to type");
    });
    cx.simulate_input(" more");
    let written = cx.update(|window, cx| {
        let field = field::focused(window, cx).unwrap();
        field.read(cx).document(cx)
    });
    assert_eq!(written.mention_intent().user_ids().len(), 1);
    assert!(written.plain_body().ends_with(" first\nsecond more"));
}

/// A scheduled message cannot carry attachments, so a file pasted into its
/// edit box is refused with a notice and the draft is left alone (#2825).
#[gpui::test]
fn pasting_a_file_into_a_scheduled_edit_is_refused(cx: &mut TestAppContext) {
    use gpui_kit::{ClipboardEntry, ClipboardItem, ExternalPaths, Image, ImageFormat};
    use koushi_gpui_bridge::state::{
        ComposerDocument, ComposerInline, ScheduledSendsListState,
    };
    use koushi_gpui_client::{composer::field, panels::scheduled::ScheduledPanel};
    cx.update(gpui_kit::init);
    // Core wakes tasks from threads of its own.
    cx.executor().allow_parking();
    let dir = std::env::temp_dir().join(format!("koushi-gpui-sched-paste-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let (bridge, rx) = Bridge::start(dir.join("data")).unwrap();
    drop(rx);
    let file = dir.join("report.pdf");
    std::fs::write(&file, b"%PDF-1.7 bytes").unwrap();
    let document = ComposerDocument::new(vec![ComposerInline::Text {
        text: "keep me".into(),
    }]);
    let mut state = AppState::default();
    state.scheduled_sends_list =
        serde_json::from_value::<ScheduledSendsListState>(serde_json::json!({
            "kind": "open",
            "scope": {"kind": "home"},
            "capability": "localFallback",
            "items": [{
                "scheduled_id": "s1",
                "room_id": "!room:example.invalid",
                "body": document.plain_body(),
                "document": document,
                "send_at_ms": 4_000_000_000_000u64,
                "handle": {"kind": "local"},
            }],
        }))
        .unwrap();
    let msgs = futures::stream::iter(vec![BridgeMsg::State(Arc::new(state))]);
    let store = cx.new(|cx| Store::new(bridge, msgs, cx));
    let (_root, cx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| ScheduledPanel::new(store.clone(), cx));
        Root::new(view, window, cx)
    });
    let settle = |cx: &mut gpui_kit::VisualTestContext| {
        for _ in 0..4 {
            cx.run_until_parked();
            cx.update(|window, cx| window.draw(cx).clear(cx));
        }
    };
    settle(cx);
    cx.update(|window, cx| {
        let edit = gpui_kit::SharedString::from("sched-edit-s1");
        window.click(edit, cx);
    });
    settle(cx);
    let written = |cx: &mut gpui_kit::VisualTestContext| {
        cx.update(|window, cx| {
            let field = field::focused(window, cx).expect("the edit box is focused");
            field.read(cx).text(cx)
        })
    };
    let notice = |cx: &mut gpui_kit::VisualTestContext| {
        cx.update(|window, _| window.try_find("sched-files-refused").is_some())
    };
    let paste = |cx: &mut gpui_kit::VisualTestContext, item: ClipboardItem| {
        cx.update(|_, cx| cx.write_to_clipboard(item));
        cx.update(|window, cx| window.press("secondary-v", cx));
        settle(cx);
    };
    assert_eq!(written(cx), "keep me");
    assert!(!notice(cx));

    // An ordinary file copy carries the path and the file name as text: the
    // name must not land in the message.
    paste(
        cx,
        ClipboardItem {
            entries: vec![
                ClipboardEntry::ExternalPaths(ExternalPaths([file.clone()].into_iter().collect())),
                ClipboardEntry::String("report.pdf".to_string().into()),
            ],
        },
    );
    assert_eq!(written(cx), "keep me");
    assert!(notice(cx));

    // A clipboard holding the file's bytes as text is refused as well.
    paste(
        cx,
        ClipboardItem {
            entries: vec![
                ClipboardEntry::ExternalPaths(ExternalPaths([file.clone()].into_iter().collect())),
                ClipboardEntry::String("%PDF-1.7 bytes".to_string().into()),
            ],
        },
    );
    assert_eq!(written(cx), "keep me");
    assert!(notice(cx));

    // A copied picture is refused too.
    paste(
        cx,
        ClipboardItem {
            entries: vec![ClipboardEntry::Image(Image::from_bytes(
                ImageFormat::Png,
                vec![1, 2, 3],
            ))],
        },
    );
    assert_eq!(written(cx), "keep me");
    assert!(notice(cx));

    // Plain text still pastes, and the notice goes away.
    paste(cx, ClipboardItem::new_string(" and more".into()));
    assert_eq!(written(cx), "keep me and more");
    assert!(!notice(cx));
    let _ = std::fs::remove_dir_all(&dir);
}

mod navigation {
    use std::sync::Arc;

    use futures::channel::mpsc::UnboundedSender;
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{
        AppContext as _, Entity, SharedString, TestAppContext, VisualTestContext, component::Root,
        px, size,
    };
    use koushi_gpui_bridge::{
        Bridge, BridgeMsg,
        protocol::TimelineKind,
        state::{
            AppState, MainTimelineAnchor, RoomSummary, SavedMessageItem, SavedMessagesLoadState,
            SessionInfo, SessionState, SpaceSummary,
        },
    };
    use koushi_gpui_client::{app::KoushiApp, shortcuts::Command, store::Store};

    const SPACE_A: &str = "!space-a:example.invalid";
    const SPACE_B: &str = "!space-b:example.invalid";
    const ROOM_HOME: &str = "!room-home:example.invalid";
    const ROOM_A1: &str = "!room-a1:example.invalid";
    const ROOM_A2: &str = "!room-a2:example.invalid";
    const ROOM_B1: &str = "!room-b1:example.invalid";
    const SAVED_EVENT: &str = "$saved1:example.invalid";
    const NARROW: f32 = 800.;
    const WIDE: f32 = 1280.;

    fn room_summary(room_id: &str, name: &str, parent_spaces: &[&str]) -> RoomSummary {
        serde_json::from_value(serde_json::json!({
            "room_id": room_id,
            "display_name": name,
            "display_label": name,
            "is_dm": false,
            "unread_count": 0,
            "notification_count": 0,
            "highlight_count": 0,
            "parent_space_ids": parent_spaces,
            "recency_stamp": 1_700_000_000_000u64,
        }))
        .unwrap()
    }

    fn space_summary(space_id: &str, name: &str, children: &[&str]) -> SpaceSummary {
        serde_json::from_value(serde_json::json!({
            "space_id": space_id,
            "display_name": name,
            "avatar": null,
            "child_room_ids": children,
        }))
        .unwrap()
    }

    fn workspace_state(space: Option<&str>, room: Option<&str>) -> AppState {
        let mut state = AppState::default();
        state.session = SessionState::Ready(SessionInfo {
            homeserver: "http://127.0.0.1:1".into(),
            user_id: "@me:example.invalid".into(),
            device_id: "DEVICE".into(),
            authentication_method: Default::default(),
        });
        state.spaces = vec![
            space_summary(SPACE_A, "Space A", &[ROOM_A1, ROOM_A2]),
            space_summary(SPACE_B, "Space B", &[ROOM_B1]),
        ];
        state.rooms = vec![
            room_summary(ROOM_HOME, "Home Room", &[]),
            room_summary(ROOM_A1, "Room A1", &[SPACE_A]),
            room_summary(ROOM_A2, "Room A2", &[SPACE_A]),
            room_summary(ROOM_B1, "Room B1", &[SPACE_B]),
        ]
        .into();
        state.navigation.active_space_id = space.map(str::to_owned);
        state.navigation.active_room_id = room.map(str::to_owned);
        state.saved_messages.load = SavedMessagesLoadState::Loaded;
        state.saved_messages.items = vec![SavedMessageItem {
            room_id: ROOM_B1.into(),
            event_id: SAVED_EVENT.into(),
            ts: 1_700_000_000_000,
        }];
        state
    }

    struct Harness<'a> {
        app: Entity<KoushiApp>,
        store: Entity<Store>,
        states: UnboundedSender<BridgeMsg>,
        vcx: &'a mut VisualTestContext,
    }

    impl<'a> Harness<'a> {
        fn open(cx: &'a mut TestAppContext, tag: &str, width: f32, initial: AppState) -> Self {
            cx.update(gpui_kit::init);
            cx.executor().allow_parking();
            let dir =
                std::env::temp_dir().join(format!("koushi-gpui-nav-{tag}-{}", std::process::id()));
            let (bridge, rx) = Bridge::start(dir).unwrap();
            drop(rx);
            let (states, msgs) = futures::channel::mpsc::unbounded();
            let store = cx.new(|cx| Store::new(bridge, msgs, cx));
            let mut app = None;
            let (_root, vcx) = cx.add_window_view(|window, cx| {
                let view = cx.new(|cx| KoushiApp::new(store.clone(), None, window, cx));
                app = Some(view.clone());
                Root::new(view, window, cx)
            });
            vcx.simulate_resize(size(px(width), px(700.)));
            let mut this = Self {
                app: app.unwrap(),
                store,
                states,
                vcx,
            };
            this.push(initial);
            let actual = this.vcx.update(|window, _| window.viewport_size().width);
            assert_eq!(actual, px(width));
            this
        }

        fn settle(&mut self) {
            for _ in 0..4 {
                self.vcx.run_until_parked();
                self.vcx.update(|window, cx| window.draw(cx).clear(cx));
            }
        }

        fn push(&mut self, state: AppState) {
            self.states
                .unbounded_send(BridgeMsg::State(Arc::new(state)))
                .unwrap();
            self.settle();
        }

        fn click(&mut self, id: impl Into<SharedString>) {
            let id = id.into();
            self.vcx.update(|window, cx| window.click(id, cx));
            self.settle();
        }

        fn resize(&mut self, width: f32) {
            self.vcx.simulate_resize(size(px(width), px(700.)));
            self.settle();
            let actual = self.vcx.update(|window, _| window.viewport_size().width);
            assert_eq!(actual, px(width));
        }

        fn run_command(&mut self, command: Command) {
            let app = self.app.clone();
            self.vcx.update(|window, cx| {
                app.update(cx, |app, cx| app.run_command(command, window, cx));
            });
            self.settle();
        }

        fn shown(&mut self, id: &'static str) -> bool {
            self.vcx.update(|window, _| window.try_find(id).is_some())
        }

        fn selected(&mut self, id: impl Into<SharedString>) -> Option<bool> {
            let id = id.into();
            self.vcx.update(|window, _| window.find(id).selected())
        }

        fn panel_open(&mut self) -> bool {
            self.app.read_with(self.vcx, |app, _| app.panel_open())
        }

        fn open_panel(&mut self, panel: koushi_gpui_client::panels::Panel) {
            let app = self.app.clone();
            self.vcx.update(|window, cx| {
                app.update(cx, |app, cx| app.open_panel(panel, window, cx));
            });
            self.settle();
        }

        fn resize_to(&mut self, width: f32, height: f32) {
            self.vcx.simulate_resize(size(px(width), px(height)));
            self.settle();
        }

        fn texts(&mut self) -> Vec<String> {
            use gpui_kit::base::test_support::texts;
            self.vcx.update(|window, _| {
                texts(window)
                    .iter()
                    .map(|line| line.text().to_string())
                    .collect()
            })
        }

        fn dispatched(&self) -> Vec<koushi_gpui_client::store::DispatchedCommand> {
            self.store
                .read_with(self.vcx, |store, _| store.dispatched_commands().to_vec())
        }

        fn clear_dispatched(&mut self) {
            self.store
                .update(self.vcx, |store, _| store.clear_dispatched_commands());
        }
    }

    fn space_tile(space_id: &str) -> SharedString {
        SharedString::from(format!("space-{space_id}"))
    }

    fn room_row(room_id: &str) -> SharedString {
        SharedString::from(format!("room-rooms-{room_id}"))
    }

    fn check_saved_navigation(cx: &mut TestAppContext, tag: &str, width: f32) {
        let narrow = width < 960.;
        let mut h = Harness::open(
            cx,
            tag,
            width,
            workspace_state(Some(SPACE_A), Some(ROOM_A1)),
        );
        assert_eq!(h.selected(space_tile(SPACE_A)), Some(true));
        assert_eq!(h.selected("rail-saved"), Some(false));
        assert!(h.shown("room-people"));

        // 1. Saved open in Space A -> click Home.
        h.click("rail-saved");
        assert!(h.panel_open());
        assert!(h.shown("saved-refresh"));
        assert_eq!(h.selected("rail-saved"), Some(true));
        assert_eq!(h.selected(space_tile(SPACE_A)), Some(false));
        if narrow {
            assert!(!h.shown("room-people"), "panel covers the room when narrow");
        }

        h.click("space-home");
        h.push(workspace_state(None, Some(ROOM_HOME)));
        assert!(!h.panel_open(), "Saved closes when choosing Home ({tag})");
        assert!(!h.shown("saved-refresh"));
        assert!(h.shown("room-people"), "Home room is shown ({tag})");
        assert_eq!(h.selected("space-home"), Some(true));
        assert_eq!(h.selected("rail-saved"), Some(false));
        assert_eq!(h.selected(space_tile(SPACE_A)), Some(false));

        // 2. Saved open on Home -> click Space A.
        h.click("rail-saved");
        assert!(h.panel_open());
        assert_eq!(h.selected("rail-saved"), Some(true));
        assert_eq!(h.selected("space-home"), Some(false));

        h.click(space_tile(SPACE_A));
        h.push(workspace_state(Some(SPACE_A), Some(ROOM_A1)));
        assert!(
            !h.panel_open(),
            "Saved closes when choosing a space ({tag})"
        );
        assert!(h.shown("room-people"), "Space A room is shown ({tag})");
        assert_eq!(h.selected(space_tile(SPACE_A)), Some(true));
        assert_eq!(h.selected("rail-saved"), Some(false));
        assert_eq!(h.selected("space-home"), Some(false));

        // 3. Saved open in Space A -> click Space A again (already active, no Core state change).
        h.click("rail-saved");
        assert!(h.panel_open());
        assert_eq!(h.selected("rail-saved"), Some(true));
        assert_eq!(h.selected(space_tile(SPACE_A)), Some(false));

        h.click(space_tile(SPACE_A));
        assert!(
            !h.panel_open(),
            "Saved closes when choosing the already-active space ({tag})"
        );
        assert!(
            h.shown("room-people"),
            "Space A room is shown again ({tag})"
        );
        assert_eq!(h.selected(space_tile(SPACE_A)), Some(true));
        assert_eq!(h.selected("rail-saved"), Some(false));

        // 4. Saved open in Space A -> choose another room in the sidebar.
        h.click("rail-saved");
        assert!(h.panel_open());
        assert_eq!(h.selected("rail-saved"), Some(true));

        h.click(room_row(ROOM_A2));
        h.push(workspace_state(Some(SPACE_A), Some(ROOM_A2)));
        assert!(!h.panel_open(), "Saved closes when choosing a room ({tag})");
        assert!(h.shown("room-people"), "chosen room is shown ({tag})");
        assert_eq!(h.selected(space_tile(SPACE_A)), Some(true));
        assert_eq!(h.selected("rail-saved"), Some(false));

        // 5. Saved open in Space A -> choose the already-active room (no Core state change).
        h.click("rail-saved");
        assert!(h.panel_open());
        h.click(room_row(ROOM_A2));
        assert!(
            !h.panel_open(),
            "Saved closes when choosing the already-active room ({tag})"
        );
        assert!(h.shown("room-people"));
        assert_eq!(h.selected(space_tile(SPACE_A)), Some(true));
        assert_eq!(h.selected("rail-saved"), Some(false));
    }

    #[gpui::test]
    fn saved_messages_closes_on_navigation_in_narrow_window(cx: &mut TestAppContext) {
        check_saved_navigation(cx, "saved-narrow", NARROW);
    }

    #[gpui::test]
    fn saved_messages_closes_on_navigation_in_wide_window(cx: &mut TestAppContext) {
        check_saved_navigation(cx, "saved-wide", WIDE);
    }

    fn check_header_panel_navigation_narrow(
        cx: &mut TestAppContext,
        tag: &str,
        button_id: &'static str,
    ) {
        let mut h = Harness::open(
            cx,
            tag,
            NARROW,
            workspace_state(Some(SPACE_A), Some(ROOM_A1)),
        );

        // Open panel in Space A -> choose Home.
        h.click(button_id);
        assert!(h.panel_open(), "{button_id} opened ({tag})");
        assert!(!h.shown("room-people"), "panel covers room when narrow");
        h.click("space-home");
        h.push(workspace_state(None, Some(ROOM_HOME)));
        assert!(!h.panel_open(), "{button_id} closes when choosing Home");
        assert!(h.shown("room-people"));
        assert_eq!(h.selected("space-home"), Some(true));

        // Open panel on Home -> choose Space A.
        h.click(button_id);
        assert!(h.panel_open(), "{button_id} opened on Home ({tag})");
        assert!(!h.shown("room-people"));
        h.click(space_tile(SPACE_A));
        h.push(workspace_state(Some(SPACE_A), Some(ROOM_A1)));
        assert!(!h.panel_open(), "{button_id} closes when choosing a space");
        assert!(h.shown("room-people"));
        assert_eq!(h.selected(space_tile(SPACE_A)), Some(true));

        // Open panel in Space A -> choose already-active Space A (no Core state change).
        h.click(button_id);
        assert!(h.panel_open());
        assert!(!h.shown("room-people"));
        h.click(space_tile(SPACE_A));
        assert!(
            !h.panel_open(),
            "{button_id} closes when choosing the active space"
        );
        assert!(h.shown("room-people"));
        assert_eq!(h.selected(space_tile(SPACE_A)), Some(true));

        // Open panel in Space A -> choose a room in the sidebar.
        h.click(button_id);
        assert!(h.panel_open());
        assert!(!h.shown("room-people"));
        h.click(room_row(ROOM_A2));
        h.push(workspace_state(Some(SPACE_A), Some(ROOM_A2)));
        assert!(!h.panel_open(), "{button_id} closes when choosing a room");
        assert!(h.shown("room-people"));
        assert_eq!(h.selected(space_tile(SPACE_A)), Some(true));
    }

    #[gpui::test]
    fn scheduled_messages_closes_on_navigation_in_narrow_window(cx: &mut TestAppContext) {
        check_header_panel_navigation_narrow(cx, "sched-narrow", "header-scheduled");
    }

    #[gpui::test]
    fn scope_threads_list_closes_on_navigation_in_narrow_window(cx: &mut TestAppContext) {
        check_header_panel_navigation_narrow(cx, "threads-narrow", "header-threads");
    }

    #[gpui::test]
    fn space_threads_list_stays_open_for_same_space_rooms_in_wide_window(cx: &mut TestAppContext) {
        let mut h = Harness::open(
            cx,
            "threads-space-wide",
            WIDE,
            workspace_state(Some(SPACE_A), Some(ROOM_A1)),
        );

        // Open Space A's Threads list from the sidebar header.
        h.click("header-threads");
        assert!(h.panel_open(), "Space A threads list opened");
        assert!(h.shown("close-panel"));
        assert!(
            h.shown("room-people"),
            "panel sits beside the room when wide"
        );

        // Selecting another room in the same space keeps the space-scoped Threads list open.
        h.click(room_row(ROOM_A2));
        h.push(workspace_state(Some(SPACE_A), Some(ROOM_A2)));
        assert!(
            h.panel_open(),
            "Space A threads list stays open beside another room in Space A"
        );
        assert!(h.shown("close-panel"));
        assert!(h.shown("room-people"));
        assert_eq!(h.selected(space_tile(SPACE_A)), Some(true));
        let kind = h.app.read_with(h.vcx, |app, cx| {
            app.room_timeline()
                .expect("Room A2 timeline is open")
                .read(cx)
                .key()
                .kind
                .clone()
        });
        assert_eq!(
            kind,
            TimelineKind::Room {
                room_id: ROOM_A2.into(),
            }
        );

        // Clicking the already-active space keeps it open too.
        h.click(space_tile(SPACE_A));
        assert!(
            h.panel_open(),
            "Space A threads list stays open when clicking Space A"
        );

        // Leaving Space A for another space closes Space A's Threads list.
        h.click(space_tile(SPACE_B));
        h.push(workspace_state(Some(SPACE_B), Some(ROOM_B1)));
        assert!(
            !h.panel_open(),
            "Space A threads list closes when moving to Space B"
        );
        assert!(h.shown("room-people"));
        assert_eq!(h.selected(space_tile(SPACE_B)), Some(true));

        // Open Space B's Threads list, then leave for Home -> closes.
        h.click("header-threads");
        assert!(h.panel_open(), "Space B threads list opened");
        h.click("space-home");
        h.push(workspace_state(None, Some(ROOM_HOME)));
        assert!(
            !h.panel_open(),
            "Space B threads list closes when moving to Home"
        );
        assert!(h.shown("room-people"));
        assert_eq!(h.selected("space-home"), Some(true));
    }

    #[gpui::test]
    fn space_threads_list_closes_on_visited_back_after_narrow_resize(cx: &mut TestAppContext) {
        let mut h = Harness::open(
            cx,
            "threads-visited-back-narrow",
            WIDE,
            workspace_state(Some(SPACE_A), Some(ROOM_A1)),
        );

        // Wide window: open Space A's Threads list beside Room A1.
        h.click("header-threads");
        assert!(h.panel_open(), "Space A threads list opened");
        assert!(h.shown("close-panel"));
        assert!(
            h.shown("room-people"),
            "panel sits beside the room when wide"
        );

        // Select Room A2 in Space A; wide window keeps Space A's Threads list open.
        h.click(room_row(ROOM_A2));
        h.push(workspace_state(Some(SPACE_A), Some(ROOM_A2)));
        assert!(
            h.panel_open(),
            "Space A threads list stays open beside A2 when wide"
        );
        assert!(h.shown("room-people"));

        // Resize to narrow: the panel now covers A2 and survives unchanged state updates.
        h.resize(NARROW);
        assert!(h.panel_open(), "panel stays open on resize to narrow");
        assert!(h.shown("close-panel"));
        assert!(
            !h.shown("room-people"),
            "panel covers A2 after narrow resize"
        );
        h.push(workspace_state(Some(SPACE_A), Some(ROOM_A2)));
        assert!(
            h.panel_open(),
            "unrelated state update on A2 does not close the panel"
        );
        assert!(!h.shown("room-people"));

        // Visited Back to A1 closes the covering panel and shows A1.
        h.run_command(Command::VisitedBack);
        h.push(workspace_state(Some(SPACE_A), Some(ROOM_A1)));
        assert!(
            !h.panel_open(),
            "Space A threads list closes on Visited Back to A1 in narrow window"
        );
        assert!(!h.shown("close-panel"));
        assert!(
            h.shown("room-people"),
            "Room A1 is visible after Visited Back"
        );
        assert_eq!(h.selected(space_tile(SPACE_A)), Some(true));
        let kind = h.app.read_with(h.vcx, |app, cx| {
            app.room_timeline()
                .expect("Room A1 timeline is open")
                .read(cx)
                .key()
                .kind
                .clone()
        });
        assert_eq!(
            kind,
            TimelineKind::Room {
                room_id: ROOM_A1.into(),
            }
        );
    }

    #[gpui::test]
    fn space_threads_list_closes_on_narrow_state_move_back_to_opening_room(
        cx: &mut TestAppContext,
    ) {
        let mut h = Harness::open(
            cx,
            "threads-state-move-narrow",
            WIDE,
            workspace_state(Some(SPACE_A), Some(ROOM_A1)),
        );

        // Wide window: open Space A's Threads list beside Room A1, then move to Room A2.
        h.click("header-threads");
        assert!(h.panel_open());
        h.click(room_row(ROOM_A2));
        h.push(workspace_state(Some(SPACE_A), Some(ROOM_A2)));
        assert!(h.panel_open());

        // Resize to narrow and deliver a state-driven move back to A1 (bypassing return_to_room).
        h.resize(NARROW);
        assert!(h.panel_open());
        assert!(!h.shown("room-people"));
        h.push(workspace_state(Some(SPACE_A), Some(ROOM_A2)));
        assert!(h.panel_open());

        h.push(workspace_state(Some(SPACE_A), Some(ROOM_A1)));
        assert!(
            !h.panel_open(),
            "panel closes when narrow state navigation moves from A2 back to A1"
        );
        assert!(!h.shown("close-panel"));
        assert!(h.shown("room-people"));
        let kind = h.app.read_with(h.vcx, |app, cx| {
            app.room_timeline()
                .expect("Room A1 timeline is open")
                .read(cx)
                .key()
                .kind
                .clone()
        });
        assert_eq!(
            kind,
            TimelineKind::Room {
                room_id: ROOM_A1.into(),
            }
        );
    }

    fn check_opening_saved_message(cx: &mut TestAppContext, tag: &str, width: f32) {
        let mut h = Harness::open(cx, tag, width, workspace_state(None, Some(ROOM_HOME)));
        h.click("rail-saved");
        assert!(h.panel_open());
        assert!(h.shown("saved-refresh"));

        h.click(SharedString::from(format!("saved-{SAVED_EVENT}")));

        // Confirm `jump` dispatched `NavigateToEvent` ("open the message").
        let jumped = h.store.read_with(h.vcx, |store, _| {
            store.has_watched_action("open the message")
        });
        assert!(
            jumped,
            "clicking a saved message dispatches NavigateToEvent ({tag})"
        );

        if width < 960. {
            assert!(
                !h.panel_open(),
                "Saved closes immediately on narrow window when opening a saved message"
            );
        }

        // Core navigates to the saved message's room and anchors it.
        let mut target = workspace_state(Some(SPACE_B), Some(ROOM_B1));
        target.navigation.main_timeline_anchor = Some(MainTimelineAnchor {
            event_id: SAVED_EVENT.into(),
        });
        h.push(target);

        assert!(h.shown("room-people"), "target room is shown ({tag})");
        assert!(
            !h.panel_open(),
            "Saved panel is closed after reaching target room ({tag})"
        );
        assert_eq!(h.selected(space_tile(SPACE_B)), Some(true));
        assert_eq!(h.selected("rail-saved"), Some(false));
        let kind = h.app.read_with(h.vcx, |app, cx| {
            app.room_timeline()
                .expect("target room timeline is open")
                .read(cx)
                .key()
                .kind
                .clone()
        });
        assert_eq!(
            kind,
            TimelineKind::Focused {
                room_id: ROOM_B1.into(),
                event_id: SAVED_EVENT.into(),
            }
        );
    }

    #[gpui::test]
    fn opening_a_saved_message_leads_to_that_message_in_narrow_window(cx: &mut TestAppContext) {
        check_opening_saved_message(cx, "open-saved-narrow", NARROW);
    }

    #[gpui::test]
    fn opening_a_saved_message_leads_to_that_message_in_wide_window(cx: &mut TestAppContext) {
        check_opening_saved_message(cx, "open-saved-wide", WIDE);
    }

    fn invite_workflow_state(room_id: &str, query: &str) -> AppState {
        use koushi_gpui_bridge::state::{
            InviteHistoryPolicy, InviteHistoryReadiness, InviteScopeSelection,
            InviteSelectedTarget, RoomHistoryVisibility, RoomSettingsSnapshot,
        };
        let mut state = workspace_state(Some(SPACE_A), Some(room_id));
        state.room_management.selected_room_id = Some(room_id.into());
        state.room_management.settings = Some(
            serde_json::from_value::<RoomSettingsSnapshot>(serde_json::json!({
                "room_id": room_id,
                "name": "Room A1",
                "topic": "Topic",
                "avatar_url": null,
                "join_rule": "invite",
                "history_visibility": "shared",
                "permissions": {
                    "can_edit_settings": true,
                    "can_change_join_rule": true,
                    "can_change_topic": true,
                    "can_edit_roles": false,
                    "can_invite": true,
                    "can_kick": false,
                    "can_ban": false,
                    "can_unban": false,
                },
                "members": [],
            }))
            .unwrap(),
        );
        state.invite_workflow.query.room_id = Some(room_id.into());
        state.invite_workflow.query.query = query.into();
        state.invite_workflow.selected_scope = Some(InviteScopeSelection::RoomOnly);
        state.invite_workflow.selected_targets = vec![InviteSelectedTarget {
            user_id: "@alice:example.invalid".into(),
            display_label: "Alice".into(),
            avatar: None,
        }];
        state.invite_workflow.history_policy = Some(InviteHistoryPolicy {
            current_visibility: RoomHistoryVisibility::Shared,
            encrypted: true,
            can_edit: true,
            readiness: InviteHistoryReadiness::Ready,
        });
        state
    }

    #[gpui::test]
    fn invite_history_change_reopening_room_info_and_return_preserve_workflow(
        cx: &mut TestAppContext,
    ) {
        use koushi_gpui_client::{panels::Panel, store::DispatchedCommand};
        const QUERY: &str = "search-term-keep";

        let mut h = Harness::open(
            cx,
            "invite-reopen-room-info",
            WIDE,
            invite_workflow_state(ROOM_A1, QUERY),
        );
        // Make the window tall enough that Room Info's Return to invite button is laid out.
        h.resize_to(WIDE, 4000.);
        h.clear_dispatched();

        // Open the invite dialog and navigate to Room Info via the history "change" link.
        h.open_panel(Panel::Invite {
            room_id: ROOM_A1.into(),
        });
        assert!(h.shown("invite-send"));
        assert!(h.shown("invite-history-change"));
        h.clear_dispatched();

        h.click("invite-history-change");
        assert!(!h.shown("invite-send"), "invite dialog closed on change");
        assert!(h.shown("info-people"), "Room Info opened");
        assert!(h.shown("return-to-invite"), "Return to invite is shown");
        assert!(
            !h.dispatched()
                .contains(&DispatchedCommand::CloseInviteWorkflow),
            "clicking history change must keep invite workflow open: {:?}",
            h.dispatched()
        );

        // Re-opening Room Info for the same room via open_panel (menu / sidebar) must not close the workflow.
        h.open_panel(Panel::RoomInfo {
            room_id: ROOM_A1.into(),
        });
        assert!(h.shown("info-people"));
        assert!(h.shown("return-to-invite"));
        assert!(
            !h.dispatched()
                .contains(&DispatchedCommand::CloseInviteWorkflow),
            "re-opening Room Info via open_panel closed the invite workflow: {:?}",
            h.dispatched()
        );

        // Clicking the room header access pill must also keep the workflow open.
        assert!(h.shown("room-access"), "room access pill is shown");
        h.click("room-access");
        assert!(h.shown("return-to-invite"));
        assert!(
            !h.dispatched()
                .contains(&DispatchedCommand::CloseInviteWorkflow),
            "clicking access pill closed the invite workflow: {:?}",
            h.dispatched()
        );

        // Clicking Return to invite reloads room settings, closes Room Info without CloseInviteWorkflow,
        // and re-opens InviteDialog with the kept query and selected target.
        h.clear_dispatched();
        h.click("return-to-invite");
        assert!(!h.panel_open(), "Room Info closed on Return to invite");
        assert!(h.shown("invite-send"), "InviteDialog reopened");
        assert!(
            h.shown("sel-@alice:example.invalid"),
            "selected target chip is preserved"
        );
        let shown_texts = h.texts();
        assert!(
            shown_texts.iter().any(|text| text == QUERY),
            "search query {QUERY:?} was not restored in {shown_texts:?}"
        );
        let cmds = h.dispatched();
        assert!(
            !cmds.contains(&DispatchedCommand::CloseInviteWorkflow),
            "Return to invite must not send CloseInviteWorkflow: {cmds:?}"
        );
        assert!(
            cmds.contains(&DispatchedCommand::LoadRoomSettings {
                room_id: ROOM_A1.into(),
            }),
            "Return to invite should dispatch LoadRoomSettings: {cmds:?}"
        );
        assert!(
            cmds.contains(&DispatchedCommand::OpenInviteWorkflow {
                room_id: ROOM_A1.into(),
            }),
            "Return to invite should dispatch OpenInviteWorkflow: {cmds:?}"
        );
    }

    #[gpui::test]
    fn invite_people_from_room_info_preserves_same_room_workflow_and_plain_close_ends_it(
        cx: &mut TestAppContext,
    ) {
        use koushi_gpui_client::{i18n::t, panels::Panel, store::DispatchedCommand};
        const QUERY: &str = "search-term-menu";

        let mut h = Harness::open(
            cx,
            "invite-same-room-and-plain-close",
            WIDE,
            invite_workflow_state(ROOM_A1, QUERY),
        );
        h.resize_to(WIDE, 4000.);

        // Open InviteDialog and move to Room Info via "change".
        h.open_panel(Panel::Invite {
            room_id: ROOM_A1.into(),
        });
        h.click("invite-history-change");
        assert!(h.shown("info-people"));
        assert!(h.shown("return-to-invite"));
        h.clear_dispatched();

        // Choosing "Invite people" from the room menu for the same room must keep the workflow
        // (no CloseInviteWorkflow) and restore the search query and selected people.
        h.open_panel(Panel::Invite {
            room_id: ROOM_A1.into(),
        });
        assert!(h.shown("invite-send"), "InviteDialog opened from room menu");
        assert!(
            h.shown("sel-@alice:example.invalid"),
            "selected target is still present"
        );
        let shown_texts = h.texts();
        assert!(
            shown_texts.iter().any(|text| text == QUERY),
            "kept query {QUERY:?} missing from InviteDialog: {shown_texts:?}"
        );
        let cmds = h.dispatched();
        assert!(
            !cmds.contains(&DispatchedCommand::CloseInviteWorkflow),
            "same-room Invite people from Room Info must not send CloseInviteWorkflow: {cmds:?}"
        );

        // Return to Room Info via "change", then perform a plain close of Room Info.
        h.click("invite-history-change");
        assert!(h.shown("info-people"));
        h.clear_dispatched();

        h.click("close-panel");
        assert!(!h.panel_open(), "Room Info closed");
        let close_count = h
            .dispatched()
            .iter()
            .filter(|cmd| **cmd == DispatchedCommand::CloseInviteWorkflow)
            .count();
        assert_eq!(
            close_count,
            1,
            "plain close of Room Info must send CloseInviteWorkflow once: {:?}",
            h.dispatched()
        );

        // Re-opening Invite immediately (even before Core publishes a cleared snapshot)
        // must NOT prefill the stale search text since the workflow was closed.
        h.clear_dispatched();
        h.open_panel(Panel::Invite {
            room_id: ROOM_A1.into(),
        });
        assert!(h.shown("invite-send"));
        let texts_after_close = h.texts();
        assert!(
            !texts_after_close.iter().any(|text| text == QUERY),
            "stale query {QUERY:?} was prefilled after plain close: {texts_after_close:?}"
        );
        assert!(
            !texts_after_close
                .iter()
                .any(|text| text == t("dialog.inviteNoResults").as_ref()),
            "stale 'no results' shown after plain close: {texts_after_close:?}"
        );
    }

    #[gpui::test]
    fn replacing_room_info_with_different_room_invite_closes_previous_workflow_first(
        cx: &mut TestAppContext,
    ) {
        use koushi_gpui_client::{panels::Panel, store::DispatchedCommand};
        const QUERY: &str = "search-term-other";

        let mut h = Harness::open(
            cx,
            "invite-other-room-closes",
            WIDE,
            invite_workflow_state(ROOM_A1, QUERY),
        );
        h.resize_to(WIDE, 4000.);

        h.open_panel(Panel::RoomInfo {
            room_id: ROOM_A1.into(),
        });
        assert!(h.shown("return-to-invite"));
        h.clear_dispatched();

        // Opening Invite for a different room must close ROOM_A1's workflow before opening ROOM_A2's.
        h.open_panel(Panel::Invite {
            room_id: ROOM_A2.into(),
        });
        assert!(h.shown("invite-send"));
        let cmds = h.dispatched();
        let close_idx = cmds
            .iter()
            .position(|cmd| *cmd == DispatchedCommand::CloseInviteWorkflow)
            .unwrap_or_else(|| panic!("expected CloseInviteWorkflow in {cmds:?}"));
        let open_idx = cmds
            .iter()
            .position(|cmd| {
                *cmd == DispatchedCommand::OpenInviteWorkflow {
                    room_id: ROOM_A2.into(),
                }
            })
            .unwrap_or_else(|| panic!("expected OpenInviteWorkflow for ROOM_A2 in {cmds:?}"));
        assert!(
            close_idx < open_idx,
            "CloseInviteWorkflow must precede OpenInviteWorkflow: {cmds:?}"
        );
        let shown_texts = h.texts();
        assert!(
            !shown_texts.iter().any(|text| text == QUERY),
            "other room invite must not prefill previous room query: {shown_texts:?}"
        );
    }
}

#[gpui::test]
fn member_panel_shows_contact_security_caveats_and_dehydrated_count(cx: &mut TestAppContext) {
    use gpui_kit::base::test_support::texts;
    use koushi_gpui_bridge::state::{
        ContactDeviceCounts, ContactDeviceSignature, ContactDevicesStatus,
        ContactIdentityVerification, ContactSecurityFailureKind, ContactSecurityLoadState,
        ContactSecuritySummary, ContactVerificationOffer, SessionAuthenticationMethod, SessionInfo,
        SessionState,
    };
    use koushi_gpui_client::{
        i18n::{t, tf},
        panels::member::MemberPanel,
    };

    let render_member = |cx: &mut TestAppContext, tag: &str, state: AppState| -> Vec<String> {
        cx.update(gpui_kit::init);
        cx.executor().allow_parking();
        let dir =
            std::env::temp_dir().join(format!("koushi-gpui-member-{tag}-{}", std::process::id()));
        let (bridge, rx) = Bridge::start(dir).unwrap();
        drop(rx);
        let msgs = futures::stream::iter(vec![BridgeMsg::State(Arc::new(state))]);
        let store = cx.new(|cx| Store::new(bridge, msgs, cx));
        let (_root, vcx) = cx.add_window_view(|window, cx| {
            let view = cx.new(|cx| {
                MemberPanel::new(
                    store.clone(),
                    "!room:example.invalid".into(),
                    "@alice:example.invalid".into(),
                    window,
                    cx,
                )
            });
            Root::new(view, window, cx)
        });
        for _ in 0..4 {
            vcx.run_until_parked();
            vcx.update(|window, cx| window.draw(cx).clear(cx));
        }
        vcx.update(|window, _| {
            texts(window)
                .iter()
                .map(|line| line.text().to_string())
                .collect()
        })
    };

    let mut failed_state = AppState::default();
    failed_state.session = SessionState::Ready(SessionInfo {
        homeserver: "https://example.invalid".into(),
        user_id: "@me:example.invalid".into(),
        device_id: "DEV".into(),
        authentication_method: SessionAuthenticationMethod::Password,
    });
    failed_state.contact_security.user_id = Some("@alice:example.invalid".into());
    failed_state.contact_security.load = ContactSecurityLoadState::Failed {
        request_id: 1,
        failure_kind: ContactSecurityFailureKind::Network,
    };
    let shown = render_member(cx, "security-failed", failed_state);
    let unavailable_explain = t("people.security.devicesUnavailableExplain");
    assert!(
        shown
            .iter()
            .any(|line| line == unavailable_explain.as_ref()),
        "{shown:?}"
    );

    let mut loaded_state = AppState::default();
    loaded_state.session = SessionState::Ready(SessionInfo {
        homeserver: "https://example.invalid".into(),
        user_id: "@me:example.invalid".into(),
        device_id: "DEV".into(),
        authentication_method: SessionAuthenticationMethod::Password,
    });
    loaded_state.contact_security.user_id = Some("@alice:example.invalid".into());
    loaded_state.contact_security.load = ContactSecurityLoadState::Loaded { request_id: 2 };
    loaded_state.contact_security.summary = Some(ContactSecuritySummary {
        devices: ContactDevicesStatus::AllOwnerSigned,
        device_counts: ContactDeviceCounts {
            total: 1,
            owner_signed: 1,
            not_owner_signed: 0,
            owner_signature_invalid: 0,
            excluded_dehydrated: 2,
        },
        device_signatures: vec![ContactDeviceSignature::OwnerSigned],
        identity: ContactIdentityVerification::VerifiedByYou,
        verification: ContactVerificationOffer::NotOffered,
    });
    let shown = render_member(cx, "security-loaded", loaded_state);
    let how = t("people.security.devicesHowItWorks");
    let dehydrated = tf("people.security.devicesDehydratedCount", &[("count", "2")]);
    assert!(shown.iter().any(|line| line == how.as_ref()), "{shown:?}");
    assert!(
        shown.iter().any(|line| line == dehydrated.as_ref()),
        "{shown:?}"
    );
}
