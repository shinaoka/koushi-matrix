use super::*;

fn react(h: &mut Harness, vcx: &mut VisualTestContext, index: usize, active: bool) {
    let mut message = item(index as u32);
    if active {
        message.reactions = serde_json::from_value(serde_json::json!([{
            "key":"👍", "count":1, "reacted_by_me":false, "sender_preview":[]
        }]))
        .unwrap();
    }
    h.diffs(
        vcx,
        vec![TimelineDiff::Set {
            index,
            item: message,
        }],
    );
}

fn read(h: &Harness, vcx: &mut VisualTestContext, index: usize, active: bool) {
    let mut state = vcx.read(|cx| (**h.store.read(cx).state()).clone());
    let room = state
        .live_signals
        .rooms
        .entry(h.key.room_id().to_owned())
        .or_default();
    room.receipts_by_event.clear();
    if active {
        room.receipts_by_event.insert(
            format!("$event-{index:05}"),
            koushi_state::LiveEventReceiptSummary {
                total_count: 1,
                overflow_count: 1,
                readers: Vec::new(),
            },
        );
    }
    h.updates
        .unbounded_send(BridgeMsg::State(std::sync::Arc::new(state)))
        .unwrap();
    vcx.run_until_parked();
    h.redraw(vcx);
}

#[gpui_kit::test]
fn status_changes_keep_the_reading_offset_and_follow_the_live_end(cx: &mut TestAppContext) {
    let (mut h, vcx) = open(cx, "status-anchor", 0..100);
    for active in [true, false] {
        react(&mut h, vcx, 98, active);
        assert!(vcx.read(|cx| h.view.read(cx).list().is_following_tail()));
        read(&h, vcx, 99, active);
        assert!(vcx.read(|cx| h.view.read(cx).list().is_following_tail()));
    }
    vcx.read(|cx| {
        h.view.read(cx).list().scroll_to(ListOffset {
            item_ix: 40,
            offset_in_item: px(9.),
        })
    });
    h.redraw(vcx);
    let anchor = h.first_visible(vcx);
    assert_eq!(anchor.0, "$event-00040");
    assert!((anchor.1 + 9.).abs() < 1.);
    let height = |h: &Harness, vcx: &mut VisualTestContext| {
        vcx.read(|cx| {
            h.view
                .read(cx)
                .list()
                .bounds_for_item(40)
                .unwrap()
                .size
                .height
        })
    };
    let plain = height(&h, vcx);
    for active in [true, false] {
        read(&h, vcx, 40, active);
        assert_eq!(height(&h, vcx) > plain, active);
        assert_eq!(h.first_visible(vcx), anchor);
    }
    for active in [true, false] {
        react(&mut h, vcx, 39, active);
        assert_eq!(h.first_visible(vcx), anchor);
        react(&mut h, vcx, 40, active);
        assert_eq!(height(&h, vcx) > plain, active);
        assert_eq!(h.first_visible(vcx), anchor);
    }
}
