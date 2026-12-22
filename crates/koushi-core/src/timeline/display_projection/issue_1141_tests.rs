use koushi_protocol::event::{TimelineDisplayKind, TimelineViewportObservation};
use koushi_state::AppState;

use super::super::test_support::{room_key, timeline_item};
use super::{DisplayProjectionContext, DisplayProjectionState};
use crate::event_projection::project_timeline_item_display_labels;

#[test]
fn a_reply_to_an_unloaded_root_stays_visible_on_export() {
    let key = room_key();
    let mut reply = timeline_item(
        "$reply:example.invalid",
        Some("Synthetic reply"),
        "@member:example.invalid",
        false,
    );
    reply.thread_root = Some("$root:example.invalid".to_owned());
    let canonical = vec![reply];
    let mut state = DisplayProjectionState::from_canonical_window(&canonical, 0..1);
    let context =
        DisplayProjectionContext::for_timeline(&key.kind, &TimelineViewportObservation::default())
            .with_thread_roots(vec![crate::threads_list::ThreadRootDisplayData {
                root_event_id: "$root:example.invalid".to_owned(),
                unread: 0,

                aggregate: crate::threads_list::AuthoritativeThreadAggregate {
                    latest_preview_formulas: Vec::new(),
                    reply_count: 1,
                    latest_event_id: Some("$reply:example.invalid".to_owned()),
                    latest_sender: Some("@member:example.invalid".to_owned()),
                    latest_sender_label: None,
                    latest_body_preview: Some("Synthetic reply".to_owned()),
                    latest_timestamp_ms: Some(1),
                },
            }]);
    state.reproject(&context);
    let [reply] = state.display_items() else {
        panic!("a single reply row");
    };
    let mut reply = reply.clone();
    assert_eq!(
        reply.display_metadata.as_ref().unwrap().kind,
        TimelineDisplayKind::Event
    );
    project_timeline_item_display_labels(&mut reply, &AppState::default());
    assert!(!reply.is_hidden);
    assert_eq!(reply.body.as_deref(), Some("Synthetic reply"));
    assert_eq!(reply.thread_root.as_deref(), Some("$root:example.invalid"));
}
