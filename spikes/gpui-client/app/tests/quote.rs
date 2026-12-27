//! A quote from a document reaches the composer of the thread of its message.

extern crate gpui_kit as gpui;

use std::sync::Arc;

use gpui_kit::{
    AppContext as _, Entity, TestAppContext, VisualTestContext, component::Root,
    test::TestQueryExt as _,
};
use koushi_gpui_bridge::{
    Bridge, BridgeMsg,
    state::{AppState, RoomSummary, SessionInfo, SessionState, ThreadOpenIntent, ThreadPaneState},
};
use koushi_gpui_client::{
    app::KoushiApp,
    panels::document::{QuoteReply, request_quote},
    store::Store,
};

const ROOM: &str = "!room:example.invalid";
const ROOT: &str = "$file:example.invalid";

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
    // Core has opened the thread of the file's message.
    state.thread = ThreadPaneState::Open {
        room_id: ROOM.into(),
        root_event_id: ROOT.into(),
        intent: ThreadOpenIntent::ExistingThread,
        is_subscribed: true,
        composer: Default::default(),
        staged_uploads: Vec::new(),
    };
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

#[gpui::test]
fn a_quote_lands_in_the_thread_composer(cx: &mut TestAppContext) {
    let (_app, vcx) = open(cx, "quote");
    vcx.update(|window, cx| {
        // The window registers the handler when it is built.
        assert!(request_quote(
            QuoteReply {
                room_id: ROOM.into(),
                file_event_id: ROOT.into(),
                thread_root_event_id: None,
                text: "> plan.md\n> Do the second thing.\n\n".into(),
            },
            window,
            cx,
        ));
    });
    settle(vcx);
    // The text sits in an input; the thread's, not the room's.
    let holding: Vec<_> = vcx.update(|window, _| {
        window
            .elements()
            .into_iter()
            .filter(|e| {
                e.value()
                    .is_some_and(|v| v.contains("Do the second thing."))
            })
            .map(|e| e.path().to_vec())
            .collect()
    });
    assert_eq!(holding.len(), 1, "one input holds the quote: {holding:?}");
}
