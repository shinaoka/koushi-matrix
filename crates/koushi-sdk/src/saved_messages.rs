//! Private global Matrix `account_data` persistence for saved messages (#60).
//!
//! Uses `app.koushi.saved_messages`, carrying `{ items: [{ room_id, event_id, ts }] }`
//! only — never message bodies, snippets, senders, room names, or plaintext-derived
//! content.

use crate::MatrixClientSession;
use koushi_state::{
    SavedMessageItem, SavedMessagesAccountData, SavedMessagesFailureKind,
    apply_save_to_saved_messages, apply_unsave_to_saved_messages, normalize_saved_messages,
    validate_saved_message_target,
};
use matrix_sdk::ruma::{
    events::{AnyGlobalAccountDataEventContent, GlobalAccountDataEventType},
    serde::Raw,
};

/// Matrix global account-data event type for personal saved messages (#60).
pub const SAVED_MESSAGES_ACCOUNT_DATA_TYPE: &str = "app.koushi.saved_messages";

fn saved_messages_event_type() -> GlobalAccountDataEventType {
    GlobalAccountDataEventType::from(SAVED_MESSAGES_ACCOUNT_DATA_TYPE.to_owned())
}

/// Read-only fetch of `app.koushi.saved_messages` from the homeserver.
///
/// Missing account data (`M_NOT_FOUND`) returns an empty list rather than an error.
pub async fn get_saved_messages(
    session: &MatrixClientSession,
) -> Result<SavedMessagesAccountData, SavedMessagesFailureKind> {
    let raw = session
        .client()
        .account()
        .fetch_account_data(saved_messages_event_type())
        .await
        .map_err(|error| classify_saved_messages_sdk_error(&error))?;
    let Some(raw) = raw else {
        return Ok(SavedMessagesAccountData::default());
    };
    let parsed = raw
        .deserialize_as_unchecked::<SavedMessagesAccountData>()
        .map_err(|_| SavedMessagesFailureKind::Sdk)?;
    Ok(SavedMessagesAccountData {
        items: normalize_saved_messages(parsed.items),
    })
}

/// Overwrite `app.koushi.saved_messages` with the canonically normalized list.
pub async fn set_saved_messages(
    session: &MatrixClientSession,
    items: Vec<SavedMessageItem>,
) -> Result<SavedMessagesAccountData, SavedMessagesFailureKind> {
    let content = SavedMessagesAccountData {
        items: normalize_saved_messages(items),
    };
    let raw: Raw<AnyGlobalAccountDataEventContent> = Raw::new(&content)
        .map_err(|_| SavedMessagesFailureKind::Sdk)?
        .cast_unchecked();
    session
        .client()
        .account()
        .set_account_data_raw(saved_messages_event_type(), raw)
        .await
        .map_err(|error| classify_saved_messages_sdk_error(&error))?;
    Ok(content)
}

/// Save `(room_id, event_id)` via read-modify-write against the homeserver so
/// changes written by other devices are preserved.
///
/// Duplicate saves are idempotent: when the item is already saved, no write is
/// issued and the existing authoritative list is returned unchanged.
pub async fn save_message(
    session: &MatrixClientSession,
    room_id: &str,
    event_id: &str,
    ts: u64,
) -> Result<SavedMessagesAccountData, SavedMessagesFailureKind> {
    validate_saved_message_target(room_id, event_id)?;
    let current = get_saved_messages(session).await?;
    let (next_items, changed) = apply_save_to_saved_messages(current.items, room_id, event_id, ts)?;
    if !changed {
        return Ok(SavedMessagesAccountData { items: next_items });
    }
    set_saved_messages(session, next_items).await
}

/// Remove `(room_id, event_id)` via read-modify-write against the homeserver.
///
/// When the target is absent on the server, no write is issued and the error
/// carries `(SavedMessagesFailureKind::NotSaved, Some(authoritative_items))` so
/// the caller can reconcile stale local state.
pub async fn unsave_message(
    session: &MatrixClientSession,
    room_id: &str,
    event_id: &str,
) -> Result<SavedMessagesAccountData, (SavedMessagesFailureKind, Option<Vec<SavedMessageItem>>)> {
    if let Err(kind) = validate_saved_message_target(room_id, event_id) {
        return Err((kind, None));
    }
    let current = get_saved_messages(session)
        .await
        .map_err(|kind| (kind, None))?;
    let remaining = match apply_unsave_to_saved_messages(current.items.clone(), room_id, event_id) {
        Ok(remaining) => remaining,
        Err(kind) => return Err((kind, Some(current.items))),
    };
    set_saved_messages(session, remaining)
        .await
        .map_err(|kind| (kind, Some(current.items)))
}

fn classify_saved_messages_sdk_error(error: &matrix_sdk::Error) -> SavedMessagesFailureKind {
    match error {
        matrix_sdk::Error::Http(error) => {
            if error
                .as_client_api_error()
                .is_some_and(|client_error| client_error.status_code.as_u16() == 403)
                || matches!(
                    error.client_api_error_kind(),
                    Some(matrix_sdk::ruma::api::error::ErrorKind::Forbidden)
                )
            {
                SavedMessagesFailureKind::Forbidden
            } else if error
                .as_client_api_error()
                .is_some_and(|client_error| client_error.status_code.is_server_error())
            {
                SavedMessagesFailureKind::Server
            } else if error.as_client_api_error().is_none() {
                SavedMessagesFailureKind::Network
            } else {
                SavedMessagesFailureKind::Sdk
            }
        }
        matrix_sdk::Error::Timeout => SavedMessagesFailureKind::Network,
        _ => SavedMessagesFailureKind::Sdk,
    }
}

#[cfg(test)]
mod tests {
    use super::SAVED_MESSAGES_ACCOUNT_DATA_TYPE;
    use koushi_state::{SavedMessageItem, SavedMessagesAccountData, normalize_saved_messages};

    #[test]
    fn saved_messages_account_data_type_and_payload_contract() {
        assert_eq!(
            SAVED_MESSAGES_ACCOUNT_DATA_TYPE,
            "app.koushi.saved_messages"
        );
        let payload = SavedMessagesAccountData {
            items: normalize_saved_messages(vec![
                SavedMessageItem {
                    room_id: "!room:example.invalid".to_owned(),
                    event_id: "$e1:example.invalid".to_owned(),
                    ts: 1_000,
                },
                SavedMessageItem {
                    room_id: "!room:example.invalid".to_owned(),
                    event_id: "$e2:example.invalid".to_owned(),
                    ts: 2_000,
                },
            ]),
        };
        let value = serde_json::to_value(&payload).expect("serialize");
        let decoded: SavedMessagesAccountData = serde_json::from_value(value).expect("deserialize");
        assert_eq!(decoded, payload);
        let debug = format!("{payload:?}");
        assert!(debug.contains("item_count: 2"), "{debug}");
        assert!(!debug.contains("!room:example.invalid"), "{debug}");
        assert!(!debug.contains("$e1:example.invalid"), "{debug}");
    }
}
