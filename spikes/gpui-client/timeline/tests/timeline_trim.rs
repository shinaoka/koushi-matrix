//! #2713: Core unloads old history while the reader is at the live edge.

use koushi_gpui_timeline::timeline::TimelineModel;
use koushi_protocol::TimelineEvent;
use koushi_protocol::event::PaginationState;
use serde_json::json;

#[test]
fn end_reached_is_cleared_after_a_trim() {
    // What Core publishes when it has really unloaded history: its own test
    // `trimmed_history_comes_back_from_the_store` compares it with this file.
    let trimmed: TimelineEvent = serde_json::from_str(include_str!(
        "../../../../crates/koushi-core/tests/fixtures/timeline_trim/pagination_event.json"
    ))
    .unwrap();
    let TimelineEvent::PaginationStateChanged { key, .. } = &trimmed else {
        panic!("a pagination state");
    };
    let mut model = TimelineModel::new(key.clone());
    let end_reached: TimelineEvent = serde_json::from_value(json!({"PaginationStateChanged": {
        "request_id": {"connection_id": 1, "sequence": 1}, "key": key,
        "direction": "Backward", "state": "EndReached", "prepend_expected": null,
    }}))
    .unwrap();

    model.apply(&end_reached);
    assert_eq!(model.back, PaginationState::EndReached);
    // No request of this client has asked for it.
    assert!(model.apply(&trimmed).is_empty());
    assert_eq!(model.back, PaginationState::Idle);
}
