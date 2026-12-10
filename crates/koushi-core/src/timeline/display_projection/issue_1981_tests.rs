//! #1981: whether the desktop's current display window already shows an event
//! as a row. A reply quote whose original passes this check settles in place
//! instead of opening a focused timeline. Everything here is synthetic.

use super::super::test_support::timeline_item;
use super::display_items_show_event;

#[test]
fn an_ordinary_row_is_matched_by_its_event_id() {
    let items = vec![
        timeline_item(
            "$earlier:example.invalid",
            Some("a"),
            "@a:example.invalid",
            false,
        ),
        timeline_item(
            "$original:example.invalid",
            Some("b"),
            "@b:example.invalid",
            false,
        ),
    ];
    assert!(display_items_show_event(
        &items,
        "$original:example.invalid"
    ));
    assert!(!display_items_show_event(&items, "$absent:example.invalid"));
}

#[test]
fn thread_replies_are_rows_and_hidden_events_are_skipped() {
    let hidden = timeline_item("$hidden:example.invalid", None, "@a:example.invalid", true);
    let mut reply = timeline_item(
        "$reply:example.invalid",
        Some("r"),
        "@a:example.invalid",
        false,
    );
    reply.thread_root = Some("$root:example.invalid".to_owned());
    let items = vec![hidden, reply];
    assert!(!display_items_show_event(&items, "$hidden:example.invalid"));
    assert!(
        display_items_show_event(&items, "$reply:example.invalid"),
        "a visible thread reply can be focused in the room timeline"
    );
}
