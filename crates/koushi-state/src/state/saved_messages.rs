//! Personal saved messages / bookmarks state (#60).
//!
//! Backed by private global Matrix `account_data` (`app.koushi.saved_messages`)
//! storing `{ room_id, event_id, ts }` references only — never message bodies,
//! snippets, senders, room names, or any decrypted/plaintext-derived content.

use std::fmt;

use serde::{Deserialize, Serialize};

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
            .finish()
    }
}

pub fn validate_saved_message_target(
    _room_id: &str,
    _event_id: &str,
) -> Result<(), SavedMessagesFailureKind> {
    Ok(())
}

pub fn normalize_saved_messages(items: Vec<SavedMessageItem>) -> Vec<SavedMessageItem> {
    items
}

pub fn apply_save_to_saved_messages(
    items: Vec<SavedMessageItem>,
    _room_id: &str,
    _event_id: &str,
    _ts: u64,
) -> Result<(Vec<SavedMessageItem>, bool), SavedMessagesFailureKind> {
    Ok((items, false))
}

pub fn apply_unsave_to_saved_messages(
    items: Vec<SavedMessageItem>,
    _room_id: &str,
    _event_id: &str,
) -> Result<Vec<SavedMessageItem>, SavedMessagesFailureKind> {
    Ok(items)
}
