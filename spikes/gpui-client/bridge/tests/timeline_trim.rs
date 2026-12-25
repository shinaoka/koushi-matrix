//! #2713: Core unloads old history while the reader is at the live edge.

use koushi_gpui_bridge::timeline::TimelineModel;
use koushi_protocol::event::PaginationState;
use koushi_protocol::{TimelineEvent, TimelineKey};
use serde_json::json;

#[test]
fn end_reached_is_cleared_after_a_trim() {
    let key: TimelineKey = serde_json::from_value(json!({
        "account_key": "@member1:example.invalid",
        "kind": {"Room": {"room_id": "!room:example.invalid"}},
    }))
    .unwrap();
    let mut model = TimelineModel::new(key.clone());
    let state = |request_id: serde_json::Value, state: &str| -> TimelineEvent {
        serde_json::from_value(json!({"PaginationStateChanged": {
            "request_id": request_id, "key": key, "direction": "Backward",
            "state": state, "prepend_expected": null,
        }}))
        .unwrap()
    };

    let request = json!({"connection_id": 1, "sequence": 1});
    model.apply(&state(request, "EndReached"));
    assert_eq!(model.back, PaginationState::EndReached);
    // No request of this client has asked for it.
    assert!(model.apply(&state(json!(null), "Idle")).is_empty());
    assert_eq!(model.back, PaginationState::Idle);
}
