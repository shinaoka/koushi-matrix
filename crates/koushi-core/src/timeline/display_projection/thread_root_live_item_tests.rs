//! A thread aggregate annotates a live root; each reply keeps its own event and slot.

use koushi_protocol::event::{TimelineItem, TimelineItemId, TimelineViewportObservation};
use koushi_protocol::ids::TimelineKind;
use koushi_state::ReplyQuoteState;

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

/// `$t` is a tracked root with one reply `$t1`.
fn context() -> DisplayProjectionContext {
    let observation = TimelineViewportObservation {
        at_bottom: true,
        ..Default::default()
    };
    let kind = TimelineKind::Room {
        room_id: "!room:test".to_owned(),
    };
    DisplayProjectionContext::for_timeline(&kind, &observation).with_thread_roots(vec![
        ThreadRootDisplayData {
            root_event_id: "$t".to_owned(),
            unread: 0,

            aggregate: AuthoritativeThreadAggregate {
                latest_preview_formulas: Vec::new(),
                reply_count: 1,
                latest_event_id: Some("$t1".to_owned()),
                latest_sender: Some("@other:test".to_owned()),
                latest_sender_label: None,
                latest_body_preview: Some("a reply".to_owned()),
                latest_timestamp_ms: Some(12),
            },
        },
    ])
}

fn root_row(state: &DisplayProjectionState) -> &TimelineItem {
    state
        .display_items()
        .iter()
        .find(|item| {
            item.display_metadata
                .as_ref()
                .is_some_and(|metadata| metadata.row_id == "$t")
        })
        .expect("the thread root has a row")
}

/// The root row when the live root `$t` is in the loaded window next to its reply.
fn root_row_in_window(live: TimelineItem) -> TimelineItem {
    let canonical = vec![
        date_divider(),
        live,
        event("m", "unrelated", 11, None),
        event("t1", "a reply", 12, Some("t")),
    ];
    let mut state = DisplayProjectionState::default();
    state.return_to_live_window(&canonical, &context());
    root_row(&state).clone()
}

#[test]
fn a_thread_root_in_the_window_renders_the_live_edited_item() {
    let mut live = event("t", "the first draft is done", 10, None);
    live.is_edited = true;

    let row = root_row_in_window(live);
    assert_eq!(row.body.as_deref(), Some("the first draft is done"));
    assert!(row.is_edited);
    let summary = row.thread_summary.as_ref().expect("thread summary");
    assert_eq!(summary.reply_count, 1);
    assert_eq!(summary.latest_event_id.as_deref(), Some("$t1"));
}

#[test]
fn a_reply_without_a_loaded_root_keeps_its_own_row() {
    let canonical = vec![
        date_divider(),
        event("m", "unrelated", 11, None),
        event("t1", "a reply", 12, Some("t")),
    ];

    let mut state = DisplayProjectionState::default();
    state.return_to_live_window(&canonical, &context());

    assert_eq!(state.display_items().len(), canonical.len());
    assert_eq!(
        state.display_items().last().unwrap().id,
        canonical.last().unwrap().id
    );
}

#[test]
fn a_thread_root_in_the_window_renders_the_live_redaction() {
    let mut live = event("t", "the root", 10, None);
    live.body = None;
    live.is_redacted = true;

    let row = root_row_in_window(live);
    assert!(row.is_redacted);
    assert_eq!(row.body, None);
    // The thread itself is still drawn on the redacted root's row.
    let summary = row.thread_summary.as_ref().expect("thread summary");
    assert_eq!(summary.reply_count, 1);
}

/// A root that is itself a reply: the row's quote comes from the live item.
#[test]
fn a_thread_root_in_the_window_renders_the_live_reply_quote() {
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
    let live = quoted(ReplyQuoteState::Ready);

    let row = root_row_in_window(live);
    let quote = row.reply_quote.as_ref().expect("reply quote");
    assert_eq!(quote.state, ReplyQuoteState::Ready);
    assert_eq!(quote.body_preview.as_deref(), Some("the earlier message"));
}

#[test]
fn room_rows_show_every_reply_in_its_canonical_slot() {
    let root = event("t", "root", 10, None);
    let canonical = vec![
        root.clone(),
        event("t0", "first", 11, Some("t")),
        event("m", "ordinary", 12, None),
        event("t1", "second", 13, Some("t")),
    ];
    let mut state = DisplayProjectionState::default();
    state.return_to_live_window(&canonical, &context());
    let rows = state.display_items();
    assert_eq!(rows.len(), canonical.len());
    for (row, source) in rows.iter().zip(&canonical) {
        assert_eq!(row.id, source.id);
        assert_eq!(row.body, source.body);
        assert_eq!(row.thread_root, source.thread_root);
        let metadata = row.display_metadata.as_ref().unwrap();
        assert_eq!(metadata.content_event_id, metadata.activity_event_id);
        assert_eq!(metadata.display_timestamp_ms, source.timestamp_ms);
    }
}
