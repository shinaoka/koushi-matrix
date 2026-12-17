#[cfg(test)]
use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::time::Duration;

use koushi_state::ScheduledSendCapability;
use matrix_sdk::ruma::api::FeatureFlag;
use serde::Deserialize;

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
/// #2491: upper bound on one server delayed-event delivery check, including
/// its HTTP lookups and timeline visibility queries. A check that exceeds it
/// reports the deferred outcome rather than retiring the item.
pub(crate) const SERVER_SCHEDULED_SEND_CHECK_TIMEOUT: Duration = Duration::from_secs(15);
/// #2491: upper bound on one timeline visibility query, covering both waiting
/// for manager-mailbox capacity and waiting for its response.
pub(crate) const SERVER_SCHEDULED_SEND_TIMELINE_QUERY_TIMEOUT: Duration = Duration::from_secs(2);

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
mod tests;
