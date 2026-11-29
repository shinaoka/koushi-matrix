//! Room state for an out-of-band caller (the MCP bridge, #2160): reading it, and
//! writing events of a custom namespace.
//!
//! **Core decides what may be written.** A caller names an event type, a state
//! key and content; the namespaces it may write are the owner's list, passed in
//! by the host from the profile row, and [`check_write`] decides here, before
//! anything leaves the process. The caller never supplies or widens the list.
//!
//! * `m.*` and the other reserved spellings ([`is_reserved`]) are refused
//!   whatever the list says, so an agent cannot change membership, power levels,
//!   encryption, join rules, space links or anything else another room member
//!   (or another client) depends on.
//! * The type must also fall inside one of the owner's namespaces
//!   ([`valid_namespace`] says what an owner may list: a reverse-DNS prefix such
//!   as `org.example.swarm.*`, or one exact type, never a reserved one).
//! * The homeserver's power levels still apply: a state event the account may
//!   not send is refused by the server and reported as [`RoomStateFailure::Forbidden`].
//!
//! Room state is **not encrypted** (Matrix never encrypts it): every member, and
//! the homeserver, can read what is written here. Nothing secret belongs in it.
//!
//! Reads come from the account's synced state (the current value, no history)
//! and need only a joined room; they are not restricted by namespace.

use std::sync::Arc;
use std::time::Duration;

use koushi_sdk::MatrixClientSession;
use matrix_sdk::RoomState;
use matrix_sdk::ruma::events::StateEventType;
use serde_json::Value;

#[cfg(test)]
mod tests;

/// Largest content a write may carry, so a state event stays small for every
/// member that has to sync it.
pub const MAX_CONTENT_BYTES: usize = 16 * 1024;
/// Namespaces an owner may list for one profile.
pub const MAX_NAMESPACES: usize = 16;
/// Events one `list` returns; the rest are reported as truncated.
pub const LIST_LIMIT: usize = 200;
const TYPE_LIMIT: usize = 255;
const KEY_LIMIT: usize = 255;
const NAMESPACE_LIMIT: usize = 128;
const NETWORK_TIMEOUT: Duration = Duration::from_secs(20);

/// Why a write was refused before anything was sent.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RoomStateRefusal {
    /// Empty, too long, or not a plain type name.
    InvalidEventType,
    /// Too long or carrying a control character.
    InvalidStateKey,
    /// `m.*` and the other reserved spellings, whatever the owner allowed.
    ReservedEventType,
    /// A valid custom type that no namespace of the owner covers.
    OutsideNamespace,
    ContentNotObject,
    ContentTooLarge,
}

impl RoomStateRefusal {
    /// The stable token a client branches on.
    pub fn reason(self) -> &'static str {
        match self {
            Self::InvalidEventType => "invalid_event_type",
            Self::InvalidStateKey => "invalid_state_key",
            Self::ReservedEventType => "reserved_event_type",
            Self::OutsideNamespace => "namespace_not_allowed",
            Self::ContentNotObject => "content_not_object",
            Self::ContentTooLarge => "content_too_large",
        }
    }
}

/// Failure classes for a direct room-state operation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RoomStateFailure {
    /// The account has no ready session.
    AccountInactive,
    /// The room is unknown to this account or not joined.
    RoomNotFound,
    /// Refused by Core's policy; nothing was sent.
    Refused(RoomStateRefusal),
    /// The homeserver refused the write (power levels).
    Forbidden,
    /// The operation did not complete (network, server, or timeout).
    Unavailable,
}

/// One room state event as an out-of-band caller reads it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RoomStateEvent {
    pub event_type: String,
    pub state_key: String,
    pub sender: Option<String>,
    pub event_id: Option<String>,
    pub origin_server_ts: Option<u64>,
    pub content: Value,
}

/// What an out-of-band caller asks of a room's state.
#[derive(Clone, Debug)]
pub enum RoomStateRequest {
    Get {
        room_id: String,
        event_type: String,
        state_key: String,
    },
    List {
        room_id: String,
        event_type: String,
    },
    /// `allowed_namespaces` is the owner's list from the profile row, supplied
    /// by the host, never by the remote caller.
    Set {
        room_id: String,
        event_type: String,
        state_key: String,
        content: Value,
        allowed_namespaces: Vec<String>,
    },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RoomStateResponse {
    Event(Option<RoomStateEvent>),
    Events {
        events: Vec<RoomStateEvent>,
        truncated: bool,
    },
    Set {
        event_id: String,
    },
}

/// Spellings no custom namespace may use: the Matrix spec's own, and the
/// unstable or vendor prefixes whose room state other clients act on.
pub fn is_reserved(event_type: &str) -> bool {
    let lowered = event_type.to_ascii_lowercase();
    lowered == "m"
        || ["m.", "org.matrix.", "im.vector.", "io.element."]
            .iter()
            .any(|prefix| lowered.starts_with(prefix))
}

fn plain_name(text: &str, limit: usize) -> bool {
    !text.is_empty()
        && text.len() <= limit
        && text
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
}

/// Whether `pattern` is something an owner may grant: a reverse-DNS prefix
/// ending `.*` (`org.example.swarm.*`) or one exact type, lower-case labels of
/// `a-z 0-9 _ -`, at least two of them, and never a reserved spelling.
pub fn valid_namespace(pattern: &str) -> bool {
    if pattern.len() > NAMESPACE_LIMIT {
        return false;
    }
    let base = pattern.strip_suffix(".*").unwrap_or(pattern);
    let labels: Vec<&str> = base.split('.').collect();
    labels.len() >= 2
        && labels.iter().all(|label| {
            !label.is_empty()
                && label.bytes().all(|byte| {
                    byte.is_ascii_lowercase()
                        || byte.is_ascii_digit()
                        || matches!(byte, b'_' | b'-')
                })
        })
        && !is_reserved(&format!("{base}."))
        && !is_reserved(base)
}

fn namespace_covers(pattern: &str, event_type: &str) -> bool {
    match pattern.strip_suffix(".*") {
        Some(base) => event_type
            .strip_prefix(base)
            .is_some_and(|rest| rest.starts_with('.') && rest.len() > 1),
        None => event_type == pattern,
    }
}

/// Core's decision on a write. Pure: nothing is sent until it returns `Ok`.
pub fn check_write(
    event_type: &str,
    state_key: &str,
    content: &Value,
    allowed_namespaces: &[String],
) -> Result<(), RoomStateRefusal> {
    if !plain_name(event_type, TYPE_LIMIT) {
        return Err(RoomStateRefusal::InvalidEventType);
    }
    // Before the owner's list is consulted: no list can allow a reserved type.
    if is_reserved(event_type) {
        return Err(RoomStateRefusal::ReservedEventType);
    }
    if !allowed_namespaces
        .iter()
        .filter(|pattern| valid_namespace(pattern))
        .any(|pattern| namespace_covers(pattern, event_type))
    {
        return Err(RoomStateRefusal::OutsideNamespace);
    }
    if state_key.len() > KEY_LIMIT || state_key.chars().any(char::is_control) {
        return Err(RoomStateRefusal::InvalidStateKey);
    }
    if !content.is_object() {
        return Err(RoomStateRefusal::ContentNotObject);
    }
    if content.to_string().len() > MAX_CONTENT_BYTES {
        return Err(RoomStateRefusal::ContentTooLarge);
    }
    Ok(())
}

/// The visible fields of one stored state event's JSON.
pub(crate) fn project_event(raw: &str) -> Option<RoomStateEvent> {
    let value: Value = serde_json::from_str(raw).ok()?;
    let text = |key: &str| value.get(key).and_then(Value::as_str).map(str::to_owned);
    Some(RoomStateEvent {
        event_type: text("type")?,
        state_key: text("state_key")?,
        sender: text("sender"),
        event_id: text("event_id"),
        origin_server_ts: value.get("origin_server_ts").and_then(Value::as_u64),
        content: value.get("content").cloned().unwrap_or(Value::Null),
    })
}

fn raw_json(state: &matrix_sdk::deserialized_responses::RawAnySyncOrStrippedState) -> &str {
    use matrix_sdk::deserialized_responses::RawAnySyncOrStrippedState as State;
    match state {
        State::Sync(raw) => raw.json().get(),
        State::Stripped(raw) => raw.json().get(),
    }
}

/// Runs one request against the account's session.
pub(crate) async fn run(
    session: Arc<MatrixClientSession>,
    request: RoomStateRequest,
) -> Result<RoomStateResponse, RoomStateFailure> {
    // Policy first: a refused write never touches the client.
    if let RoomStateRequest::Set {
        event_type,
        state_key,
        content,
        allowed_namespaces,
        ..
    } = &request
    {
        check_write(event_type, state_key, content, allowed_namespaces)
            .map_err(RoomStateFailure::Refused)?;
    }
    let room_id = match &request {
        RoomStateRequest::Get { room_id, .. }
        | RoomStateRequest::List { room_id, .. }
        | RoomStateRequest::Set { room_id, .. } => room_id,
    };
    let parsed =
        matrix_sdk::ruma::RoomId::parse(room_id).map_err(|_| RoomStateFailure::RoomNotFound)?;
    let room = session
        .client()
        .get_room(&parsed)
        .ok_or(RoomStateFailure::RoomNotFound)?;
    if room.state() != RoomState::Joined {
        return Err(RoomStateFailure::RoomNotFound);
    }
    match request {
        RoomStateRequest::Get {
            event_type,
            state_key,
            ..
        } => {
            let found = room
                .get_state_event(StateEventType::from(event_type), &state_key)
                .await
                .map_err(|_| RoomStateFailure::Unavailable)?;
            Ok(RoomStateResponse::Event(
                found.and_then(|state| project_event(raw_json(&state))),
            ))
        }
        RoomStateRequest::List { event_type, .. } => {
            let found = room
                .get_state_events(StateEventType::from(event_type))
                .await
                .map_err(|_| RoomStateFailure::Unavailable)?;
            let mut events: Vec<RoomStateEvent> = found
                .iter()
                .filter_map(|state| project_event(raw_json(state)))
                .collect();
            events.sort_by(|left, right| left.state_key.cmp(&right.state_key));
            let truncated = events.len() > LIST_LIMIT;
            events.truncate(LIST_LIMIT);
            Ok(RoomStateResponse::Events { events, truncated })
        }
        RoomStateRequest::Set {
            event_type,
            state_key,
            content,
            ..
        } => {
            let sent = crate::executor::timeout(
                NETWORK_TIMEOUT,
                std::future::IntoFuture::into_future(room.send_state_event_raw(
                    &event_type,
                    &state_key,
                    content,
                )),
            )
            .await
            .map_err(|_| RoomStateFailure::Unavailable)?;
            match sent {
                Ok(response) => Ok(RoomStateResponse::Set {
                    event_id: response.event_id.to_string(),
                }),
                Err(error) => Err(
                    if error.client_api_error_kind().is_some_and(|kind| {
                        matches!(kind, matrix_sdk::ruma::api::error::ErrorKind::Forbidden)
                    }) {
                        RoomStateFailure::Forbidden
                    } else {
                        RoomStateFailure::Unavailable
                    },
                ),
            }
        }
    }
}
