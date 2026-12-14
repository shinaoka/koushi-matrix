#[cfg(test)]
use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::time::Duration;

use koushi_state::ScheduledSendCapability;
use matrix_sdk::ruma::api::FeatureFlag;
use serde::Deserialize;

pub(crate) const MSC4140_FEATURE: &str = "org.matrix.msc4140";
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
    /// Absent, still scheduled, or finalised with an error: keep the item.
    NotRetirable,
    /// Finalised as sent, error-free, carrying `event_id`. The listing alone is
    /// not trusted (nightly Tuwunel: `observed=scheduled, cancel=ok`): the item
    /// retires only once `event_id` is visible in `room_id`'s timeline.
    Sent { room_id: String, event_id: String },
    /// Finalised with no event id and no error: cancelled from another device
    /// (#1975). Nothing was sent, so no timeline event can ever appear; it
    /// retires without a timeline check, as a cancellation and not a delivery.
    CancelledElsewhere,
}

/// What a check decides once the timeline answer is known.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ServerSendOutcome {
    Defer,
    Delivered,
    CancelledElsewhere,
}

/// Wire fields of a `GET /_matrix/client/unstable/org.matrix.msc4140/delayed_events/{delay_id}`
/// response. Accepts both Ruma 0.26's flat `finalised_ts`/`event_id`/`error` fields
/// and Tuwunel 2.0.0's nested `finalised` object (where `delay_ms`/`delayed_since_ts`
/// replace `delay`/`running_since`).
#[derive(Debug, Clone, Deserialize)]
pub(crate) struct SingleDelayedEventFinalisation {
    #[serde(default)]
    pub(crate) finalised_ts: Option<u64>,
    #[serde(default)]
    pub(crate) event_id: Option<String>,
    #[serde(default)]
    pub(crate) error: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct SingleDelayedEventWire {
    pub(crate) delay_id: String,
    pub(crate) room_id: String,
    #[serde(default)]
    pub(crate) finalised: Option<SingleDelayedEventFinalisation>,
    #[serde(default)]
    pub(crate) finalised_ts: Option<u64>,
    #[serde(default)]
    pub(crate) event_id: Option<String>,
    #[serde(default)]
    pub(crate) error: Option<serde_json::Value>,
}

type InnerGetDelayedEventRequest =
    matrix_sdk::ruma::api::client::delayed_events::get_delayed_event::msc4140::Request;

/// Per-delay MSC4140 lookup request whose response tolerates both flat Ruma 0.26
/// and nested Tuwunel 2.0.0 finalisation wire shapes.
#[derive(Debug, Clone)]
pub(crate) struct GetSingleDelayedEventRequest {
    inner: InnerGetDelayedEventRequest,
}

impl GetSingleDelayedEventRequest {
    pub(crate) fn new(delay_id: String) -> Self {
        Self {
            inner: InnerGetDelayedEventRequest::new(delay_id),
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct SingleDelayedEventResponse {
    pub(crate) delayed_event: SingleDelayedEventWire,
}

impl matrix_sdk::ruma::api::Metadata for GetSingleDelayedEventRequest {
    const METHOD: matrix_sdk::ruma::exports::http::Method =
        <InnerGetDelayedEventRequest as matrix_sdk::ruma::api::Metadata>::METHOD;
    const RATE_LIMITED: bool =
        <InnerGetDelayedEventRequest as matrix_sdk::ruma::api::Metadata>::RATE_LIMITED;
    type Authentication =
        <InnerGetDelayedEventRequest as matrix_sdk::ruma::api::Metadata>::Authentication;
    type PathBuilder =
        <InnerGetDelayedEventRequest as matrix_sdk::ruma::api::Metadata>::PathBuilder;
    const PATH_BUILDER: Self::PathBuilder =
        <InnerGetDelayedEventRequest as matrix_sdk::ruma::api::Metadata>::PATH_BUILDER;
}

impl matrix_sdk::ruma::api::OutgoingRequest for GetSingleDelayedEventRequest {
    type Body = <InnerGetDelayedEventRequest as matrix_sdk::ruma::api::OutgoingRequest>::Body;
    type EndpointError =
        <InnerGetDelayedEventRequest as matrix_sdk::ruma::api::OutgoingRequest>::EndpointError;
    type IncomingResponse = SingleDelayedEventResponse;

    fn try_into_http_request_inner(
        self,
        base_url: &str,
        path_builder_input: <Self::PathBuilder as matrix_sdk::ruma::api::path_builder::PathBuilder>::Input<'_>,
    ) -> Result<
        matrix_sdk::ruma::exports::http::Request<Self::Body>,
        matrix_sdk::ruma::api::error::IntoHttpError,
    > {
        self.inner
            .try_into_http_request_inner(base_url, path_builder_input)
    }
}

impl matrix_sdk::ruma::api::IncomingResponse for SingleDelayedEventResponse {
    type EndpointError =
        <InnerGetDelayedEventRequest as matrix_sdk::ruma::api::OutgoingRequest>::EndpointError;

    fn try_from_http_response_inner(
        response: matrix_sdk::ruma::exports::http::Response<&[u8]>,
    ) -> Result<Self, matrix_sdk::ruma::api::error::DeserializationError> {
        let delayed_event = serde_json::from_slice(response.body())?;
        Ok(Self { delayed_event })
    }
}

pub(crate) fn classify_single_delayed_event(
    entry: &SingleDelayedEventWire,
    delay_id: &str,
) -> DelayedEventListing {
    if entry.delay_id != delay_id {
        return DelayedEventListing::NotRetirable;
    }
    if entry.error.is_some()
        || entry
            .finalised
            .as_ref()
            .is_some_and(|finalised| finalised.error.is_some())
    {
        return DelayedEventListing::NotRetirable;
    }
    let finalised_ts = entry
        .finalised
        .as_ref()
        .and_then(|finalised| finalised.finalised_ts)
        .or(entry.finalised_ts);
    if finalised_ts.is_none() {
        return DelayedEventListing::NotRetirable;
    }
    let event_id = entry
        .finalised
        .as_ref()
        .and_then(|finalised| finalised.event_id.as_deref())
        .or(entry.event_id.as_deref());
    match event_id {
        Some(event_id) if !event_id.is_empty() && !entry.room_id.is_empty() => {
            DelayedEventListing::Sent {
                room_id: entry.room_id.clone(),
                event_id: event_id.to_owned(),
            }
        }
        Some(_) => DelayedEventListing::NotRetirable,
        None => DelayedEventListing::CancelledElsewhere,
    }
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
        return DelayedEventListing::NotRetirable;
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

/// `event_visible` is whether the room timeline projection shows the listing's
/// event id at the moment of the decision.
pub(crate) fn server_send_outcome(
    listing: &DelayedEventListing,
    event_visible: bool,
) -> ServerSendOutcome {
    match listing {
        DelayedEventListing::Sent { .. } if event_visible => ServerSendOutcome::Delivered,
        DelayedEventListing::Sent { .. } | DelayedEventListing::NotRetirable => {
            ServerSendOutcome::Defer
        }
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
    fn missing_from_listing_does_not_retire() {
        assert_eq!(
            classify_delayed_event(&[], "delay-1"),
            DelayedEventListing::NotRetirable
        );
        let other = serde_json::json!([entry(
            serde_json::json!({ "delay_id": "delay-other", "finalised_ts": 1_u64, "event_id": "$e:example.test" })
        )]);
        assert_eq!(outcome(&other, true), ServerSendOutcome::Defer);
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
}
