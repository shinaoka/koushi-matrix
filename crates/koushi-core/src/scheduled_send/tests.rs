use koushi_state::ScheduledSendCapability;
use matrix_sdk::ruma::api::FeatureFlag;

use super::{
    DelayedEventListing, MSC4140_FEATURE, ServerSendOutcome, SingleDelayedEventWire,
    capability_from_unstable_features, classify_delayed_event, classify_single_delayed_event,
    scheduled_send_transaction_id, server_delay_timeout, server_send_outcome,
};

fn listed_delayed_events(
    entries: serde_json::Value,
) -> Vec<matrix_sdk::ruma::api::client::delayed_events::DelayedEventData> {
    serde_json::from_value(entries).expect("synthetic delayed-event listing")
}

fn entry(extra: serde_json::Value) -> serde_json::Value {
    let mut base = serde_json::json!({
        "delay_id": "delay-1",
        "room_id": "!room:example.test",
        "type": "m.room.message",
        "content": { "msgtype": "m.text", "body": "synthetic" },
        "delay": 2000,
        "running_since": 1_900_000_000_000_u64
    });
    base.as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    base
}

fn outcome(events: &serde_json::Value, event_visible: bool) -> ServerSendOutcome {
    let listed = listed_delayed_events(events.clone());
    server_send_outcome(&classify_delayed_event(&listed, "delay-1"), event_visible)
}

#[test]
fn missing_from_listing_does_not_retire_without_timeline_evidence() {
    assert_eq!(
        classify_delayed_event(&[], "delay-1"),
        DelayedEventListing::Absent
    );
    let other = serde_json::json!([entry(
        serde_json::json!({ "delay_id": "delay-other", "finalised_ts": 1_u64, "event_id": "$e:example.test" })
    )]);
    assert_eq!(outcome(&other, false), ServerSendOutcome::Defer);
}

#[test]
fn absent_from_listing_retires_when_delayed_event_is_visible_in_timeline() {
    let listing = classify_delayed_event(&[], "delay-1");
    assert_eq!(listing, DelayedEventListing::Absent);
    assert_eq!(
        server_send_outcome(&listing, false),
        ServerSendOutcome::Defer
    );
    assert_eq!(
        server_send_outcome(&listing, true),
        ServerSendOutcome::Delivered
    );
    let raw = serde_json::json!({
        "unsigned": { "org.matrix.msc4140.delay_id": "delay-1" }
    });
    assert_eq!(super::delay_id_from_original_json(&raw), Some("delay-1"));
    assert_eq!(
        super::delay_id_from_original_json(
            &serde_json::json!({"unsigned": {"org.matrix.msc4140.delay_id": ""}})
        ),
        None
    );
}

#[test]
fn still_scheduled_does_not_retire() {
    let scheduled = serde_json::json!([entry(serde_json::json!({}))]);
    assert_eq!(outcome(&scheduled, true), ServerSendOutcome::Defer);
}

#[test]
fn finalised_with_error_does_not_retire() {
    let errored = serde_json::json!([entry(serde_json::json!({
        "finalised_ts": 1_900_000_002_000_u64,
        "error": { "errcode": "M_FORBIDDEN", "error": "synthetic" }
    }))]);
    assert_eq!(outcome(&errored, true), ServerSendOutcome::Defer);
}

#[test]
fn cancelled_elsewhere_retires_as_a_cancellation_not_a_delivery() {
    let cancelled = serde_json::json!([entry(
        serde_json::json!({ "finalised_ts": 1_900_000_002_000_u64 })
    )]);
    // No timeline event can exist, so the answer must not depend on it.
    assert_eq!(
        outcome(&cancelled, false),
        ServerSendOutcome::CancelledElsewhere
    );
    assert_ne!(outcome(&cancelled, false), ServerSendOutcome::Delivered);
}

#[test]
fn sent_without_event_id_in_timeline_defers() {
    let sent = serde_json::json!([entry(serde_json::json!({
        "finalised_ts": 1_900_000_002_000_u64,
        "event_id": "$sent:example.test"
    }))]);
    assert_eq!(outcome(&sent, false), ServerSendOutcome::Defer);
}

#[test]
fn sent_with_event_id_in_timeline_retires() {
    let sent = serde_json::json!([entry(serde_json::json!({
        "finalised_ts": 1_900_000_002_000_u64,
        "event_id": "$sent:example.test"
    }))]);
    let listed = listed_delayed_events(sent.clone());
    assert_eq!(
        classify_delayed_event(&listed, "delay-1"),
        DelayedEventListing::Sent {
            room_id: "!room:example.test".to_owned(),
            event_id: "$sent:example.test".to_owned(),
        }
    );
    assert_eq!(outcome(&sent, true), ServerSendOutcome::Delivered);
}

#[test]
fn send_without_event_id_defers() {
    // `status()` only yields `Send` with an id today; the explicit guard
    // keeps a future listing shape from retiring without one.
    let listing = super::sent_listing("!room:example.test", None);
    assert_eq!(listing, DelayedEventListing::NotRetirable);
    assert_eq!(
        server_send_outcome(&listing, true),
        ServerSendOutcome::Defer
    );
}

#[test]
fn scheduled_send_transaction_id_is_deterministic_and_matrix_safe() {
    assert_eq!(
        scheduled_send_transaction_id("scheduled 12/34"),
        "desktop-scheduled-12-34"
    );
}

#[test]
fn capability_detects_msc4140_server_support() {
    let features = [FeatureFlag::from(MSC4140_FEATURE)].into_iter().collect();

    assert_eq!(
        capability_from_unstable_features(&features),
        ScheduledSendCapability::ServerDelayedEvents
    );
}

#[test]
fn capability_falls_back_when_msc4140_is_absent_or_disabled() {
    let absent = [FeatureFlag::from("org.matrix.something_else")]
        .into_iter()
        .collect();
    let disabled = std::collections::BTreeMap::from([(MSC4140_FEATURE.to_owned(), false)]);

    assert_eq!(
        capability_from_unstable_features(&absent),
        ScheduledSendCapability::LocalFallback
    );
    assert_eq!(
        super::capability_from_versions_flags(&disabled),
        ScheduledSendCapability::LocalFallback
    );
}

#[test]
fn server_timeout_uses_target_delta_without_private_data() {
    assert_eq!(
        server_delay_timeout(1_500, 1_000),
        std::time::Duration::from_millis(500)
    );
    assert_eq!(
        server_delay_timeout(1_000, 1_500),
        std::time::Duration::from_millis(0)
    );
}

fn single_wire(value: serde_json::Value) -> SingleDelayedEventWire {
    serde_json::from_value(value).expect("synthetic per-delay response")
}

#[test]
fn single_lookup_accepts_tuwunel_nested_finalised_sent() {
    let entry = single_wire(serde_json::json!({
        "delay_id": "delay-1",
        "room_id": "!room:example.test",
        "type": "m.room.message",
        "delay_ms": 500,
        "delayed_since_ts": 1_900_000_000_000_u64,
        "content": { "msgtype": "m.text", "body": "synthetic" },
        "finalised": {
            "finalised_ts": 1_900_000_000_500_u64,
            "event_id": "$sent:example.test"
        }
    }));
    let listing = classify_single_delayed_event(&entry, "delay-1");
    assert_eq!(
        listing,
        DelayedEventListing::Sent {
            room_id: "!room:example.test".to_owned(),
            event_id: "$sent:example.test".to_owned(),
        }
    );
    assert_eq!(
        server_send_outcome(&listing, false),
        ServerSendOutcome::Defer
    );
    assert_eq!(
        server_send_outcome(&listing, true),
        ServerSendOutcome::Delivered
    );
}

#[test]
fn single_lookup_accepts_tuwunel_nested_finalised_cancelled() {
    let entry = single_wire(serde_json::json!({
        "delay_id": "delay-1",
        "room_id": "!room:example.test",
        "type": "m.room.message",
        "delay_ms": 60000,
        "delayed_since_ts": 1_900_000_000_000_u64,
        "content": { "msgtype": "m.text", "body": "synthetic" },
        "finalised": {
            "finalised_ts": 1_900_000_000_500_u64
        }
    }));
    assert_eq!(
        classify_single_delayed_event(&entry, "delay-1"),
        DelayedEventListing::CancelledElsewhere
    );
}

#[test]
fn single_lookup_rejects_tuwunel_nested_error_still_scheduled_and_malformed() {
    let errored = single_wire(serde_json::json!({
        "delay_id": "delay-1",
        "room_id": "!room:example.test",
        "type": "m.room.message",
        "delay_ms": 500,
        "delayed_since_ts": 1_900_000_000_000_u64,
        "finalised": {
            "finalised_ts": 1_900_000_000_500_u64,
            "error": { "errcode": "M_FORBIDDEN", "error": "synthetic" }
        }
    }));
    assert_eq!(
        classify_single_delayed_event(&errored, "delay-1"),
        DelayedEventListing::NotRetirable
    );

    let scheduled = single_wire(serde_json::json!({
        "delay_id": "delay-1",
        "room_id": "!room:example.test",
        "type": "m.room.message",
        "delay_ms": 500,
        "delayed_since_ts": 1_900_000_000_000_u64
    }));
    assert_eq!(
        classify_single_delayed_event(&scheduled, "delay-1"),
        DelayedEventListing::NotRetirable
    );

    let mismatched = single_wire(serde_json::json!({
        "delay_id": "delay-other",
        "room_id": "!room:example.test",
        "finalised": {
            "finalised_ts": 1_900_000_000_500_u64,
            "event_id": "$sent:example.test"
        }
    }));
    assert_eq!(
        classify_single_delayed_event(&mismatched, "delay-1"),
        DelayedEventListing::NotRetirable
    );

    let empty_event_id = single_wire(serde_json::json!({
        "delay_id": "delay-1",
        "room_id": "!room:example.test",
        "finalised": {
            "finalised_ts": 1_900_000_000_500_u64,
            "event_id": ""
        }
    }));
    assert_eq!(
        classify_single_delayed_event(&empty_event_id, "delay-1"),
        DelayedEventListing::NotRetirable
    );

    let empty_room_id = single_wire(serde_json::json!({
        "delay_id": "delay-1",
        "room_id": "",
        "finalised": {
            "finalised_ts": 1_900_000_000_500_u64,
            "event_id": "$sent:example.test"
        }
    }));
    assert_eq!(
        classify_single_delayed_event(&empty_room_id, "delay-1"),
        DelayedEventListing::NotRetirable
    );
}

#[test]
fn single_lookup_accepts_flat_ruma_shape_and_null_error() {
    let flat_sent = single_wire(serde_json::json!({
        "delay_id": "delay-1",
        "room_id": "!room:example.test",
        "finalised_ts": 1_900_000_000_500_u64,
        "event_id": "$flat:example.test",
        "error": null
    }));
    assert_eq!(
        classify_single_delayed_event(&flat_sent, "delay-1"),
        DelayedEventListing::Sent {
            room_id: "!room:example.test".to_owned(),
            event_id: "$flat:example.test".to_owned(),
        }
    );

    let flat_cancelled = single_wire(serde_json::json!({
        "delay_id": "delay-1",
        "room_id": "!room:example.test",
        "finalised_ts": 1_900_000_000_500_u64
    }));
    assert_eq!(
        classify_single_delayed_event(&flat_cancelled, "delay-1"),
        DelayedEventListing::CancelledElsewhere
    );
}
