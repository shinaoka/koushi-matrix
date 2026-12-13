#[cfg(test)]
use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::time::Duration;

use koushi_state::ScheduledSendCapability;
use matrix_sdk::ruma::api::FeatureFlag;

pub(crate) const MSC4140_FEATURE: &str = "org.matrix.msc4140";
pub(crate) const MSC4140_DELAY_ID_UNSIGNED_KEY: &str = "org.matrix.msc4140.delay_id";
pub(crate) const LOCAL_SCHEDULED_SEND_RETRY_DELAY: Duration = Duration::from_secs(30);
/// #1973: how long after a server-handle item's due time Core first asks the
/// homeserver whether it sent the delayed event, so a punctual server has
/// already finalised it.
pub(crate) const SERVER_SCHEDULED_SEND_CHECK_GRACE: Duration = Duration::from_secs(2);
/// How long Core waits before asking again when the homeserver still holds the
/// delayed event as scheduled, or could not be asked.
pub(crate) const SERVER_SCHEDULED_SEND_RECHECK_DELAY: Duration = Duration::from_secs(10);

pub(crate) fn capability_from_unstable_features(
    features: &BTreeSet<FeatureFlag>,
) -> ScheduledSendCapability {
    if features.contains(&FeatureFlag::from(MSC4140_FEATURE)) {
        ScheduledSendCapability::ServerDelayedEvents
    } else {
        ScheduledSendCapability::LocalFallback
    }
}

#[cfg(test)]
pub(crate) fn capability_from_versions_flags(
    flags: &BTreeMap<String, bool>,
) -> ScheduledSendCapability {
    if flags.get(MSC4140_FEATURE).copied().unwrap_or(false) {
        ScheduledSendCapability::ServerDelayedEvents
    } else {
        ScheduledSendCapability::LocalFallback
    }
}

pub(crate) fn server_delay_timeout(send_at_ms: u64, now_ms: u64) -> Duration {
    Duration::from_millis(send_at_ms.saturating_sub(now_ms))
}

pub(crate) fn local_scheduled_send_retry_at_ms() -> u64 {
    crate::time::current_epoch_ms()
        .saturating_add(LOCAL_SCHEDULED_SEND_RETRY_DELAY.as_millis() as u64)
}

pub(crate) fn server_scheduled_send_recheck_at_ms() -> u64 {
    crate::time::current_epoch_ms()
        .saturating_add(SERVER_SCHEDULED_SEND_RECHECK_DELAY.as_millis() as u64)
}

/// What the homeserver's delayed-event listing says about one `delay_id`,
/// before the room timeline is consulted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum DelayedEventListing {
    /// Still scheduled, finalised with an error, or finalised as sent without
    /// an event id: keep the item pending regardless of timeline state.
    NotRetirable,
    /// Absent from the listing (for example, Tuwunel 2.0.0 removes finalised
    /// delayed events from `GET /delayed_events` immediately). Absence alone
    /// never retires an item; it retires only when the room/thread timeline
    /// shows a delivered event tagged with `unsigned.org.matrix.msc4140.delay_id`.
    Absent,
    /// Finalised as sent, error-free, carrying `event_id`. The listing alone is
    /// not trusted (nightly Tuwunel: `observed=scheduled, cancel=ok`): the item
    /// retires only once `event_id` is visible in `room_id`'s timeline.
    Sent { room_id: String, event_id: String },
    /// Finalised with no event id and no error: cancelled from another device
    /// (#1975). Nothing was sent, so no timeline event can ever appear; it
    /// retires without a timeline check, as a cancellation and not a delivery.
    CancelledElsewhere,
}

/// Extract the MSC4140 `delay_id` that the homeserver attaches to a delivered
/// event's `unsigned` object (`unsigned["org.matrix.msc4140.delay_id"]`).
pub(crate) fn delay_id_from_original_json(original_json: &serde_json::Value) -> Option<&str> {
    original_json
        .get("unsigned")
        .and_then(|unsigned| unsigned.get(MSC4140_DELAY_ID_UNSIGNED_KEY))
        .and_then(serde_json::Value::as_str)
        .filter(|delay_id| !delay_id.is_empty())
}

/// What a check decides once the timeline answer is known.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ServerSendOutcome {
    Defer,
    Delivered,
    CancelledElsewhere,
}

pub(crate) fn classify_delayed_event(
    delayed_events: &[matrix_sdk::ruma::api::client::delayed_events::DelayedEventData],
    delay_id: &str,
) -> DelayedEventListing {
    use matrix_sdk::ruma::api::client::delayed_events::DelayedEventStatus;

    let Some(entry) = delayed_events
        .iter()
        .find(|event| event.delay_id == delay_id)
    else {
        return DelayedEventListing::Absent;
    };
    if entry.error.is_some() {
        return DelayedEventListing::NotRetirable;
    }
    match entry.status() {
        // `status()` already implies an id; require it explicitly so a future
        // listing shape cannot slip through.
        DelayedEventStatus::Send => sent_listing(
            entry.room_id.as_str(),
            entry.event_id.as_ref().map(|id| id.as_str()),
        ),
        DelayedEventStatus::Cancel => DelayedEventListing::CancelledElsewhere,
        _ => DelayedEventListing::NotRetirable,
    }
}

fn sent_listing(room_id: &str, event_id: Option<&str>) -> DelayedEventListing {
    match event_id {
        Some(event_id) => DelayedEventListing::Sent {
            room_id: room_id.to_owned(),
            event_id: event_id.to_owned(),
        },
        None => DelayedEventListing::NotRetirable,
    }
}

/// `event_visible` is whether the room/thread timeline projection shows the
/// delivered event (by `event_id` for `Sent`, or by self-authored
/// `unsigned.org.matrix.msc4140.delay_id` for `Absent`) at the moment of the
/// decision.
pub(crate) fn server_send_outcome(
    listing: &DelayedEventListing,
    event_visible: bool,
) -> ServerSendOutcome {
    match listing {
        DelayedEventListing::Sent { .. } | DelayedEventListing::Absent if event_visible => {
            ServerSendOutcome::Delivered
        }
        DelayedEventListing::Sent { .. }
        | DelayedEventListing::Absent
        | DelayedEventListing::NotRetirable => ServerSendOutcome::Defer,
        DelayedEventListing::CancelledElsewhere => ServerSendOutcome::CancelledElsewhere,
    }
}

pub(crate) fn scheduled_send_transaction_id(scheduled_id: &str) -> String {
    let sanitized = scheduled_id
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_') {
                ch
            } else {
                '-'
            }
        })
        .collect::<String>();
    format!("desktop-{sanitized}")
}

pub(crate) async fn detect_capability(client: &matrix_sdk::Client) -> ScheduledSendCapability {
    match client.unstable_features().await {
        Ok(features) => capability_from_unstable_features(&features),
        Err(_) => ScheduledSendCapability::LocalFallback,
    }
}

#[cfg(test)]
mod tests {
    use koushi_state::ScheduledSendCapability;
    use matrix_sdk::ruma::api::FeatureFlag;

    use super::{
        DelayedEventListing, MSC4140_FEATURE, ServerSendOutcome, capability_from_unstable_features,
        classify_delayed_event, scheduled_send_transaction_id, server_delay_timeout,
        server_send_outcome,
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
}
