//! Reducer for personal saved messages (#60).
//!
//! State-machine contract: docs/architecture/state-machine.md,
//! "Saved Messages". Loads are read-only; save/unsave mutations do not mutate
//! `items` optimistically — every completion reconciles from the authoritative
//! account-data read/write returned by `AccountActor`, including the completion
//! of a request that a newer Save/Unsave superseded (its write already landed).

use crate::{
    effect::{AppEffect, UiEvent},
    state::{
        AppState, SavedMessageItem, SavedMessagesFailureKind, SavedMessagesLoadState,
        SavedMessagesOperation, SavedMessagesOperationState, SavedMessagesPendingMutation,
        normalize_saved_messages, validate_saved_message_target,
    },
};

use super::is_session_ready;

fn changed() -> Vec<AppEffect> {
    vec![AppEffect::EmitUiEvent(UiEvent::SavedMessagesChanged)]
}

pub(crate) fn handle_hydrated(
    state: &mut AppState,
    items: Vec<SavedMessageItem>,
) -> Vec<AppEffect> {
    if !is_session_ready(state)
        || matches!(
            state.saved_messages.load,
            SavedMessagesLoadState::Loading { .. }
        )
    {
        return Vec::new();
    }
    state.saved_messages.items = normalize_saved_messages(items);
    state.saved_messages.load = SavedMessagesLoadState::Loaded;
    changed()
}

pub(crate) fn handle_load_requested(state: &mut AppState, request_id: u64) -> Vec<AppEffect> {
    if !is_session_ready(state) {
        return Vec::new();
    }
    state.saved_messages.load = SavedMessagesLoadState::Loading { request_id };
    changed()
}

pub(crate) fn handle_loaded(
    state: &mut AppState,
    request_id: u64,
    items: Vec<SavedMessageItem>,
) -> Vec<AppEffect> {
    if !is_session_ready(state)
        || state.saved_messages.load != (SavedMessagesLoadState::Loading { request_id })
    {
        return Vec::new();
    }
    state.saved_messages.items = normalize_saved_messages(items);
    state.saved_messages.load = SavedMessagesLoadState::Loaded;
    changed()
}

pub(crate) fn handle_load_failed(
    state: &mut AppState,
    request_id: u64,
    failure_kind: SavedMessagesFailureKind,
) -> Vec<AppEffect> {
    if state.saved_messages.load != (SavedMessagesLoadState::Loading { request_id }) {
        return Vec::new();
    }
    state.saved_messages.load = SavedMessagesLoadState::Failed {
        request_id,
        failure_kind,
    };
    changed()
}

pub(crate) fn handle_save_requested(
    state: &mut AppState,
    request_id: u64,
    room_id: String,
    event_id: String,
) -> Vec<AppEffect> {
    handle_mutation_requested(
        state,
        request_id,
        SavedMessagesOperation::Save,
        &room_id,
        &event_id,
    )
}

pub(crate) fn handle_unsave_requested(
    state: &mut AppState,
    request_id: u64,
    room_id: String,
    event_id: String,
) -> Vec<AppEffect> {
    handle_mutation_requested(
        state,
        request_id,
        SavedMessagesOperation::Unsave,
        &room_id,
        &event_id,
    )
}

fn handle_mutation_requested(
    state: &mut AppState,
    request_id: u64,
    operation: SavedMessagesOperation,
    room_id: &str,
    event_id: &str,
) -> Vec<AppEffect> {
    if !is_session_ready(state) {
        return Vec::new();
    }
    if let Err(failure_kind) = validate_saved_message_target(room_id, event_id) {
        state.saved_messages.operation = SavedMessagesOperationState::Failed {
            request_id,
            operation,
            failure_kind,
        };
        return changed();
    }
    let pending = SavedMessagesPendingMutation {
        request_id,
        operation,
    };
    if !state.saved_messages.pending_mutations.contains(&pending) {
        state.saved_messages.pending_mutations.push(pending);
    }
    state.saved_messages.operation = SavedMessagesOperationState::Working {
        request_id,
        operation,
    };
    changed()
}

/// Remove the settling request from `pending_mutations`.
///
/// Returns `false` when the completion is stale or a duplicate (not pending).
/// When the completion carries an authoritative list, every older pending
/// request is dropped too: its later completion would carry an older server
/// snapshot and must not regress `items`.
fn settle_pending_mutation(
    state: &mut AppState,
    request_id: u64,
    operation: SavedMessagesOperation,
    carries_items: bool,
) -> bool {
    let pending = &mut state.saved_messages.pending_mutations;
    let Some(index) = pending
        .iter()
        .position(|entry| entry.request_id == request_id && entry.operation == operation)
    else {
        return false;
    };
    if carries_items {
        pending.drain(..=index);
    } else {
        pending.remove(index);
    }
    true
}

fn reconcile_items(state: &mut AppState, items: Vec<SavedMessageItem>) {
    state.saved_messages.items = normalize_saved_messages(items);
    if !matches!(
        state.saved_messages.load,
        SavedMessagesLoadState::Loading { .. }
    ) {
        state.saved_messages.load = SavedMessagesLoadState::Loaded;
    }
}

fn is_active_mutation(
    state: &AppState,
    request_id: u64,
    operation: SavedMessagesOperation,
) -> bool {
    state.saved_messages.operation
        == (SavedMessagesOperationState::Working {
            request_id,
            operation,
        })
}

/// Settle a successful Save/Unsave.
///
/// The active request reconciles `items` and settles `operation`. A request
/// superseded by a newer Save/Unsave already wrote to the homeserver, so its
/// completion still reconciles `items` but leaves the newer `operation` alone.
pub(crate) fn handle_operation_succeeded(
    state: &mut AppState,
    request_id: u64,
    operation: SavedMessagesOperation,
    items: Vec<SavedMessageItem>,
) -> Vec<AppEffect> {
    if !is_session_ready(state) {
        return Vec::new();
    }
    let active = is_active_mutation(state, request_id, operation);
    let pending = settle_pending_mutation(state, request_id, operation, true);
    if !active && !pending {
        return Vec::new();
    }
    reconcile_items(state, items);
    if active {
        state.saved_messages.operation = SavedMessagesOperationState::Succeeded {
            request_id,
            operation,
        };
    }
    changed()
}

/// Settle a failed Save/Unsave.
///
/// `items` is the authoritative server list when one was read. The active
/// request settles `operation`; a superseded request only reconciles `items`.
pub(crate) fn handle_operation_failed(
    state: &mut AppState,
    request_id: u64,
    operation: SavedMessagesOperation,
    failure_kind: SavedMessagesFailureKind,
    items: Option<Vec<SavedMessageItem>>,
) -> Vec<AppEffect> {
    let active = is_active_mutation(state, request_id, operation);
    let pending = settle_pending_mutation(state, request_id, operation, items.is_some());
    if !active && !pending {
        return Vec::new();
    }
    if let Some(items) = items {
        reconcile_items(state, items);
    }
    if active {
        state.saved_messages.operation = SavedMessagesOperationState::Failed {
            request_id,
            operation,
            failure_kind,
        };
    }
    changed()
}
