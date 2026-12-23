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
