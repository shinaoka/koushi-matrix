extern crate gpui_kit as gpui;

use std::{cell::Cell, rc::Rc, time::Duration};

use gpui_kit::{
    AppContext as _, Context, Entity, IntoElement, ListOffset, ParentElement as _, Render,
    Styled as _, TestAppContext, VisualTestContext, Window, base::test_support::texts,
    component::Root, div, px,
};
use koushi_gpui_bridge::{
    Bridge, BridgeMsg,
    protocol::{
        AccountKey, ReadStateFailureKind, TimelineBatchId, TimelineDiff, TimelineEvent,
        TimelineGeneration, TimelineItem, TimelineItemId, TimelineKey, TimelineNavigationSnapshot,
        TimelineReadStateSync, TimelineUnreadPosition,
    },
};
use koushi_gpui_client::{
    i18n::t,
    media::MediaCache,
    store::{Store, StoreEvent},
    timeline_view::TimelineView,
};

const GENERATION: TimelineGeneration = TimelineGeneration(1);

/// The window the list lives in: the app gives it a bounded column.
struct Frame {
    view: Entity<TimelineView>,
    /// Something else is drawn in the pane's place.
    covered: Rc<Cell<bool>>,
}

impl Render for Frame {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .w(px(800.))
            .h(px(600.))
            .flex()
            .children((!self.covered.get()).then(|| self.view.clone()))
    }
}

#[path = "timeline/status_anchor.rs"]
mod status_anchor;

struct Harness {
    updates: futures::channel::mpsc::UnboundedSender<BridgeMsg>,
    store: Entity<Store>,
    view: Entity<TimelineView>,
    media: Entity<MediaCache>,
    key: TimelineKey,
    covered: Rc<Cell<bool>>,
    next_batch: u64,
    _dir: std::path::PathBuf,
}

fn item(id: u32) -> TimelineItem {
    serde_json::from_value(serde_json::json!({
        "id": TimelineItemId::Event { event_id: format!("$event-{id:05}") },
        "sender": "@member:example.invalid",
        "sender_label": "Member",
        "body": format!("Message number {id}"),
        "timestamp_ms": 1_700_000_000_000u64 + u64::from(id) * 60_000,
        "in_reply_to_event_id": null,
    }))
    .unwrap()
}

fn event_id(item: &TimelineItem) -> &str {
    match &item.id {
        TimelineItemId::Event { event_id } => event_id,
        _ => unreachable!(),
    }
}

fn open<'a>(
    cx: &'a mut TestAppContext,
    tag: &str,
    ids: std::ops::Range<u32>,
) -> (Harness, &'a mut VisualTestContext) {
    cx.update(gpui_kit::init);
    // Core wakes tasks from threads of its own.
    cx.executor().allow_parking();
    let dir =
        std::env::temp_dir().join(format!("koushi-gpui-timeline-{tag}-{}", std::process::id()));
    let (bridge, rx) = Bridge::start(dir.clone()).unwrap();
    drop(rx);
    let (updates, messages) = futures::channel::mpsc::unbounded();
    let store = cx.new(|cx| Store::new(bridge, messages, cx));
    let media = cx.new(|_| MediaCache::new(store.clone()));
    let key = TimelineKey::room(
        AccountKey("@me:example.invalid".into()),
        "!room:example.invalid",
    );
    let mut view = None;
    let covered = Rc::new(Cell::new(false));
    let (_root, vcx) = cx.add_window_view(|window, cx| {
        let timeline =
            cx.new(|cx| TimelineView::new(store.clone(), media.clone(), key.clone(), cx));
        view = Some(timeline.clone());
        let frame = cx.new(|_| Frame {
            view: timeline,
            covered: covered.clone(),
        });
        Root::new(frame, window, cx)
    });
    let mut harness = Harness {
        updates,
        store,
        view: view.unwrap(),
        media,
        key,
        covered,
        next_batch: 0,
        _dir: dir,
    };
    harness.feed(
        vcx,
        TimelineEvent::InitialItems {
            request_id: None,
            cause_request_id: None,
            key: harness.key.clone(),
            actor_generation: 1,
            generation: GENERATION,
            items: ids.map(item).collect(),
        },
    );
    (harness, vcx)
}

impl Harness {
    fn feed(&mut self, vcx: &mut VisualTestContext, event: TimelineEvent) {
        vcx.update(|window, cx| {
            self.store
                .update(cx, |_, cx| cx.emit(StoreEvent::Timeline(event)));
            window.draw(cx).clear(cx);
            window.draw(cx).clear(cx);
        });
    }

    fn diffs(&mut self, vcx: &mut VisualTestContext, diffs: Vec<TimelineDiff>) {
        self.next_batch += 1;
        let event = TimelineEvent::ItemsUpdated {
            key: self.key.clone(),
            generation: GENERATION,
            batch_id: TimelineBatchId(self.next_batch),
            diffs,
        };
        self.feed(vcx, event);
    }

    fn redraw(&self, vcx: &mut VisualTestContext) {
        vcx.update(|window, cx| {
            window.draw(cx).clear(cx);
            window.draw(cx).clear(cx);
        });
    }

    /// The row on screen at the top, its event id and its distance from the
    /// top of the viewport.
    fn first_visible(&self, vcx: &mut VisualTestContext) -> (String, f32) {
        vcx.read(|cx| {
            let view = self.view.read(cx);
            let list = view.list();
            let top = list.viewport_bounds().top();
            let ix = list.logical_scroll_top().item_ix;
            let bounds = list.bounds_for_item(ix).expect("the top row is laid out");
            (
                event_id(&view.items()[ix]).to_owned(),
                f32::from(bounds.top() - top),
            )
        })
    }

    fn position(&self, vcx: &mut VisualTestContext, event: &str) -> usize {
        vcx.read(|cx| {
            self.view
                .read(cx)
                .items()
                .iter()
                .position(|i| event_id(i) == event)
                .unwrap()
        })
    }

    fn scroll_to(&self, vcx: &mut VisualTestContext, ix: usize) {
        vcx.read(|cx| {
            self.view.read(cx).list().scroll_to(ListOffset {
                item_ix: ix,
                offset_in_item: px(0.),
            })
        });
        self.redraw(vcx);
    }

    /// Covers or uncovers the pane, as the app does before it lays out.
    fn cover(&self, vcx: &mut VisualTestContext, covered: bool) {
        self.covered.set(covered);
        vcx.update(|window, cx| {
            self.view
                .update(cx, |view, cx| view.set_pane_drawn(!covered, cx));
            window.refresh();
        });
        self.settle(vcx);
    }

    /// Draws, and lets the delayed viewport report run.
    fn settle(&self, vcx: &mut VisualTestContext) {
        self.redraw(vcx);
        vcx.executor().advance_clock(Duration::from_millis(150));
        vcx.run_until_parked();
        self.redraw(vcx);
    }

    /// Whether Core was last told that the screen starts at row `ix`. The row
    /// above touches the viewport, and rounding may count it as visible.
    fn reported_from(&self, vcx: &mut VisualTestContext, ix: usize) -> bool {
        vcx.read(|cx| {
            let view = self.view.read(cx);
            let first = view.reported_rows().and_then(|(first, _)| first);
            [ix - 1, ix]
                .iter()
                .any(|ix| first == Some(event_id(&view.items()[*ix])))
        })
    }

    fn reports_nothing(&self, vcx: &mut VisualTestContext) -> bool {
        vcx.read(|cx| self.view.read(cx).reported_rows().is_none())
    }

    fn awaited_previews(&self, vcx: &mut VisualTestContext) -> Vec<String> {
        vcx.read(|cx| {
            let awaited = self.view.read(cx).awaited_previews();
            awaited.into_iter().map(str::to_owned).collect()
        })
    }

    /// Whether the last row is inside the viewport.
    fn last_row_visible(&self, vcx: &mut VisualTestContext) -> bool {
        vcx.read(|cx| {
            let view = self.view.read(cx);
            let list = view.list();
            // Resting at the end, the list has no row positions to report.
            if list.is_following_tail() {
                return true;
            }
            let last = view.items().len() - 1;
            let viewport = list.viewport_bounds();
            list.bounds_for_item(last).is_some_and(|b| {
                b.bottom() <= viewport.bottom() + px(1.) && b.bottom() > viewport.top()
            })
        })
    }
}

#[gpui_kit::test]
fn rows_prepended_while_reading_keep_the_first_visible_row_in_place(cx: &mut TestAppContext) {
    let (mut h, vcx) = open(cx, "prepend", 1000..1200);
    assert!(
        h.last_row_visible(vcx),
        "a room opens at its newest message"
    );
    h.scroll_to(vcx, 100);
    let (anchor, offset) = h.first_visible(vcx);
    assert_eq!(anchor, "$event-01100");

    // Older rows arrive at the front, as a backward page does.
    let older: Vec<TimelineDiff> = (900..1000)
        .rev()
        .map(|id| TimelineDiff::PushFront { item: item(id) })
        .collect();
    h.diffs(vcx, older);
    h.redraw(vcx);

    let (after, after_offset) = h.first_visible(vcx);
    assert_eq!(after, anchor, "the reader's row moved");
    assert!(
        (after_offset - offset).abs() < 1.0,
        "the row jumped on screen: {offset} -> {after_offset}"
    );
    assert_eq!(h.position(vcx, &anchor), 200);
}

#[gpui_kit::test]
fn rows_appended_follow_the_tail_only_when_the_reader_is_at_the_end(cx: &mut TestAppContext) {
    let (mut h, vcx) = open(cx, "append", 0..60);
    assert!(h.last_row_visible(vcx));

    h.diffs(vcx, vec![TimelineDiff::PushBack { item: item(60) }]);
    assert!(
        h.last_row_visible(vcx),
        "an appended row must be followed at the end"
    );
    h.diffs(vcx, vec![TimelineDiff::PushBack { item: item(61) }]);
    assert!(h.last_row_visible(vcx));

    h.scroll_to(vcx, 10);
    let (anchor, offset) = h.first_visible(vcx);
    assert!(!h.last_row_visible(vcx));
    h.diffs(vcx, vec![TimelineDiff::PushBack { item: item(62) }]);
    h.diffs(vcx, vec![TimelineDiff::PushBack { item: item(63) }]);
    assert!(
        !h.last_row_visible(vcx),
        "a reader who scrolled up must not be pulled down"
    );
    let (after, after_offset) = h.first_visible(vcx);
    assert_eq!(after, anchor);
    assert!((after_offset - offset).abs() < 1.0);
}

/// A row with a sound attached.
fn sound(id: u32) -> TimelineItem {
    let mut value = serde_json::to_value(item(id)).unwrap();
    value["media"] = serde_json::json!({
        "kind": "Audio",
        "filename": "sound.wav",
        "source": { "mxc_uri": "mxc://example.invalid/a", "encrypted": false,
                    "encryption_version": null },
        "mimetype": "audio/wav", "size": 40,
        "width": null, "height": null, "thumbnail": null,
    });
    serde_json::from_value(value).unwrap()
}

#[gpui_kit::test]
fn a_new_message_does_not_stop_the_sound_of_a_row_but_losing_the_row_does(cx: &mut TestAppContext) {
    let (mut h, vcx) = open(cx, "sound", 0..60);
    h.diffs(vcx, vec![TimelineDiff::PushBack { item: sound(60) }]);
    assert!(h.last_row_visible(vcx), "the reader rests at the end");
    let owner = h.view.entity_id();
    h.media
        .update(vcx, |media, _| media.players.want(owner, "$event-00060"));

    h.diffs(vcx, vec![TimelineDiff::PushBack { item: item(61) }]);
    h.redraw(vcx);
    assert!(!vcx.read(|cx| h.media.read(cx).players.is_empty()));

    // Redacted: the row is there, its file is not.
    h.diffs(
        vcx,
        vec![TimelineDiff::Set {
            index: 60,
            item: item(60),
        }],
    );
    assert!(vcx.read(|cx| h.media.read(cx).players.is_empty()));
}

#[gpui_kit::test]
fn a_window_that_stops_short_of_the_live_end_keeps_the_reader_in_place(cx: &mut TestAppContext) {
    let (mut h, vcx) = open(cx, "window", 1000..1200);
    h.scroll_to(vcx, 100);
    let (anchor, offset) = h.first_visible(vcx);

    let snapshot = serde_json::from_value(serde_json::json!({
        "display_window": {
            "revision": 1,
            "first_event_id": "$event-01000",
            "last_event_id": "$event-01199",
            "reaches_live_end": false,
        },
        "read_marker_event_id": null,
        "read_marker_display_event_id": null,
        "first_unread_event_id": null,
        "first_unread_display_event_id": null,
        "unread_event_count": 0,
        "unread_position": "none",
        "newer_event_count": 40,
        "can_jump_to_bottom": true,
        "local_viewed_event_id": null,
        "server_confirmed_read_event_id": null,
        "read_state_sync": "notRequested",
    }))
    .unwrap();
    let event = TimelineEvent::NavigationUpdated {
        key: h.key.clone(),
        snapshot: Box::new(snapshot),
    };
    h.feed(vcx, event);

    // The window moves back: older rows in front, newer ones cut off behind.
    let mut diffs: Vec<TimelineDiff> = (950..1000)
        .rev()
        .map(|id| TimelineDiff::PushFront { item: item(id) })
        .collect();
    diffs.push(TimelineDiff::Truncate { length: 200 });
    h.diffs(vcx, diffs);
    h.redraw(vcx);
    let (after, after_offset) = h.first_visible(vcx);
    assert_eq!(after, anchor, "the reader's row moved");
    assert!(
        (after_offset - offset).abs() < 1.0,
        "{offset} -> {after_offset}"
    );

    // Rows appended behind the window must not pull the reader down.
    h.diffs(vcx, vec![TimelineDiff::PushBack { item: item(1300) }]);
    let (after, _) = h.first_visible(vcx);
    assert_eq!(after, anchor);
}

/// A state notice Core folded into the run starting at `$event-00030`.
fn notice(id: u32, position: u32, count: u32) -> TimelineItem {
    serde_json::from_value(serde_json::json!({
        "id": TimelineItemId::Event { event_id: format!("$event-{id:05}") },
        "sender": "@member:example.invalid",
        "sender_label": "Member",
        "body": "Member changed their display name",
        "message_kind": "notice",
        "timestamp_ms": 1_700_000_000_000u64 + u64::from(id) * 60_000,
        "in_reply_to_event_id": null,
        "display_metadata": {
            "row_id": format!("$event-{id:05}"),
            "kind": { "kind": "event" },
            "content_event_id": format!("$event-{id:05}"),
            "activity_event_id": format!("$event-{id:05}"),
            "display_timestamp_ms": 1_700_000_000_000u64 + u64::from(id) * 60_000,
            "group_count": count,
            "group_position": position,
            "group_id": "notice-group:$event-00030",
        },
    }))
    .unwrap()
}

fn with_a_run<'a>(cx: &'a mut TestAppContext, tag: &str) -> (Harness, &'a mut VisualTestContext) {
    let (mut h, vcx) = open(cx, tag, 0..100);
    // Rows 30..38 become one run of eight notices.
    let diffs = (30..38)
        .map(|id| TimelineDiff::Set {
            index: id as usize,
            item: notice(id, id - 30, 8),
        })
        .collect();
    h.diffs(vcx, diffs);
    (h, vcx)
}

fn row_height(h: &Harness, vcx: &mut VisualTestContext, event: &str) -> f32 {
    let ix = h.position(vcx, event);
    vcx.read(|cx| {
        h.view
            .read(cx)
            .list()
            .bounds_for_item(ix)
            .map_or(0., |b| f32::from(b.size.height))
    })
}

#[gpui_kit::test]
fn opening_a_run_above_the_reader_keeps_the_reading_position(cx: &mut TestAppContext) {
    let (h, vcx) = with_a_run(cx, "fold-keep");
    h.scroll_to(vcx, 45);
    let (anchor, offset) = h.first_visible(vcx);
    assert_eq!(anchor, "$event-00045");

    h.view.update(vcx, |view, cx| {
        view.toggle_notice_group("notice-group:$event-00030", cx)
    });
    h.redraw(vcx);
    let (after, after_offset) = h.first_visible(vcx);
    assert_eq!(after, anchor, "opening a run moved the reader");
    assert!(
        (after_offset - offset).abs() < 1.0,
        "the row jumped: {offset} -> {after_offset}"
    );

    h.view.update(vcx, |view, cx| {
        view.toggle_notice_group("notice-group:$event-00030", cx)
    });
    h.redraw(vcx);
    let (after, after_offset) = h.first_visible(vcx);
    assert_eq!(after, anchor, "closing a run moved the reader");
    assert!((after_offset - offset).abs() < 1.0);
}

#[gpui_kit::test]
fn a_revealed_event_inside_a_closed_run_opens_the_run(cx: &mut TestAppContext) {
    let (h, vcx) = with_a_run(cx, "fold-reveal");
    h.scroll_to(vcx, 25);
    assert_eq!(
        row_height(&h, vcx, "$event-00033"),
        0.,
        "a closed run shows its head only"
    );
    assert!(row_height(&h, vcx, "$event-00030") > 0.);

    let revealed = h
        .view
        .update(vcx, |view, cx| view.reveal("$event-00033", cx));
    assert!(revealed);
    h.redraw(vcx);
    assert!(
        row_height(&h, vcx, "$event-00033") > 0.,
        "the target stayed folded"
    );
}

#[gpui_kit::test]
fn the_scrollbar_moves_the_timeline_and_loads_older_messages(cx: &mut TestAppContext) {
    use gpui_kit::component::{Theme, scroll::ScrollbarMode};
    let (h, vcx) = open(cx, "scrollbar", 0..200);
    // Shown all the time, as on a Mac with a mouse.
    vcx.update(|_, cx| Theme::set_scrollbar_mode(ScrollbarMode::Always, cx));
    h.redraw(vcx);
    assert!(!vcx.read(|cx| h.view.read(cx).loads_older()));

    // The thumb is at the lower right end of the list; drag it to the top.
    let at = |y: f32| gpui_kit::point(px(790.), px(y));
    let none = gpui_kit::Modifiers::default();
    let left = gpui_kit::MouseButton::Left;
    vcx.simulate_mouse_move(at(580.), None, none);
    h.redraw(vcx);
    vcx.simulate_mouse_down(at(580.), left, none);
    for y in [500., 300., 100., 1.] {
        vcx.simulate_mouse_move(at(y), left, none);
        vcx.executor()
            .advance_clock(std::time::Duration::from_millis(150));
        h.redraw(vcx);
    }
    vcx.simulate_mouse_up(at(1.), left, none);
    vcx.executor()
        .advance_clock(std::time::Duration::from_millis(150));
    h.redraw(vcx);

    let (after, _) = h.first_visible(vcx);
    assert_eq!(after, "$event-00000");
    assert!(vcx.read(|cx| h.view.read(cx).loads_older()));
}

fn navigation_snapshot(read_state_sync: TimelineReadStateSync) -> TimelineNavigationSnapshot {
    TimelineNavigationSnapshot {
        display_window: None,
        pending_send_transactions: Vec::new(),
        read_marker_event_id: None,
        read_marker_display_event_id: None,
        first_unread_event_id: None,
        first_unread_display_event_id: None,
        unread_event_count: 0,
        unread_position: TimelineUnreadPosition::None,
        newer_event_count: 0,
        can_jump_to_bottom: false,
        local_viewed_event_id: None,
        server_confirmed_read_event_id: None,
        read_state_sync,
    }
}

fn painted_texts(vcx: &mut VisualTestContext) -> Vec<String> {
    vcx.update(|window, _| {
        texts(window)
            .iter()
            .map(|line| line.text().to_string())
            .collect()
    })
}

#[gpui_kit::test]
fn the_timeline_shows_read_state_sync_status_and_failure_reason(cx: &mut TestAppContext) {
    let (mut h, vcx) = open(cx, "read-state-sync", 0..80);
    h.scroll_to(vcx, 30);
    let (anchor, offset) = h.first_visible(vcx);

    let feed_sync = |h: &mut Harness, vcx: &mut VisualTestContext, sync: TimelineReadStateSync| {
        let event = TimelineEvent::NavigationUpdated {
            key: h.key.clone(),
            snapshot: Box::new(navigation_snapshot(sync)),
        };
        h.feed(vcx, event);
    };

    // Not requested: no banner.
    feed_sync(&mut h, vcx, TimelineReadStateSync::NotRequested);
    assert!(vcx.debug_bounds("timeline-read-state-status").is_none());

    // Pending: shows syncing notice without moving the reader's row.
    feed_sync(&mut h, vcx, TimelineReadStateSync::Pending);
    let bounds = vcx
        .debug_bounds("timeline-read-state-status")
        .expect("pending read-state banner is drawn");
    assert!(bounds.size.width > px(0.) && bounds.size.height > px(0.));
    let shown = painted_texts(vcx);
    assert!(
        shown
            .iter()
            .any(|text| text == t("timeline.readStateSyncing").as_ref()),
        "{shown:?}"
    );
    let (after, after_offset) = h.first_visible(vcx);
    assert_eq!(after, anchor, "read-state banner moved the reader");
    assert!((after_offset - offset).abs() < 1.0);

    // Failed: shows failure notice with reason.
    feed_sync(
        &mut h,
        vcx,
        TimelineReadStateSync::Failed {
            kind: ReadStateFailureKind::Timeout,
        },
    );
    let bounds = vcx
        .debug_bounds("timeline-read-state-status")
        .expect("failed read-state banner is drawn");
    assert!(bounds.size.width > px(0.) && bounds.size.height > px(0.));
    let expected_timeout = format!(
        "{}: {}",
        t("timeline.readStateNotSynced"),
        t("timeline.readStateReasonTimeout"),
    );
    let shown = painted_texts(vcx);
    assert!(shown.contains(&expected_timeout), "{shown:?}");

    // Another failure reason updates the text.
    feed_sync(
        &mut h,
        vcx,
        TimelineReadStateSync::Failed {
            kind: ReadStateFailureKind::Transport,
        },
    );
    let expected_transport = format!(
        "{}: {}",
        t("timeline.readStateNotSynced"),
        t("timeline.readStateReasonTransport"),
    );
    let shown = painted_texts(vcx);
    assert!(shown.contains(&expected_transport), "{shown:?}");
    assert!(!shown.contains(&expected_timeout), "{shown:?}");

    // Synced: banner clears and the reader stays in place.
    feed_sync(&mut h, vcx, TimelineReadStateSync::Synced);
    assert!(vcx.debug_bounds("timeline-read-state-status").is_none());
    let shown = painted_texts(vcx);
    assert!(!shown.contains(&expected_transport), "{shown:?}");
    let (after, after_offset) = h.first_visible(vcx);
    assert_eq!(after, anchor, "clearing read-state banner moved the reader");
    assert!((after_offset - offset).abs() < 1.0);
}

/// A row whose link preview nobody has asked for yet.
fn linked(id: u32) -> TimelineItem {
    let mut item = item(id);
    item.link_previews = serde_json::from_value(serde_json::json!([
        { "url": "https://example.invalid/page", "state": "pending" }
    ]))
    .unwrap();
    item
}

/// #2795: a covered pane has no reader. It asks Core for nothing, whatever
/// arrives, and asks for the rows on screen when it is drawn again.
#[gpui_kit::test]
fn a_covered_pane_demands_nothing_until_it_is_drawn_again(cx: &mut TestAppContext) {
    let (mut h, vcx) = open(cx, "covered", 0..200);
    h.diffs(
        vcx,
        vec![TimelineDiff::Set {
            index: 100,
            item: linked(100),
        }],
    );
    h.scroll_to(vcx, 100);
    h.settle(vcx);
    assert!(h.reported_from(vcx, 100));
    assert_eq!(h.awaited_previews(vcx), ["$event-00100"]);

    h.cover(vcx, true);
    h.diffs(vcx, vec![TimelineDiff::PushBack { item: linked(200) }]);
    h.settle(vcx);
    assert!(h.reports_nothing(vcx));
    assert!(h.awaited_previews(vcx).is_empty());

    h.cover(vcx, false);
    h.settle(vcx);
    assert!(h.reported_from(vcx, 100));
    assert_eq!(h.awaited_previews(vcx), ["$event-00100"]);
}

/// #2795: a row that scrolls out stops being waited for, and is asked for again
/// when the reader scrolls back.
#[gpui_kit::test]
fn a_row_scrolled_out_and_back_is_demanded_only_while_on_screen(cx: &mut TestAppContext) {
    let (mut h, vcx) = open(cx, "scroll-back", 0..200);
    h.diffs(
        vcx,
        vec![TimelineDiff::Set {
            index: 100,
            item: linked(100),
        }],
    );
    h.settle(vcx);
    assert!(
        h.awaited_previews(vcx).is_empty(),
        "the row was never on screen"
    );

    let reveal = |vcx: &mut VisualTestContext, event_id| {
        h.view
            .update(vcx, |view, cx| assert!(view.reveal(event_id, cx)));
        h.settle(vcx);
    };
    // Reveal starts two rows above its target.
    reveal(vcx, "$event-00100");
    assert!(h.reported_from(vcx, 98));
    assert_eq!(h.awaited_previews(vcx), ["$event-00100"]);

    reveal(vcx, "$event-00020");
    assert!(h.reported_from(vcx, 18));
    assert!(h.awaited_previews(vcx).is_empty());

    reveal(vcx, "$event-00100");
    assert!(h.reported_from(vcx, 98));
    assert_eq!(h.awaited_previews(vcx), ["$event-00100"]);
}

#[gpui_kit::test]
fn message_alias_dialog_renders_title_and_original_name_for_set_and_edit(cx: &mut TestAppContext) {
    use gpui_kit::test::TestWindowExt as _;
    use koushi_gpui_bridge::state::{AppState, UserProfile};
    use koushi_gpui_client::{
        i18n::tf,
        row::actions::{open_alias, plan},
    };

    let (h, vcx) = open(cx, "alias-dialog", 0..1);
    let message = item(0);

    // Unaliased sender: menu says Set alias for {name}, dialog shows Alias for {name} without original-name line.
    let plain = plan(&message, "!room:example.invalid", &AppState::default())
        .sender_alias
        .expect("sender alias target");
    assert_eq!(
        plain.menu_label(),
        tf("room.setAliasForMember", &[("name", "Member")])
    );
    vcx.update(|window, cx| open_alias(h.store.clone(), plain.clone(), window, cx));
    h.settle(vcx);
    let shown = painted_texts(vcx);
    let plain_title = tf("room.aliasDialogTitle", &[("name", "Member")]);
    assert!(
        shown.iter().any(|line| line == plain_title.as_ref()),
        "missing {plain_title:?} in {shown:?}"
    );
    assert!(vcx.update(|window, _| window.try_find("alias-done").is_some()));
    assert!(vcx.update(|window, _| window.try_find("alias-cancel").is_some()));
    vcx.update(|window, cx| window.click("alias-cancel", cx));
    vcx.executor().advance_clock(Duration::from_secs(1));
    h.settle(vcx);
    assert!(vcx.update(|window, _| window.try_find("alias-done").is_none()));

    // Aliased sender: menu says Edit alias for {name}, dialog shows Alias for {name} and original name.
    let mut state = AppState::default();
    state
        .profile
        .local_aliases
        .insert("@member:example.invalid".into(), "Local Nick".into());
    state.profile.users.insert(
        "@member:example.invalid".into(),
        UserProfile {
            user_id: "@member:example.invalid".into(),
            display_name: Some("Member".into()),
            display_label: "Local Nick".into(),
            original_display_label: "Member".into(),
            mention_search_terms: Vec::new(),
            avatar: None,
        },
    );
    let aliased = plan(&message, "!room:example.invalid", &state)
        .sender_alias
        .expect("aliased sender target");
    assert_eq!(
        aliased.menu_label(),
        tf("room.editAliasForMember", &[("name", "Local Nick")])
    );
    vcx.update(|window, cx| open_alias(h.store.clone(), aliased.clone(), window, cx));
    h.settle(vcx);
    let shown = painted_texts(vcx);
    let edit_title = tf("room.aliasDialogTitle", &[("name", "Local Nick")]);
    let original_line = tf("room.memberOriginalName", &[("name", "Member")]);
    assert!(
        shown.iter().any(|line| line == edit_title.as_ref()),
        "missing {edit_title:?} in {shown:?}"
    );
    assert!(
        shown.iter().any(|line| line == original_line.as_ref()),
        "missing {original_line:?} in {shown:?}"
    );
    vcx.update(|window, cx| window.click("alias-cancel", cx));
    vcx.executor().advance_clock(Duration::from_secs(1));
    h.settle(vcx);
    assert!(vcx.update(|window, _| window.try_find("alias-done").is_none()));

    // Submitting a new alias via Done trims whitespace and dispatches SetLocalUserAlias(Some(...)).
    h.store
        .update(vcx, |store, _| store.clear_dispatched_commands());
    vcx.update(|window, cx| open_alias(h.store.clone(), plain.clone(), window, cx));
    h.settle(vcx);
    vcx.simulate_input("  Team Lead  ");
    h.settle(vcx);
    vcx.update(|window, cx| window.click("alias-done", cx));
    vcx.executor().advance_clock(Duration::from_secs(1));
    h.settle(vcx);
    assert!(vcx.update(|window, _| window.try_find("alias-done").is_none()));
    let cmds = h
        .store
        .read_with(vcx, |store, _| store.dispatched_commands().to_vec());
    assert!(
        cmds.contains(
            &koushi_gpui_client::store::DispatchedCommand::SetLocalUserAlias {
                user_id: "@member:example.invalid".into(),
                alias: Some("Team Lead".into()),
            }
        ),
        "expected SetLocalUserAlias with trimmed alias, got {cmds:?}"
    );

    // Clearing an existing alias (empty / whitespace-only) via Done dispatches SetLocalUserAlias(None).
    h.store
        .update(vcx, |store, _| store.clear_dispatched_commands());
    vcx.update(|window, cx| open_alias(h.store.clone(), aliased.clone(), window, cx));
    h.settle(vcx);
    for _ in 0..12 {
        vcx.simulate_keystrokes("backspace");
    }
    vcx.simulate_input("   ");
    h.settle(vcx);
    vcx.update(|window, cx| window.click("alias-done", cx));
    vcx.executor().advance_clock(Duration::from_secs(1));
    h.settle(vcx);
    assert!(vcx.update(|window, _| window.try_find("alias-done").is_none()));
    let cmds = h
        .store
        .read_with(vcx, |store, _| store.dispatched_commands().to_vec());
    assert!(
        cmds.contains(
            &koushi_gpui_client::store::DispatchedCommand::SetLocalUserAlias {
                user_id: "@member:example.invalid".into(),
                alias: None,
            }
        ),
        "expected SetLocalUserAlias with alias: None, got {cmds:?}"
    );
}
