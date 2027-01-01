//! The receipt strip is a preview. Hovering it opens Core's reader list.

use core::prelude::v1::test;
use std::{cell::RefCell, rc::Rc, sync::Arc, time::Duration};

use gpui_kit::{base::test_support::texts, component::Root, *};
use koushi_gpui_bridge::{
    Bridge, BridgeMsg,
    protocol::{
        AccountKey, RequestId, RuntimeConnectionId, TimelineEvent, TimelineGeneration,
        TimelineItemId, TimelineKey, view::ReceiptTimestamp,
    },
    state::{AppState, CatalogLocale},
};

use super::{People, ReaderRow, ReaderUpdate};
use crate::{
    media::MediaCache,
    store::{Store, StoreEvent},
    timeline_view::TimelineView,
};

struct Frame(Entity<TimelineView>);

impl Render for Frame {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().w(px(800.)).h(px(600.)).flex().child(self.0.clone())
    }
}

fn draw(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.draw(cx).clear(cx);
    });
}

fn ready(total: u64) -> ReaderUpdate {
    let rows = (1..=total)
        .map(|n| ReaderRow {
            user_id: format!("@member{n}:example.invalid"),
            display_label: format!("Member {n}"),
            original_display_label: format!("Member {n}"),
            initials: "M".into(),
            timestamp: ReceiptTimestamp::from_sdk(
                Some(1_700_000_000_000 - n * 60_000),
                CatalogLocale::En,
            ),
            avatar: None,
        })
        .collect();
    ReaderUpdate::Ready {
        start: 0,
        total,
        rows,
    }
}

#[gpui_kit::test]
fn hovering_plus_four_shows_all_five_readers_until_dismissed(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    cx.executor().allow_parking();
    let dir = tempfile::tempdir().unwrap();
    let (bridge, _) = Bridge::start(dir.path().to_owned()).unwrap();
    let key = TimelineKey::room(
        AccountKey("@me:example.invalid".into()),
        "!room:example.invalid",
    );
    let event_id = "$event:example.invalid";
    let mut state = AppState::default();
    let room = state
        .live_signals
        .rooms
        .entry(key.room_id().into())
        .or_default();
    let preview: Vec<_> = (1..=3)
        .map(|n| {
            serde_json::json!({
                "user_id": format!("@member{n}:example.invalid"),
                "display_name": format!("Member {n}"), "avatar": null, "timestamp_ms": null,
            })
        })
        .collect();
    room.receipts_by_event.insert(
        event_id.into(),
        serde_json::from_value(serde_json::json!({
            "readers": preview, "total_count": 5, "overflow_count": 2,
        }))
        .unwrap(),
    );
    let msgs = futures::stream::iter([BridgeMsg::State(Arc::new(state))]);
    let store = cx.new(|cx| Store::new(bridge, msgs, cx));
    cx.run_until_parked();
    let media = cx.new(|_| MediaCache::new(store.clone()));
    let timeline = cx.new(|cx| TimelineView::new(store.clone(), media, key.clone(), cx));
    let opened = Rc::new(RefCell::new(Vec::new()));
    let _observer = cx.update({
        let opened = opened.clone();
        move |cx| {
            cx.observe_new::<People>(move |people, _, cx| {
                // There is no signed-in account. Replace only the delivery task
                // with a synthetic Core window once the view has subscribed.
                assert!(people.reader.is_some());
                people._task = None;
                people.apply(ready(5), cx);
                opened.borrow_mut().push(cx.weak_entity());
            })
        }
    });
    let (_, cx) = cx.add_window_view(|window, cx| {
        let frame = cx.new(|_| Frame(timeline));
        Root::new(frame, window, cx)
    });
    cx.update(|_, cx| {
        store.update(cx, |_, cx| {
            cx.emit(StoreEvent::Timeline(TimelineEvent::InitialItems {
                request_id: Some(RequestId {
                    connection_id: RuntimeConnectionId(1),
                    sequence: 1,
                }),
                cause_request_id: None,
                key,
                actor_generation: 1,
                generation: TimelineGeneration(1),
                items: vec![
                    serde_json::from_value(serde_json::json!({
                        "id": TimelineItemId::Event { event_id: event_id.into() },
                        "sender": "@sender:example.invalid", "body": "Message",
                        "timestamp_ms": 1_700_000_000_000u64, "in_reply_to_event_id": null,
                    }))
                    .unwrap(),
                ],
            }));
        })
    });
    draw(cx);
    assert!(opened.borrow().is_empty());
    let badge = cx.update(|window, _| {
        texts(window)
            .into_iter()
            .find(|line| line.visible() && line.text() == "+4")
            .expect("compact badge")
            .bounds()
            .center()
    });
    cx.simulate_mouse_move(badge, None, Modifiers::default());
    cx.executor().advance_clock(Duration::from_secs(1));
    draw(cx);
    // Paint the window delivered after the first frame of the card.
    draw(cx);
    let painted = cx.update(|window, _| texts(window));
    let names: Vec<_> = painted
        .iter()
        .filter(|line| line.visible() && line.text().starts_with("Member "))
        .map(|line| line.text())
        .collect();
    assert_eq!(
        names,
        ["Member 1", "Member 2", "Member 3", "Member 4", "Member 5"]
    );
    assert_eq!(
        opened.borrow().len(),
        1,
        "redrawing must keep the same subscription"
    );
    let view = opened.borrow()[0].clone();
    // A live update grows the same list past the height of the card.
    cx.update(|_, cx| {
        view.update(cx, |people, cx| people.apply(ready(25), cx))
            .unwrap()
    });
    draw(cx);
    let last_visible = |cx: &mut VisualTestContext| {
        cx.update(|window, _| {
            texts(window)
                .iter()
                .any(|line| line.visible() && line.text() == "Member 25")
        })
    };
    assert!(!last_visible(cx));
    let position = cx.debug_bounds("reader-person:Member 3").unwrap().center();
    cx.simulate_mouse_move(position, None, Modifiers::default());
    cx.simulate_event(ScrollEvent {
        position,
        delta: ScrollDelta::Pixels(point(px(0.), px(-1000.))),
        ..Default::default()
    });
    cx.executor().advance_clock(Duration::from_secs(1));
    draw(cx);
    assert!(
        last_visible(cx),
        "the last reader must be reachable by scrolling"
    );
    cx.simulate_mouse_move(point(px(2.), px(2.)), None, Modifiers::default());
    cx.executor().advance_clock(Duration::from_secs(1));
    draw(cx);
    assert!(
        view.upgrade().is_none(),
        "dismissal must release the reader"
    );

    cx.simulate_click(badge, Modifiers::default());
    draw(cx);
    draw(cx);
    assert!(cx.debug_bounds("reader-people-pinned").is_some());
    assert!(cx.debug_bounds("reader-person:Member 5").is_some());
}
