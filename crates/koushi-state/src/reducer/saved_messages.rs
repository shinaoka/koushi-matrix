//! Reducer for personal saved messages (#60).

use crate::{
    effect::AppEffect,
    state::{AppState, SavedMessageItem, SavedMessagesFailureKind, SavedMessagesOperation},
};

pub(crate) fn handle_hydrated(
    _state: &mut AppState,
    _items: Vec<SavedMessageItem>,
) -> Vec<AppEffect> {
    Vec::new()
}

pub(crate) fn handle_load_requested(_state: &mut AppState, _request_id: u64) -> Vec<AppEffect> {
    Vec::new()
}

pub(crate) fn handle_loaded(
    _state: &mut AppState,
    _request_id: u64,
    _items: Vec<SavedMessageItem>,
) -> Vec<AppEffect> {
    Vec::new()
}

pub(crate) fn handle_load_failed(
    _state: &mut AppState,
    _request_id: u64,
    _failure_kind: SavedMessagesFailureKind,
) -> Vec<AppEffect> {
    Vec::new()
}

pub(crate) fn handle_save_requested(
    _state: &mut AppState,
    _request_id: u64,
    _room_id: String,
    _event_id: String,
) -> Vec<AppEffect> {
    Vec::new()
}

pub(crate) fn handle_unsave_requested(
    _state: &mut AppState,
    _request_id: u64,
    _room_id: String,
    _event_id: String,
) -> Vec<AppEffect> {
    Vec::new()
}

pub(crate) fn handle_operation_succeeded(
    _state: &mut AppState,
    _request_id: u64,
    _operation: SavedMessagesOperation,
    _items: Vec<SavedMessageItem>,
) -> Vec<AppEffect> {
    Vec::new()
}

pub(crate) fn handle_operation_failed(
    _state: &mut AppState,
    _request_id: u64,
    _operation: SavedMessagesOperation,
    _failure_kind: SavedMessagesFailureKind,
    _items: Option<Vec<SavedMessageItem>>,
) -> Vec<AppEffect> {
    Vec::new()
}
