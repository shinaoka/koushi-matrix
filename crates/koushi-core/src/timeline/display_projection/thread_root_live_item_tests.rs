//! The room timeline's thread-root row renders the live SDK root item while the
//! root is in the loaded window. The projection's stored root copy is only a
//! stand-in for a root outside the window, so it must never hide what the SDK
//! already applied to the live item (an edit, a reaction, a redaction).

use koushi_protocol::event::{TimelineItem, TimelineItemId, TimelineViewportObservation};
use koushi_protocol::ids::TimelineKind;
use koushi_state::{ReplyQuoteState, TimelineThreadRootOrder};

use super::super::reply_quote_hydration::placeholder_quote;
use super::super::test_support::timeline_item;
use super::{DisplayProjectionContext, DisplayProjectionState};
use crate::threads_list::{AuthoritativeThreadAggregate, ThreadRootDisplayData};

fn event(name: &str, body: &str, ts: u64, root: Option<&str>) -> TimelineItem {
    let mut item = timeline_item(&format!("${name}"), Some(body), "@other:test", false);
    item.timestamp_ms = Some(ts);
    item.thread_root = root.map(|root| format!("${root}"));
    item
}

fn date_divider() -> TimelineItem {
    let mut item = timeline_item("$unused", None, "@other:test", false);
    item.id = TimelineItemId::Synthetic {
        synthetic_id: "date-divider".to_owned(),
    };
    item.sender = None;
    item.timestamp_ms = None;
    item
}

/// `$t` is a tracked root whose stored copy is `stored`, with one reply `$t1`.
fn context(order: TimelineThreadRootOrder, stored: &TimelineItem) -> DisplayProjectionContext {
    let observation = TimelineViewportObservation {
        at_bottom: true,
        ..Default::default()
    };
    let kind = TimelineKind::Room {
        room_id: "!room:test".to_owned(),
    };
    DisplayProjectionContext::for_timeline(&kind, &observation).with_thread_roots(
        order,
        vec![ThreadRootDisplayData {
            root_event_id: "$t".to_owned(),
            unread: 0,
            activity_event_id: "$t1".to_owned(),
            activity_timestamp_ms: Some(12),
            item: Some(stored.clone()),
            aggregate: AuthoritativeThreadAggregate {
                reply_count: 1,
                latest_event_id: Some("$t1".to_owned()),
                latest_sender: Some("@other:test".to_owned()),
                latest_sender_label: None,
                latest_body_preview: Some("a reply".to_owned()),
                latest_timestamp_ms: Some(12),
            },
            pending: false,
            failure_kind: None,
        }],
    )
}

fn root_row(state: &DisplayProjectionState) -> &TimelineItem {
    state
        .display_items()
        .iter()
        .find(|item| {
            item.display_metadata
                .as_ref()
                .is_some_and(|metadata| metadata.row_id == "thread-root:$t")
        })
        .expect("the thread root has a row")
}

const ORDERS: [TimelineThreadRootOrder; 2] = [
    TimelineThreadRootOrder::RootEvent,
    TimelineThreadRootOrder::LatestReply,
];

/// The root row when the live root `$t` is in the loaded window next to its
/// reply, and the projection holds `stored` for it.
fn root_row_in_window(
    order: TimelineThreadRootOrder,
    live: TimelineItem,
    stored: &TimelineItem,
) -> TimelineItem {
    let canonical = vec![
        date_divider(),
        live,
        event("m", "unrelated", 11, None),
        event("t1", "a reply", 12, Some("t")),
    ];
    let mut state = DisplayProjectionState::default();
    state.return_to_live_window(&canonical, &context(order, stored));
    root_row(&state).clone()
}

#[test]
fn a_thread_root_in_the_window_renders_the_live_edited_item() {
    for order in ORDERS {
        // The stored copy was hydrated from the raw root event before the edit.
        let stored = event("t", "the first draft i", 10, None);
        let mut live = event("t", "the first draft is done", 10, None);
        live.is_edited = true;

        let row = root_row_in_window(order, live, &stored);
        assert_eq!(
            row.body.as_deref(),
            Some("the first draft is done"),
            "{order:?}"
        );
        assert!(row.is_edited, "{order:?}");
        let summary = row.thread_summary.as_ref().expect("thread summary");
        assert_eq!(summary.reply_count, 1, "{order:?}");
        assert_eq!(summary.latest_event_id.as_deref(), Some("$t1"), "{order:?}");
    }
}

#[test]
fn a_thread_root_outside_the_window_renders_the_stored_copy() {
    let stored = event("t", "the stored root", 10, None);
    let canonical = vec![
        date_divider(),
        event("m", "unrelated", 11, None),
        event("t1", "a reply", 12, Some("t")),
    ];

    let mut state = DisplayProjectionState::default();
    state.return_to_live_window(
        &canonical,
        &context(TimelineThreadRootOrder::LatestReply, &stored),
    );

    assert_eq!(root_row(&state).body.as_deref(), Some("the stored root"));
}

#[test]
fn a_thread_root_in_the_window_renders_the_live_redaction() {
    for order in ORDERS {
        // The stored copy predates the redaction.
        let stored = event("t", "the root", 10, None);
        let mut live = event("t", "the root", 10, None);
        live.body = None;
        live.is_redacted = true;

        let row = root_row_in_window(order, live, &stored);
        assert!(row.is_redacted, "{order:?}");
        assert_eq!(row.body, None, "{order:?}");
        // The thread itself is still drawn on the redacted root's row.
        let summary = row.thread_summary.as_ref().expect("thread summary");
        assert_eq!(summary.reply_count, 1, "{order:?}");
    }
}

/// A root that is itself a reply: the row's quote comes from the live item.
#[test]
fn a_thread_root_in_the_window_renders_the_live_reply_quote() {
    for order in ORDERS {
        let quoted = |state| {
            let mut item = event("t", "the root", 10, None);
            item.in_reply_to_event_id = Some("$earlier".to_owned());
            let mut quote = placeholder_quote("$earlier", state);
            if state == ReplyQuoteState::Ready {
                quote.sender = Some("@other:test".to_owned());
                quote.body_preview = Some("the earlier message".to_owned());
                quote.can_open = true;
            }
            item.reply_quote = Some(quote);
            item
        };
        let stored = quoted(ReplyQuoteState::Loading);
        let live = quoted(ReplyQuoteState::Ready);

        let row = root_row_in_window(order, live, &stored);
        let quote = row.reply_quote.as_ref().expect("reply quote");
        assert_eq!(quote.state, ReplyQuoteState::Ready, "{order:?}");
        assert_eq!(
            quote.body_preview.as_deref(),
            Some("the earlier message"),
            "{order:?}"
        );
    }
}
