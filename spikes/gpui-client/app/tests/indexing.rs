//! #2780: the local search-indexing controls of a room and of a Space. They
//! show the choice, the effective state and where it comes from, and a click
//! reaches Core as one command.

extern crate gpui_kit as gpui;

use std::{cell::RefCell, rc::Rc, sync::Arc, time::Duration};

use futures::{StreamExt as _, channel::mpsc::UnboundedSender, future::ready, stream};
use gpui_kit::{
    AppContext as _, Entity, IntoElement, ParentElement as _, Render, SharedString, Styled as _,
    Subscription, TestAppContext, VisualTestContext, Window,
    base::test_support::texts,
    component::{Root, scroll::ScrollableElement as _},
    div, px, size,
    test::TestWindowExt as _,
};
use koushi_gpui_bridge::{
    Bridge, BridgeMsg,
    protocol::{CoreFailure, RequestId},
    state::{
        AppState, LocalIndexingOverride, RoomPreference, RoomSummary, SessionInfo, SessionState,
        SpaceSummary,
    },
};
use koushi_gpui_client::{
    i18n::{t, tf},
    panels::{room_info::RoomInfoPanel, space_info::SpaceInfoPanel},
    store::{Store, StoreEvent},
};

const ROOM: &str = "!room:example.invalid";
const INNER: &str = "!inner:example.invalid";
const OUTER: &str = "!outer:example.invalid";

fn state(choices: &[(&str, LocalIndexingOverride)]) -> AppState {
    let space = |id: &str, name: &str, child: &str| -> SpaceSummary {
        serde_json::from_value(serde_json::json!({
            "space_id": id,
            "display_name": name,
            "avatar": null,
            "child_room_ids": [child],
        }))
        .unwrap()
    };
    let room: RoomSummary = serde_json::from_value(serde_json::json!({
        "room_id": ROOM,
        "display_name": "Room",
        "display_label": "Room",
        "is_dm": false,
        "unread_count": 0,
        "notification_count": 0,
        "highlight_count": 0,
        "parent_space_ids": [INNER],
        "recency_stamp": 1_700_000_000_000u64,
    }))
    .unwrap();
    let mut state = AppState::default();
    state.session = SessionState::Ready(SessionInfo {
        homeserver: "http://127.0.0.1:1".into(),
        user_id: "@me:example.invalid".into(),
        device_id: "DEVICE".into(),
        authentication_method: Default::default(),
    });
    state.spaces = vec![
        space(OUTER, "Outer Space", INNER),
        space(INNER, "Inner Space", ROOM),
    ];
    state.rooms = vec![room].into();
    for (id, choice) in choices {
        state.room_preferences.rooms.insert(
            (*id).to_owned(),
            RoomPreference {
                local_indexing: Some(*choice),
                ..Default::default()
            },
        );
    }
    state
}

struct Pane<V: Render>(Entity<V>);

impl<V: Render> Render for Pane<V> {
    fn render(&mut self, _: &mut Window, _: &mut gpui_kit::Context<Self>) -> impl IntoElement {
        div()
            .w(px(480.))
            .h(px(4000.))
            .overflow_y_scrollbar()
            .child(self.0.clone())
    }
}

struct Case<'a> {
    states: UnboundedSender<BridgeMsg>,
    /// Requests the signed-out Core behind the panel refused. A command that
    /// needs an account ends here, so this counts what a click really sent.
    refused: Rc<RefCell<Vec<RequestId>>>,
    vcx: &'a mut VisualTestContext,
    _events: Subscription,
}

impl<'a> Case<'a> {
    fn open<V: Render>(
        cx: &'a mut TestAppContext,
        tag: &str,
        initial: AppState,
        panel: impl FnOnce(Entity<Store>, &mut Window, &mut gpui_kit::Context<V>) -> V,
    ) -> Self {
        cx.update(gpui_kit::init);
        cx.executor().allow_parking();
        let dir =
            std::env::temp_dir().join(format!("koushi-gpui-indexing-{tag}-{}", std::process::id()));
        let (bridge, answers) = Bridge::start(dir).unwrap();
        let (states, injected) = futures::channel::mpsc::unbounded();
        // Core's own answers, and the test's state in place of Core's.
        let answers = answers.filter(|msg| ready(!matches!(msg, BridgeMsg::State(_))));
        let store = cx.new(|cx| Store::new(bridge, stream::select(answers, injected), cx));
        let refused = Rc::new(RefCell::new(Vec::new()));
        let seen = refused.clone();
        let events = cx.update(|cx| {
            cx.subscribe(&store, move |_, event: &StoreEvent, _| {
                if let StoreEvent::Failed {
                    request_id,
                    failure: CoreFailure::SessionRequired,
                } = event
                {
                    seen.borrow_mut().push(*request_id);
                }
            })
        });
        let (_root, vcx) = cx.add_window_view(|window, cx| {
            let view = cx.new(|cx| panel(store.clone(), window, cx));
            let pane = cx.new(|_| Pane(view));
            Root::new(pane, window, cx)
        });
        vcx.simulate_resize(size(px(480.), px(4000.)));
        let mut case = Self {
            states,
            refused,
            vcx,
            _events: events,
        };
        case.push(initial);
        case.wait_own_requests();
        case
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

    /// Waits until the requests the panel makes by itself are answered.
    fn wait_own_requests(&mut self) {
        let (mut count, mut quiet) = (0, 0);
        for _ in 0..500 {
            self.settle();
            let now = self.refused.borrow().len();
            quiet = if now == count { quiet + 1 } else { 0 };
            count = now;
            if count > 0 && quiet >= 15 {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("the panel's own requests were not answered");
    }

    fn wait_refused(&mut self, count: usize) {
        for _ in 0..500 {
            self.settle();
            if self.refused.borrow().len() >= count {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(self.refused.borrow().len(), count);
    }

    /// A click sends exactly one command.
    fn click_sends(&mut self, id: impl Into<SharedString>) {
        let before = self.refused.borrow().len();
        let id = id.into();
        self.vcx.update(|window, cx| window.click(id, cx));
        self.wait_refused(before + 1);
    }

    fn painted(&mut self, text: &str) -> bool {
        self.vcx
            .update(|window, _| texts(window).iter().any(|line| line.text() == text))
    }

    fn shows(&mut self, effective: &str, source: &str) {
        for other in ["indexing.effectiveEnabled", "indexing.effectiveDisabled"] {
            assert_eq!(self.painted(&t(other)), other == effective, "{other}");
        }
        assert!(self.painted(source), "{source}");
    }

    fn checked(&mut self, id: impl Into<SharedString>) -> bool {
        let id = id.into();
        self.vcx.update(|window, _| {
            let found = window.find(id);
            found.checked().or(found.selected()).unwrap_or(false)
        })
    }
}

#[gpui::test]
fn a_room_shows_its_choice_and_every_option_reaches_core(cx: &mut TestAppContext) {
    let mut case = Case::open(cx, "room", state(&[]), |store, window, cx| {
        RoomInfoPanel::new(store, ROOM.into(), window, cx)
    });
    let options = ["indexing.inherit", "indexing.allow", "indexing.disable"];
    let chosen = |case: &mut Case, expected: &str| {
        for option in options {
            assert_eq!(case.checked(t(option)), option == expected, "{option}");
        }
    };
    case.shows("indexing.effectiveEnabled", &t("indexing.accountDefault"));
    chosen(&mut case, "indexing.inherit");
    assert!(case.painted(&t("indexing.roomHelp")));

    // A click asks Core and shows nothing until Core's state says so.
    case.click_sends(t("indexing.disable"));
    case.shows("indexing.effectiveEnabled", &t("indexing.accountDefault"));
    chosen(&mut case, "indexing.inherit");
    case.push(state(&[(ROOM, LocalIndexingOverride::Disable)]));
    case.shows("indexing.effectiveDisabled", &t("indexing.explicitRoom"));
    chosen(&mut case, "indexing.disable");

    case.click_sends(t("indexing.inherit"));
    // Excluded by the outer of two nested Spaces, which the source names.
    case.push(state(&[(OUTER, LocalIndexingOverride::Disable)]));
    case.shows(
        "indexing.effectiveDisabled",
        &tf("indexing.inheritedFromSpace", &[("space", "Outer Space")]),
    );
    chosen(&mut case, "indexing.inherit");

    case.click_sends(t("indexing.allow"));
    case.push(state(&[
        (OUTER, LocalIndexingOverride::Disable),
        (ROOM, LocalIndexingOverride::Allow),
    ]));
    case.shows("indexing.effectiveEnabled", &t("indexing.explicitRoom"));
    chosen(&mut case, "indexing.allow");
}

#[gpui::test]
fn a_space_switch_follows_core_and_names_an_outer_space(cx: &mut TestAppContext) {
    const SWITCH: &str = "space-indexing-disabled";
    let mut case = Case::open(cx, "space", state(&[]), |store, window, cx| {
        SpaceInfoPanel::new(store, INNER.into(), window, cx)
    });
    case.shows("indexing.effectiveEnabled", &t("indexing.spaceDefaultHint"));
    assert!(!case.checked(SWITCH));

    case.click_sends(SWITCH);
    assert!(!case.checked(SWITCH), "the switch follows Core's state");
    case.push(state(&[(INNER, LocalIndexingOverride::Disable)]));
    case.shows(
        "indexing.effectiveDisabled",
        &t("indexing.spaceDisabledHint"),
    );
    assert!(case.checked(SWITCH));

    case.click_sends(SWITCH);
    case.push(state(&[(OUTER, LocalIndexingOverride::Disable)]));
    assert!(
        !case.checked(SWITCH),
        "its own choice is not the inherited one"
    );
    case.shows(
        "indexing.effectiveDisabled",
        &tf(
            "indexing.spaceInheritedFromSpace",
            &[("space", "Outer Space")],
        ),
    );
}
