//! Private global Matrix `account_data` persistence for saved messages (#60).
//!
//! Uses `app.koushi.saved_messages`, carrying `{ items: [{ room_id, event_id, ts }] }`
//! only — never message bodies, snippets, senders, room names, or plaintext-derived
//! content.

use crate::MatrixClientSession;
use koushi_state::{
    SavedMessageItem, SavedMessagesAccountData, SavedMessagesFailureKind,
    apply_save_to_saved_messages, apply_unsave_to_saved_messages, is_valid_saved_message_timestamp,
    normalize_saved_messages, validate_saved_message_target,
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
    let content = raw
        .deserialize_as_unchecked::<serde_json::Value>()
        .map_err(|_| SavedMessagesFailureKind::Sdk)?;
    Ok(parse_saved_messages_content(content))
}

/// Parse `app.koushi.saved_messages` content item by item.
///
/// A malformed item (missing or non-integer `ts`, an out-of-range `ts`,
/// missing or non-string `room_id`/`event_id`, or a non-object entry) is
/// dropped instead of failing the whole read, so one bad entry written by
/// another client cannot break every List/Save/Unsave or skip session
/// hydration. Content that is not an object, or whose `items` is missing or not
/// an array, reads as empty. Surviving items are canonicalized by
/// `normalize_saved_messages`.
fn parse_saved_messages_content(content: serde_json::Value) -> SavedMessagesAccountData {
    let serde_json::Value::Object(mut object) = content else {
        return SavedMessagesAccountData::default();
    };
    let Some(serde_json::Value::Array(entries)) = object.remove("items") else {
        return SavedMessagesAccountData::default();
    };
    let items = entries
        .into_iter()
        .filter_map(|entry| serde_json::from_value::<SavedMessageItem>(entry).ok())
        .filter(|item| is_valid_saved_message_timestamp(item.ts))
        .collect();
    SavedMessagesAccountData {
        items: normalize_saved_messages(items),
    }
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
///
/// When the read succeeded but the write failed, the error carries the list
/// just read (`Some(authoritative_items)`) so the caller can reconcile.
pub async fn save_message(
    session: &MatrixClientSession,
    room_id: &str,
    event_id: &str,
    ts: u64,
) -> Result<SavedMessagesAccountData, (SavedMessagesFailureKind, Option<Vec<SavedMessageItem>>)> {
    if let Err(kind) = validate_saved_message_target(room_id, event_id) {
        return Err((kind, None));
    }
    let current = get_saved_messages(session)
        .await
        .map_err(|kind| (kind, None))?;
    let (next_items, changed) =
        match apply_save_to_saved_messages(current.items.clone(), room_id, event_id, ts) {
            Ok(result) => result,
            Err(kind) => return Err((kind, Some(current.items))),
        };
    if !changed {
        return Ok(SavedMessagesAccountData { items: next_items });
    }
    set_saved_messages(session, next_items)
        .await
        .map_err(|kind| (kind, Some(current.items)))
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
    use super::{SAVED_MESSAGES_ACCOUNT_DATA_TYPE, parse_saved_messages_content};
    use serde_json::json;

    const ROOM: &str = "!room:example.invalid";
    const EVENT_1: &str = "$e1:example.invalid";
    const EVENT_2: &str = "$e2:example.invalid";

    fn good(event_id: &str, ts: u64) -> serde_json::Value {
        json!({ "room_id": ROOM, "event_id": event_id, "ts": ts })
    }

    fn item(event_id: &str, ts: u64) -> SavedMessageItem {
        SavedMessageItem {
            room_id: ROOM.to_owned(),
            event_id: event_id.to_owned(),
            ts,
        }
    }

    #[test]
    fn saved_messages_parse_drops_item_missing_ts() {
        let parsed = parse_saved_messages_content(json!({
            "items": [{ "room_id": ROOM, "event_id": EVENT_1 }],
        }));
        assert!(parsed.items.is_empty());
    }

    #[test]
    fn saved_messages_parse_drops_item_with_non_integer_ts() {
        for ts in [
            json!("1000"),
            json!(1.5),
            json!(-1),
            json!(null),
            json!(true),
            json!({}),
        ] {
            let parsed = parse_saved_messages_content(json!({
                "items": [{ "room_id": ROOM, "event_id": EVENT_1, "ts": ts }],
            }));
            assert!(parsed.items.is_empty(), "ts shape {ts} should be dropped");
        }
    }

    #[test]
    fn saved_messages_parse_drops_item_with_out_of_range_ts() {
        const MAX_TS: u64 = 8_640_000_000_000_000;
        for ts in [MAX_TS + 1, u64::MAX] {
            let parsed = parse_saved_messages_content(json!({
                "items": [good(EVENT_1, ts)],
            }));
            assert!(parsed.items.is_empty(), "ts {ts} should be dropped");
        }
    }

    #[test]
    fn saved_messages_parse_keeps_max_ts_and_good_items_from_mixed_payload() {
        const MAX_TS: u64 = 8_640_000_000_000_000;
        let parsed = parse_saved_messages_content(json!({
            "items": [
                good(EVENT_1, MAX_TS),
                good(EVENT_2, MAX_TS + 1),
                good(EVENT_2, 2_000),
            ],
        }));
        assert_eq!(
            parsed.items,
            vec![item(EVENT_1, MAX_TS), item(EVENT_2, 2_000)]
        );
    }

    #[test]
    fn saved_messages_parse_drops_item_with_non_string_or_missing_id() {
        for entry in [
            json!({ "room_id": 7, "event_id": EVENT_1, "ts": 1_000 }),
            json!({ "room_id": ROOM, "event_id": ["$x"], "ts": 1_000 }),
            json!({ "room_id": null, "event_id": EVENT_1, "ts": 1_000 }),
            json!({ "event_id": EVENT_1, "ts": 1_000 }),
            json!({ "room_id": ROOM, "ts": 1_000 }),
            json!("not an object"),
            json!(42),
        ] {
            let parsed = parse_saved_messages_content(json!({ "items": [entry.clone()] }));
            assert!(parsed.items.is_empty(), "entry {entry} should be dropped");
        }
    }

    #[test]
    fn saved_messages_parse_keeps_good_items_from_mixed_payload() {
        let parsed = parse_saved_messages_content(json!({
            "items": [
                good(EVENT_1, 1_000),
                { "room_id": ROOM, "event_id": "$missing-ts:example.invalid" },
                { "room_id": ROOM, "event_id": "$string-ts:example.invalid", "ts": "5" },
                { "room_id": 1, "event_id": "$numeric-room:example.invalid", "ts": 5 },
                "garbage",
                good(EVENT_2, 2_000),
                { "room_id": "no-sigil", "event_id": "$bad-room:example.invalid", "ts": 9 },
            ],
        }));
        assert_eq!(
            parsed.items,
            vec![item(EVENT_2, 2_000), item(EVENT_1, 1_000)]
        );
    }

    #[test]
    fn saved_messages_parse_reads_malformed_container_as_empty() {
        for content in [
            json!({}),
            json!({ "items": null }),
            json!({ "items": { "room_id": ROOM } }),
            json!({ "items": "x" }),
            json!([good(EVENT_1, 1_000)]),
            json!(null),
        ] {
            let parsed = parse_saved_messages_content(content.clone());
            assert!(
                parsed.items.is_empty(),
                "content {content} should read empty"
            );
        }
    }

    #[test]
    fn saved_messages_parse_ignores_unknown_fields_and_writes_only_ids_and_ts() {
        let parsed = parse_saved_messages_content(json!({
            "items": [{
                "room_id": ROOM,
                "event_id": EVENT_1,
                "ts": 1_000,
                "body": "synthetic extra field",
            }],
            "other": true,
        }));
        assert_eq!(parsed.items, vec![item(EVENT_1, 1_000)]);
        assert_eq!(
            serde_json::to_value(&parsed).expect("serialize"),
            json!({ "items": [{ "room_id": ROOM, "event_id": EVENT_1, "ts": 1_000 }] })
        );
    }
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
