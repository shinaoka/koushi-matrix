//! Personal saved messages / bookmarks state (#60).
//!
//! Backed by private global Matrix `account_data` (`app.koushi.saved_messages`)
//! storing `{ room_id, event_id, ts }` references only — never message bodies,
//! snippets, senders, room names, or any decrypted/plaintext-derived content.

use std::{collections::BTreeMap, fmt};

use serde::{Deserialize, Serialize};

/// Largest saved-message timestamp that the React webview can render as a
/// JavaScript `Date`: the ECMAScript maximum timestamp of 8.64e15 milliseconds.
///
/// The frontend renders saved timestamps with `new Date(ts).toISOString()` and
/// `Intl.DateTimeFormat`, both of which throw a `RangeError` above this bound.
/// Keeping the persisted value inside this range makes every saved item
/// renderable by construction.
pub const MAX_SAVED_MESSAGE_TIMESTAMP_MS: u64 = 8_640_000_000_000_000;

/// Whether `ts` is a representable saved-message timestamp that can round-trip
/// through the React renderer.
pub fn is_valid_saved_message_timestamp(ts: u64) -> bool {
    ts <= MAX_SAVED_MESSAGE_TIMESTAMP_MS
}

/// One saved message reference persisted in `app.koushi.saved_messages`.
#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct SavedMessageItem {
    pub room_id: String,
    pub event_id: String,
    /// Unix epoch milliseconds when this item was saved.
    pub ts: u64,
}

impl SavedMessageItem {
    pub fn key(&self) -> (&str, &str) {
        (&self.room_id, &self.event_id)
    }
}

impl fmt::Debug for SavedMessageItem {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SavedMessageItem")
            .field("room_id", &"RoomId(..)")
            .field("event_id", &"EventId(..)")
            .field("ts", &self.ts)
            .finish()
    }
}

/// Wire/persistence payload for `app.koushi.saved_messages` global account data.
#[derive(Clone, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct SavedMessagesAccountData {
    #[serde(default)]
    pub items: Vec<SavedMessageItem>,
}

impl fmt::Debug for SavedMessagesAccountData {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SavedMessagesAccountData")
            .field("item_count", &self.items.len())
            .finish()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SavedMessagesFailureKind {
    SessionRequired,
    InvalidRoomId,
    InvalidEventId,
    NotSaved,
    Forbidden,
    Network,
    Server,
    Sdk,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum SavedMessagesLoadState {
    #[default]
    Idle,
    Loading {
        request_id: u64,
    },
    Loaded,
    Failed {
        request_id: u64,
        failure_kind: SavedMessagesFailureKind,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SavedMessagesOperation {
    Save,
    Unsave,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum SavedMessagesOperationState {
    #[default]
    Idle,
    Working {
        request_id: u64,
        operation: SavedMessagesOperation,
    },
    Succeeded {
        request_id: u64,
        operation: SavedMessagesOperation,
    },
    Failed {
        request_id: u64,
        operation: SavedMessagesOperation,
        failure_kind: SavedMessagesFailureKind,
    },
}

/// Rust-owned state slice for personal saved messages (#60).
#[derive(Clone, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct SavedMessagesState {
    #[serde(default)]
    pub load: SavedMessagesLoadState,
    /// Saved message references in deterministic canonical order: newest save
    /// first (`ts` descending, then `room_id` ascending, then `event_id`
    /// ascending).
    #[serde(default)]
    pub items: Vec<SavedMessageItem>,
    #[serde(default)]
    pub operation: SavedMessagesOperationState,
    /// Valid Save/Unsave requests that were routed to the homeserver and have
    /// not settled yet, oldest first. A request superseded by a newer one
    /// stays here so its completion can still reconcile `items`; completions
    /// not listed here are stale or duplicate and are ignored.
    #[serde(default)]
    pub pending_mutations: Vec<SavedMessagesPendingMutation>,
}

/// One in-flight Save/Unsave request awaiting settlement.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SavedMessagesPendingMutation {
    pub request_id: u64,
    pub operation: SavedMessagesOperation,
}

impl SavedMessagesState {
    pub fn list(&self) -> &[SavedMessageItem] {
        &self.items
    }

    pub fn is_saved(&self, room_id: &str, event_id: &str) -> bool {
        self.items
            .iter()
            .any(|item| item.room_id == room_id && item.event_id == event_id)
    }
}

impl fmt::Debug for SavedMessagesState {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SavedMessagesState")
            .field("load", &self.load)
            .field("item_count", &self.items.len())
            .field("operation", &self.operation)
            .field("pending_mutation_count", &self.pending_mutations.len())
            .finish()
    }
}

fn is_valid_matrix_id(value: &str, sigil: char) -> bool {
    value.starts_with(sigil)
        && value.len() > sigil.len_utf8()
        && !value
            .chars()
            .any(|ch| ch.is_whitespace() || ch.is_control())
}

/// Validate that `(room_id, event_id)` is a syntactically valid Matrix target
/// before admitting a save/unsave operation.
pub fn validate_saved_message_target(
    room_id: &str,
    event_id: &str,
) -> Result<(), SavedMessagesFailureKind> {
    if !is_valid_matrix_id(room_id, '!') {
        return Err(SavedMessagesFailureKind::InvalidRoomId);
    }
    if !is_valid_matrix_id(event_id, '$') {
        return Err(SavedMessagesFailureKind::InvalidEventId);
    }
    Ok(())
}

/// Canonicalize saved messages: drop malformed entries (invalid ids or an
/// out-of-range `ts`), deduplicate by `(room_id, event_id)` keeping the newest
/// `ts`, and sort newest-save-first with deterministic `(room_id, event_id)`
/// tie-breaking.
pub fn normalize_saved_messages(items: Vec<SavedMessageItem>) -> Vec<SavedMessageItem> {
    let mut by_key: BTreeMap<(String, String), u64> = BTreeMap::new();
    for item in items {
        if validate_saved_message_target(&item.room_id, &item.event_id).is_err()
            || !is_valid_saved_message_timestamp(item.ts)
        {
            continue;
        }
        let key = (item.room_id, item.event_id);
        by_key
            .entry(key)
            .and_modify(|existing_ts| {
                if item.ts > *existing_ts {
                    *existing_ts = item.ts;
                }
            })
            .or_insert(item.ts);
    }

    let mut normalized: Vec<SavedMessageItem> = by_key
        .into_iter()
        .map(|((room_id, event_id), ts)| SavedMessageItem {
            room_id,
            event_id,
            ts,
        })
        .collect();
    normalized.sort_by(|a, b| {
        b.ts.cmp(&a.ts)
            .then_with(|| a.room_id.cmp(&b.room_id))
            .then_with(|| a.event_id.cmp(&b.event_id))
    });
    normalized
}

/// Apply a save operation against an existing list.
///
/// Duplicate saves for the same `(room_id, event_id)` are idempotent: they
/// preserve the original timestamp and return `changed = false` so callers can
/// avoid redundant account-data writes.
pub fn apply_save_to_saved_messages(
    items: Vec<SavedMessageItem>,
    room_id: &str,
    event_id: &str,
    ts: u64,
) -> Result<(Vec<SavedMessageItem>, bool), SavedMessagesFailureKind> {
    validate_saved_message_target(room_id, event_id)?;
    let mut normalized = normalize_saved_messages(items);
    if normalized
        .iter()
        .any(|item| item.room_id == room_id && item.event_id == event_id)
    {
        return Ok((normalized, false));
    }
    // Local save timestamps come from the system clock, but keep the persisted
    // value inside the renderable range even if that clock is out of range.
    let ts = ts.min(MAX_SAVED_MESSAGE_TIMESTAMP_MS);
    normalized.push(SavedMessageItem {
        room_id: room_id.to_owned(),
        event_id: event_id.to_owned(),
        ts,
    });
    Ok((normalize_saved_messages(normalized), true))
}

/// Apply an unsave operation against an existing list.
///
/// Unsaving an item that is not currently saved returns
/// `Err(SavedMessagesFailureKind::NotSaved)`.
pub fn apply_unsave_to_saved_messages(
    items: Vec<SavedMessageItem>,
    room_id: &str,
    event_id: &str,
) -> Result<Vec<SavedMessageItem>, SavedMessagesFailureKind> {
    validate_saved_message_target(room_id, event_id)?;
    let mut normalized = normalize_saved_messages(items);
    let before = normalized.len();
    normalized.retain(|item| !(item.room_id == room_id && item.event_id == event_id));
    if normalized.len() == before {
        return Err(SavedMessagesFailureKind::NotSaved);
    }
    Ok(normalized)
}
