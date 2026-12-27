use crate::{ComposerDraftRevision, OperationFailureKind, SubmissionId};
use crate::{
    effect::{AppEffect, UiEvent},
    state::{
        AppError, AppState, ComposerMode, ComposerState, FocusedContextState,
        PendingComposerSendKind, RoomSummary, ThreadAttentionState, ThreadOpenIntent,
        ThreadPaneState, ThreadRootAttention, ThreadsListScope, ThreadsListState,
        sort_threads_list_items,
    },
};

use super::is_session_ready;

pub(crate) fn handle_thread_submission_accepted(
    state: &mut AppState,
    submission_id: SubmissionId,
    room_id: String,
    root_event_id: String,
    transaction_id: String,
    draft_revision: ComposerDraftRevision,
) -> Vec<AppEffect> {
    if !is_session_ready(state) {
        return Vec::new();
    }
    if state
        .timeline
        .submission_registry
        .accepted_submission_ids
        .contains(&submission_id)
        || state
            .timeline
            .submission_registry
            .settled_submission_ids
            .contains(&submission_id)
    {
        return Vec::new();
    }
    state.timeline.submission_registry.remember_accepted(
        submission_id.clone(),
        transaction_id.clone(),
        crate::ComposerSubmissionTarget::Thread {
            room_id: room_id.clone(),
            root_event_id: root_event_id.clone(),
        },
    );
    if ComposerDraftRevision::checked_successor(
        state
            .composer_drafts
            .thread_revision(&room_id, &root_event_id),
        draft_revision,
    )
    .is_err()
    {
        return Vec::new();
    }
    let accepted_composer = state
        .composer_drafts
        .composer_for_thread(&room_id, &root_event_id);
    let ThreadPaneState::Open {
        room_id: open_room_id,
        root_event_id: open_root_event_id,
        intent,
        composer,
        ..
    } = &mut state.thread
    else {
        return Vec::new();
    };
    if open_room_id != &room_id
        || open_root_event_id != &root_event_id
        || composer.pending_submission_id.is_some()
        || composer.pending_transaction_id.is_some()
        || composer.accepted_submission_ids.contains(&submission_id)
    {
        return Vec::new();
    }
    composer.remember_accepted_submission(submission_id.clone());
    composer.pending_submission_id = Some(submission_id);
    composer.pending_transaction_id = Some(transaction_id);
    composer.pending_send_kind = Some(pending_send_kind_for(composer));
    composer.draft = accepted_composer.draft;
    composer.document = accepted_composer.document;
    composer.draft_revision = accepted_composer.draft_revision;
    composer.last_accepted_clear_revision = accepted_composer.last_accepted_clear_revision;
    *intent = ThreadOpenIntent::ExistingThread;
    vec![AppEffect::EmitUiEvent(UiEvent::ThreadChanged)]
}

/// #1643: the pending kind captures the composer mode at submission time, so a
/// completion can tell a reply send from a plain thread message.
fn pending_send_kind_for(composer: &ComposerState) -> PendingComposerSendKind {
    match &composer.mode {
        ComposerMode::Plain => PendingComposerSendKind::Plain,
        ComposerMode::Reply {
            in_reply_to_event_id,
        } => PendingComposerSendKind::Reply {
            in_reply_to_event_id: in_reply_to_event_id.clone(),
        },
    }
}

/// Return to `Plain` only when the completed send was a reply to the target
/// that is still current; a plain send or a newer target keeps the mode.
pub(crate) fn settle_thread_reply_mode(
    composer: &mut ComposerState,
    pending_kind: Option<PendingComposerSendKind>,
) {
    if let Some(PendingComposerSendKind::Reply {
        in_reply_to_event_id,
    }) = pending_kind
        && composer.mode
            == (ComposerMode::Reply {
                in_reply_to_event_id,
            })
    {
        composer.mode = ComposerMode::Plain;
    }
}

pub(crate) fn handle_thread_composer_reply_target_selected(
    state: &mut AppState,
    room_id: String,
    root_event_id: String,
    event_id: String,
) -> Vec<AppEffect> {
    if !is_session_ready(state) || !open_thread_is(state, &room_id, &root_event_id) {
        return Vec::new();
    }
    // #1906: the reply relation is part of the stored thread draft, so it
    // survives reopening that thread. `set_reply_target` keeps it only while
    // the draft has content.
    state.composer_drafts.set_reply_target(
        &crate::ComposerTarget::Thread {
            room_id: room_id.clone(),
            root_event_id: root_event_id.clone(),
        },
        Some(event_id.clone()),
    );
    if let ThreadPaneState::Open { composer, .. } = &mut state.thread {
        composer.mode = ComposerMode::Reply {
            in_reply_to_event_id: event_id,
        };
    }
    vec![AppEffect::EmitUiEvent(UiEvent::ThreadChanged)]
}

pub(crate) fn handle_thread_composer_reply_cancelled(
    state: &mut AppState,
    room_id: String,
    root_event_id: String,
) -> Vec<AppEffect> {
    if !open_thread_is(state, &room_id, &root_event_id) {
        return Vec::new();
    }
    let ThreadPaneState::Open { composer, .. } = &state.thread else {
        return Vec::new();
    };
    if composer.mode == ComposerMode::Plain {
        return Vec::new();
    }
    // #1906: cancelling drops only the relation; the draft text stays.
    state.composer_drafts.set_reply_target(
        &crate::ComposerTarget::Thread {
            room_id: room_id.clone(),
            root_event_id: root_event_id.clone(),
        },
        None,
    );
    if let ThreadPaneState::Open { composer, .. } = &mut state.thread {
        composer.mode = ComposerMode::Plain;
    }
    vec![AppEffect::EmitUiEvent(UiEvent::ThreadChanged)]
}

/// Whether `room_id` / `root_event_id` is this state's open thread.
fn open_thread_is(state: &AppState, room_id: &str, root_event_id: &str) -> bool {
    matches!(
        &state.thread,
        ThreadPaneState::Open {
            room_id: open_room_id,
            root_event_id: open_root_event_id,
            ..
        } if open_room_id == room_id && open_root_event_id == root_event_id
    )
}

pub(crate) fn handle_thread_composer_draft_changed(
    state: &mut AppState,
    room_id: String,
    root_event_id: String,
    document: crate::ComposerDocument,
    revision: ComposerDraftRevision,
) -> Vec<AppEffect> {
    if !is_session_ready(state) || !state.rooms.iter().any(|room| room.room_id == room_id) {
        return Vec::new();
    }
    if !matches!(
        state.composer_drafts.apply_thread_draft(
            room_id.clone(),
            root_event_id.clone(),
            document.clone(),
            revision,
        ),
        Ok(true)
    ) {
        return Vec::new();
    }

    match &mut state.thread {
        ThreadPaneState::Open {
            room_id: open_room_id,
            root_event_id: open_root_event_id,
            composer,
            ..
        } if open_room_id == &room_id && open_root_event_id == &root_event_id => {
            composer.draft = document.plain_body();
            composer.document = document;
            composer.draft_revision = revision;
            // #1906: emptying the thread draft drops its reply relation; a
            // reply selected before the text arrived is stored with the text.
            let target = crate::ComposerTarget::Thread {
                room_id: room_id.clone(),
                root_event_id: root_event_id.clone(),
            };
            let selected = match &composer.mode {
                ComposerMode::Plain => None,
                ComposerMode::Reply {
                    in_reply_to_event_id,
                } => Some(in_reply_to_event_id.clone()),
            };
            if composer.document.is_empty() {
                composer.mode = state.composer_drafts.reply_mode(&target);
            } else if let Some(event_id) = selected {
                state
                    .composer_drafts
                    .set_reply_target(&target, Some(event_id));
            }
            vec![AppEffect::EmitUiEvent(UiEvent::ThreadChanged)]
        }
        _ => Vec::new(),
    }
}

pub(crate) fn handle_thread_reply_submitted(
    state: &mut AppState,
    room_id: String,
    root_event_id: String,
    transaction_id: String,
    draft_revision: ComposerDraftRevision,
) -> Vec<AppEffect> {
    if !is_session_ready(state) {
        return Vec::new();
    }

    match &mut state.thread {
        ThreadPaneState::Open {
            room_id: open_room_id,
            root_event_id: open_root_event_id,
            composer,
            ..
        } if open_room_id == &room_id
            && open_root_event_id == &root_event_id
            && composer.pending_transaction_id.is_none() =>
        {
            composer.pending_transaction_id = Some(transaction_id);
            composer.pending_send_kind = Some(pending_send_kind_for(composer));
            let Ok(accepted_revision) = state.composer_drafts.advance_thread_revision(
                &room_id,
                &root_event_id,
                draft_revision,
            ) else {
                return Vec::new();
            };
            let accepted_composer = state
                .composer_drafts
                .composer_for_thread(&room_id, &root_event_id);
            composer.draft = accepted_composer.draft;
            composer.document = accepted_composer.document;
            composer.draft_revision = accepted_revision;
            composer.last_accepted_clear_revision = accepted_composer.last_accepted_clear_revision;
            vec![AppEffect::EmitUiEvent(UiEvent::ThreadChanged)]
        }
        _ => Vec::new(),
    }
}

pub(crate) fn handle_thread_reply_finished(
    state: &mut AppState,
    room_id: String,
    root_event_id: String,
    transaction_id: String,
) -> Vec<AppEffect> {
    if matches!(
        &state.thread,
        ThreadPaneState::Open { composer, .. } if composer.pending_submission_id.is_some()
    ) {
        return Vec::new();
    }
    if !is_session_ready(state) {
        return Vec::new();
    }

    match &mut state.thread {
        ThreadPaneState::Open {
            room_id: open_room_id,
            root_event_id: open_root_event_id,
            composer,
            ..
        } if open_room_id == &room_id
            && open_root_event_id == &root_event_id
            && composer.pending_transaction_id.as_deref() == Some(transaction_id.as_str()) =>
        {
            composer.pending_transaction_id = None;
            let pending_kind = composer.pending_send_kind.take();
            settle_thread_reply_mode(composer, pending_kind);
            vec![AppEffect::EmitUiEvent(UiEvent::ThreadChanged)]
        }
        _ => Vec::new(),
    }
}

pub(crate) fn handle_thread_reply_failed(
    state: &mut AppState,
    room_id: String,
    root_event_id: String,
    transaction_id: String,
    message: String,
) -> Vec<AppEffect> {
    if matches!(
        &state.thread,
        ThreadPaneState::Open { composer, .. } if composer.pending_submission_id.is_some()
    ) {
        return Vec::new();
    }
    if !is_session_ready(state) {
        return Vec::new();
    }

    match &mut state.thread {
        ThreadPaneState::Open {
            room_id: open_room_id,
            root_event_id: open_root_event_id,
            composer,
            ..
        } if open_room_id == &room_id
            && open_root_event_id == &root_event_id
            && composer.pending_transaction_id.as_deref() == Some(transaction_id.as_str()) =>
        {
            composer.pending_transaction_id = None;
            composer.pending_send_kind = None;
            state.errors.push(AppError {
                code: "send_text_failed".to_owned(),
                message,
                recoverable: true,
                reason: None,
            });
            vec![
                AppEffect::EmitUiEvent(UiEvent::ThreadChanged),
                AppEffect::EmitUiEvent(UiEvent::ErrorChanged),
            ]
        }
        _ => Vec::new(),
    }
}

pub(crate) fn handle_open_thread(
    state: &mut AppState,
    room_id: String,
    root_event_id: String,
    intent: ThreadOpenIntent,
) -> Vec<AppEffect> {
    if !is_session_ready(state) || state.timeline.room_id.as_deref() != Some(room_id.as_str()) {
        return Vec::new();
    }

    state.upload_staging.clear_thread_targets_for_room(&room_id);
    state.thread = match &intent {
        ThreadOpenIntent::ExistingThread | ThreadOpenIntent::PinnedReply { .. } => {
            ThreadPaneState::Opening {
                room_id: room_id.clone(),
                root_event_id: root_event_id.clone(),
                intent: intent.clone(),
            }
        }
        ThreadOpenIntent::NewThreadDraft => ThreadPaneState::Open {
            composer: state
                .composer_drafts
                .composer_for_thread(&room_id, &root_event_id),
            staged_uploads: state
                .upload_staging
                .items_for_target(&crate::ComposerTarget::Thread {
                    room_id: room_id.clone(),
                    root_event_id: root_event_id.clone(),
                }),
            room_id: room_id.clone(),
            root_event_id: root_event_id.clone(),
            intent: intent.clone(),
            is_subscribed: false,
        },
    };
    state.thread_attention = ThreadAttentionState::Tracking {
        room_id: room_id.clone(),
        root_event_id: root_event_id.clone(),
        notification_count: 0,
        highlight_count: 0,
        live_event_marker_count: 0,
    };
    vec![
        AppEffect::OpenThreadTimeline {
            room_id,
            root_event_id,
            intent,
        },
        AppEffect::EmitUiEvent(UiEvent::ThreadChanged),
    ]
}

pub(crate) fn handle_thread_subscribed(
    state: &mut AppState,
    room_id: String,
    root_event_id: String,
) -> Vec<AppEffect> {
    if !is_session_ready(state) {
        return Vec::new();
    }
    if let ThreadPaneState::Open {
        room_id: open_room_id,
        root_event_id: open_root_event_id,
        is_subscribed,
        ..
    } = &mut state.thread
    {
        if open_room_id != &room_id || open_root_event_id != &root_event_id || *is_subscribed {
            return Vec::new();
        }
        *is_subscribed = true;
        return vec![AppEffect::EmitUiEvent(UiEvent::ThreadChanged)];
    }
    let ThreadPaneState::Opening {
        room_id: opening_room_id,
        root_event_id: opening_root_event_id,
        intent,
    } = &state.thread
    else {
        return Vec::new();
    };
    if opening_room_id != &room_id || opening_root_event_id != &root_event_id {
        return Vec::new();
    }
    let intent = intent.clone();

    let staged_uploads = state
        .upload_staging
        .items_for_target(&crate::ComposerTarget::Thread {
            room_id: room_id.clone(),
            root_event_id: root_event_id.clone(),
        });
    state.thread = ThreadPaneState::Open {
        composer: state
            .composer_drafts
            .composer_for_thread(&room_id, &root_event_id),
        room_id,
        root_event_id,
        intent,
        is_subscribed: true,
        staged_uploads,
    };
    vec![AppEffect::EmitUiEvent(UiEvent::ThreadChanged)]
}

pub(crate) fn handle_thread_activity_observed(
    state: &mut AppState,
    room_id: String,
    root_event_id: String,
) -> Vec<AppEffect> {
    if !is_session_ready(state)
        || !promote_matching_thread_intent(&mut state.thread, &room_id, &root_event_id)
    {
        return Vec::new();
    }
    vec![AppEffect::EmitUiEvent(UiEvent::ThreadChanged)]
}

fn promote_matching_thread_intent(
    thread: &mut ThreadPaneState,
    room_id: &str,
    root_event_id: &str,
) -> bool {
    let (open_room_id, open_root_event_id, intent) = match thread {
        ThreadPaneState::Opening {
            room_id,
            root_event_id,
            intent,
        }
        | ThreadPaneState::Open {
            room_id,
            root_event_id,
            intent,
            ..
        } => (room_id, root_event_id, intent),
        ThreadPaneState::Closed | ThreadPaneState::Failed { .. } => return false,
    };
    if open_room_id != room_id
        || open_root_event_id != root_event_id
        || matches!(
            intent,
            ThreadOpenIntent::ExistingThread | ThreadOpenIntent::PinnedReply { .. }
        )
    {
        return false;
    }
    *intent = ThreadOpenIntent::ExistingThread;
    true
}

pub(crate) fn handle_thread_subscription_failed(
    state: &mut AppState,
    room_id: String,
    root_event_id: String,
    _message: String,
    failure_kind: OperationFailureKind,
) -> Vec<AppEffect> {
    if !is_session_ready(state) {
        return Vec::new();
    }
    let matches_pending_subscription = match &state.thread {
        ThreadPaneState::Opening {
            room_id: opening_room_id,
            root_event_id: opening_root_event_id,
            ..
        } => opening_room_id == &room_id && opening_root_event_id == &root_event_id,
        ThreadPaneState::Open {
            room_id: open_room_id,
            root_event_id: open_root_event_id,
            is_subscribed,
            ..
        } => open_room_id == &room_id && open_root_event_id == &root_event_id && !*is_subscribed,
        ThreadPaneState::Closed | ThreadPaneState::Failed { .. } => false,
    };
    if !matches_pending_subscription {
        return Vec::new();
    }

    let intent = match &state.thread {
        ThreadPaneState::Opening { intent, .. } | ThreadPaneState::Open { intent, .. } => {
            intent.clone()
        }
        ThreadPaneState::Closed | ThreadPaneState::Failed { .. } => unreachable!(),
    };
    state.upload_staging.clear_thread_targets_for_room(&room_id);
    state.thread = ThreadPaneState::Failed {
        room_id,
        root_event_id,
        intent,
        failure_kind,
    };
    state.thread_attention = ThreadAttentionState::Closed;
    state.errors.push(AppError {
        code: "thread_subscription_failed".to_owned(),
        message: "Matrix thread subscription failed".to_owned(),
        recoverable: true,
        reason: None,
    });
    vec![
        AppEffect::EmitUiEvent(UiEvent::ThreadChanged),
        AppEffect::EmitUiEvent(UiEvent::ErrorChanged),
    ]
}

pub(crate) fn handle_thread_attention_updated(
    state: &mut AppState,
    room_id: String,
    root_event_id: String,
    notification_count: u64,
    highlight_count: u64,
    live_event_marker_count: u64,
) -> Vec<AppEffect> {
    if !is_session_ready(state)
        || !matches!(
            &state.thread_attention,
            ThreadAttentionState::Tracking {
                room_id: tracking_room_id,
                root_event_id: tracking_root_event_id,
                ..
            } if tracking_room_id == &room_id
                && tracking_root_event_id == &root_event_id
        )
    {
        return Vec::new();
    }

    let next = ThreadAttentionState::Tracking {
        room_id,
        root_event_id,
        notification_count,
        highlight_count,
        live_event_marker_count,
    };
    if state.thread_attention == next {
        return Vec::new();
    }

    state.thread_attention = next;
    vec![AppEffect::EmitUiEvent(UiEvent::ThreadChanged)]
}

pub(crate) fn handle_close_thread(state: &mut AppState) -> Vec<AppEffect> {
    if !is_session_ready(state) || state.thread == ThreadPaneState::Closed {
        return Vec::new();
    }

    if let ThreadPaneState::Open { room_id, .. }
    | ThreadPaneState::Opening { room_id, .. }
    | ThreadPaneState::Failed { room_id, .. } = &state.thread
    {
        state.upload_staging.clear_thread_targets_for_room(room_id);
    }
    state.thread = ThreadPaneState::Closed;
    state.thread_attention = ThreadAttentionState::Closed;
    vec![AppEffect::EmitUiEvent(UiEvent::ThreadChanged)]
}

pub(crate) fn handle_open_focused_context(
    state: &mut AppState,
    room_id: String,
    event_id: String,
) -> Vec<AppEffect> {
    if !is_session_ready(state) || state.timeline.room_id.as_deref() != Some(room_id.as_str()) {
        return Vec::new();
    }

    state.focused_context = FocusedContextState::Opening {
        room_id: room_id.clone(),
        event_id: event_id.clone(),
    };
    vec![AppEffect::OpenFocusedTimeline { room_id, event_id }]
}

pub(crate) fn handle_focused_context_subscribed(
    state: &mut AppState,
    room_id: String,
    event_id: String,
) -> Vec<AppEffect> {
    if !is_session_ready(state)
        || !matches!(
            &state.focused_context,
            FocusedContextState::Opening {
                room_id: opening_room_id,
                event_id: opening_event_id,
            } if opening_room_id == &room_id && opening_event_id == &event_id
        )
    {
        return Vec::new();
    }

    state.focused_context = FocusedContextState::Open {
        room_id,
        event_id,
        is_subscribed: true,
    };
    Vec::new()
}

pub(crate) fn handle_focused_context_subscription_failed(
    state: &mut AppState,
    room_id: String,
    event_id: String,
    _message: String,
) -> Vec<AppEffect> {
    if !is_session_ready(state)
        || !matches!(
            &state.focused_context,
            FocusedContextState::Opening {
                room_id: opening_room_id,
                event_id: opening_event_id,
            } if opening_room_id == &room_id && opening_event_id == &event_id
        )
    {
        return Vec::new();
    }

    state.focused_context = FocusedContextState::Closed;
    state.errors.push(AppError {
        code: "focused_context_subscription_failed".to_owned(),
        message: "Matrix focused context subscription failed".to_owned(),
        recoverable: true,
        reason: None,
    });
    vec![AppEffect::EmitUiEvent(UiEvent::ErrorChanged)]
}

pub(crate) fn handle_close_focused_context(state: &mut AppState) -> Vec<AppEffect> {
    if !is_session_ready(state) {
        return Vec::new();
    }

    // #161: jump-to-date renders the focused timeline in the main pane, marked by
    // `main_timeline_anchor`. Closing the focused context therefore also returns
    // the main pane to the live timeline (live-edge control), independent of the
    // right-panel focused-context state. When leaving the anchored view, drop the
    // room's persisted scroll anchor so the live timeline pins to the live edge
    // (bottom) instead of restoring a stale pre-jump scroll position.
    if state.navigation.main_timeline_anchor.take().is_some()
        && let Some(room_id) = state.navigation.active_room_id.clone()
    {
        state.navigation.room_scroll_anchors.remove(&room_id);
    }

    if state.focused_context == FocusedContextState::Closed {
        return Vec::new();
    }
    state.focused_context = FocusedContextState::Closed;
    Vec::new()
}

pub(crate) fn handle_open_threads_list(
    state: &mut AppState,
    request_id: u64,
    room_id: String,
) -> Vec<AppEffect> {
    if !is_session_ready(state) {
        return Vec::new();
    }
    let scope = ThreadsListScope::from_scope_key(&room_id);
    match &scope {
        ThreadsListScope::Room {
            room_id: target_room_id,
        } if state.navigation.active_room_id.as_deref() != Some(target_room_id.as_str()) => {
            return Vec::new();
        }
        ThreadsListScope::Home if state.navigation.active_space_id.is_some() => return Vec::new(),
        ThreadsListScope::Space { space_id }
            if state.navigation.active_space_id.as_deref() != Some(space_id.as_str()) =>
        {
            return Vec::new();
        }
        _ => {}
    }
    if state.threads_list.room_id() == Some(room_id.as_str())
        && matches!(state.threads_list, ThreadsListState::Loading { .. })
    {
        return Vec::new();
    }
    let room_ids = match &scope {
        ThreadsListScope::Room { room_id } => vec![room_id.clone()],
        ThreadsListScope::Home => state
            .rooms
            .iter()
            .map(|room| room.room_id.clone())
            .collect(),
        ThreadsListScope::Space { space_id } => {
            let Some(space) = state
                .spaces
                .iter()
                .find(|space| space.space_id == *space_id)
            else {
                return Vec::new();
            };
            state
                .rooms
                .iter()
                .filter(|room| space.child_room_ids.contains(&room.room_id))
                .map(|room| room.room_id.clone())
                .collect()
        }
    };
    state.threads_list = ThreadsListState::Loading {
        room_id: room_id.clone(),
        request_id,
    };
    let subscribe_effect = match scope {
        ThreadsListScope::Room { .. } => AppEffect::SubscribeThreadsList {
            request_id,
            room_id,
        },
        scope => AppEffect::SubscribeThreadsListScoped {
            request_id,
            scope,
            room_ids,
        },
    };
    vec![
        subscribe_effect,
        AppEffect::EmitUiEvent(UiEvent::ThreadsListChanged),
    ]
}

pub(crate) fn handle_threads_list_opened(
    state: &mut AppState,
    request_id: u64,
    room_id: String,
    mut items: Vec<crate::state::ThreadsListItem>,
    end_reached: bool,
) -> Vec<AppEffect> {
    if !is_session_ready(state) {
        return Vec::new();
    }
    if state.threads_list.request_id() != Some(request_id) {
        return Vec::new();
    }
    sort_threads_list_items(&mut items, state.settings.values.thread_list_order);
    apply_thread_unread(state, &mut items);
    append_observed_unread_roots(state, &room_id, &mut items);
    state.threads_list = ThreadsListState::Open {
        room_id,
        request_id,
        items,
        is_paginating: false,
        end_reached,
    };
    vec![AppEffect::EmitUiEvent(UiEvent::ThreadsListChanged)]
}

pub(crate) fn handle_threads_list_updated(
    state: &mut AppState,
    request_id: u64,
    room_id: String,
    mut items: Vec<crate::state::ThreadsListItem>,
    is_paginating: bool,
    end_reached: bool,
) -> Vec<AppEffect> {
    if !is_session_ready(state) {
        return Vec::new();
    }
    if state.threads_list.request_id() != Some(request_id) {
        return Vec::new();
    }
    sort_threads_list_items(&mut items, state.settings.values.thread_list_order);
    apply_thread_unread(state, &mut items);
    append_observed_unread_roots(state, &room_id, &mut items);
    state.threads_list = ThreadsListState::Open {
        room_id,
        request_id,
        items,
        is_paginating,
        end_reached,
    };
    vec![AppEffect::EmitUiEvent(UiEvent::ThreadsListChanged)]
}

pub(crate) fn handle_threads_list_pagination_completed(
    state: &mut AppState,
    request_id: u64,
    room_id: String,
    mut items: Vec<crate::state::ThreadsListItem>,
    end_reached: bool,
) -> Vec<AppEffect> {
    if !is_session_ready(state) {
        return Vec::new();
    }
    if state.threads_list.request_id() != Some(request_id) {
        return Vec::new();
    }
    sort_threads_list_items(&mut items, state.settings.values.thread_list_order);
    apply_thread_unread(state, &mut items);
    append_observed_unread_roots(state, &room_id, &mut items);
    state.threads_list = ThreadsListState::Open {
        room_id,
        request_id,
        items,
        is_paginating: false,
        end_reached,
    };
    vec![AppEffect::EmitUiEvent(UiEvent::ThreadsListChanged)]
}

pub(crate) fn handle_threads_list_failed(
    state: &mut AppState,
    request_id: u64,
    room_id: String,
    failure_kind: crate::state::OperationFailureKind,
) -> Vec<AppEffect> {
    if !is_session_ready(state) {
        return Vec::new();
    }
    if state.threads_list.request_id() != Some(request_id) {
        return Vec::new();
    }
    let mut items = match &state.threads_list {
        ThreadsListState::Open { items, .. } => items.clone(),
        _ => Vec::new(),
    };
    apply_thread_unread(state, &mut items);
    append_observed_unread_roots(state, &room_id, &mut items);
    state.threads_list = ThreadsListState::Failed {
        room_id,
        request_id,
        failure_kind,
        items,
    };
    vec![AppEffect::EmitUiEvent(UiEvent::ThreadsListChanged)]
}

/// #1259: stamp the per-root SDK thread-cache unread onto the Threads-list rows.
fn apply_thread_unread(
    state: &crate::state::AppState,
    items: &mut [crate::state::ThreadsListItem],
) {
    for item in items.iter_mut() {
        item.unread_count = state
            .thread_unread
            .get(&(item.room_id.clone(), item.root_event_id.clone()))
            .map(|attention| attention.unread)
            .unwrap_or(0);
    }
}

/// Every unread count in a room badge must have a selectable root in the
/// Threads list, including roots beyond the service's current page. A blank
/// sender marks a temporary row; the service replaces it with full metadata
/// when pagination reaches that root.
fn append_observed_unread_roots(
    state: &AppState,
    scope_key: &str,
    items: &mut Vec<crate::state::ThreadsListItem>,
) {
    let scope = ThreadsListScope::from_scope_key(scope_key);
    let missing: Vec<_> = state
        .thread_unread
        .iter()
        .filter(|((room_id, root_id), attention)| {
            attention.unread > 0
                && state.rooms.iter().any(|room| room.room_id == *room_id)
                && match &scope {
                    ThreadsListScope::Room { room_id: target } => target == room_id,
                    ThreadsListScope::Home => true,
                    ThreadsListScope::Space { space_id } => state.spaces.iter().any(|space| {
                        space.space_id == *space_id && space.child_room_ids.contains(room_id)
                    }),
                }
                && !items
                    .iter()
                    .any(|item| item.room_id == *room_id && item.root_event_id == *root_id)
        })
        .map(
            |((room_id, root_id), attention)| crate::state::ThreadsListItem {
                root_preview_formulas: Vec::new(),
                latest_preview_formulas: Vec::new(),
                room_id: room_id.clone(),
                root_event_id: root_id.clone(),
                root_sender: String::new(),
                root_sender_label: None,
                root_body_preview: None,
                root_timestamp_ms: None,
                latest_event_id: None,
                latest_sender: None,
                latest_sender_label: None,
                latest_body_preview: None,
                latest_timestamp_ms: None,
                reply_count: 0,
                unread_count: attention.unread,
            },
        )
        .collect();
    items.splice(0..0, missing);
}

/// #1238: recompute one room's thread badge fields from the per-root values the
/// reducer holds. Only the summed room totals reach a badge; the per-root values
/// themselves are the Threads-list projection.
pub(crate) fn refresh_room_thread_badge_totals(state: &mut AppState, room_id: &str) {
    let mut unread = 0u64;
    let mut highlight = 0u64;
    for ((entry_room_id, _), attention) in state.thread_unread.iter() {
        if entry_room_id != room_id {
            continue;
        }
        unread += u64::from(attention.unread);
        highlight += u64::from(attention.highlight);
    }
    let needs_update = state
        .rooms
        .iter()
        .find(|room| room.room_id == room_id)
        .is_some_and(|room| {
            room.thread_unread_count != unread || room.thread_highlight_count != highlight
        });
    if needs_update && let Some(room) = state.room_mut(room_id) {
        room.thread_unread_count = unread;
        room.thread_highlight_count = highlight;
    }
}

/// #1238: apply the reducer-held thread totals to a freshly projected room list.
/// A room-list snapshot never carries these fields, so they are re-derived rather
/// than dropped; rooms that left the list simply stop carrying a total.
pub(crate) fn apply_thread_badge_totals(
    thread_unread: &crate::state::SharedMap<(String, String), ThreadRootAttention>,
    rooms: &mut [RoomSummary],
) {
    for room in rooms.iter_mut() {
        let mut unread = 0u64;
        let mut highlight = 0u64;
        for ((room_id, _), attention) in thread_unread.iter() {
            if room_id != &room.room_id {
                continue;
            }
            unread += u64::from(attention.unread);
            highlight += u64::from(attention.highlight);
        }
        room.thread_unread_count = unread;
        room.thread_highlight_count = highlight;
    }
}

/// #2216: clear every per-root thread unread this device has observed for a
/// room after the room-wide read succeeded. The receipt is unthreaded, so it
/// also covers roots that were never opened and therefore have no entry here;
/// removing the known entries and zeroing known Threads-list rows is the local
/// projection of that write, not a claim that these were the only threads.
pub(crate) fn clear_room_thread_unread(state: &mut AppState, room_id: &str) -> bool {
    let entries_before = state.thread_unread.len();
    state
        .thread_unread
        .retain(|(entry_room_id, _), _| entry_room_id != room_id);
    let mut changed = state.thread_unread.len() != entries_before;

    if let ThreadsListState::Open { items, .. } | ThreadsListState::Failed { items, .. } =
        &mut state.threads_list
    {
        for item in items.iter_mut().filter(|item| item.room_id == room_id) {
            if item.unread_count != 0 {
                item.unread_count = 0;
                changed = true;
            }
        }
        // A placeholder row exists only to make an observed unread root
        // selectable; once it is read and has no metadata there is nothing to
        // select.
        let items_before = items.len();
        items.retain(|item| item.room_id != room_id || !item.root_sender.is_empty());
        changed |= items.len() != items_before;
    }

    let totals_before = state
        .rooms
        .iter()
        .find(|room| room.room_id == room_id)
        .map(|room| (room.thread_unread_count, room.thread_highlight_count));
    refresh_room_thread_badge_totals(state, room_id);
    changed |= totals_before.is_some_and(|(unread, highlight)| {
        state
            .rooms
            .iter()
            .find(|room| room.room_id == room_id)
            .is_some_and(|room| {
                room.thread_unread_count != unread || room.thread_highlight_count != highlight
            })
    });
    changed
}

pub(crate) fn handle_thread_unread_observed(
    state: &mut AppState,
    room_id: String,
    root_event_id: String,
    unread: u32,
    highlight: u32,
) -> Vec<AppEffect> {
    if !is_session_ready(state) {
        return Vec::new();
    }
    // A late thread-cache observation must not repopulate a room that has
    // already left the authoritative joined-room projection.
    if !state.rooms.iter().any(|room| room.room_id == room_id)
        || state.room_list.locally_left_room_ids.contains(&room_id)
    {
        return Vec::new();
    }
    let key = (room_id, root_event_id);
    let next = ThreadRootAttention { unread, highlight };
    let previous = state.thread_unread.get(&key).copied().unwrap_or_default();
    if previous == next {
        return Vec::new();
    }
    if next.is_empty() {
        state.thread_unread.remove(&key);
    } else {
        state.thread_unread.insert(key.clone(), next);
    }
    let mut changed = false;
    if let ThreadsListState::Open { items, .. } | ThreadsListState::Failed { items, .. } =
        &mut state.threads_list
    {
        for item in items.iter_mut() {
            if item.room_id == key.0 && item.root_event_id == key.1 {
                item.unread_count = unread;
                changed = true;
            }
        }
    }
    let scope = match &state.threads_list {
        ThreadsListState::Open { room_id, .. } | ThreadsListState::Failed { room_id, .. } => {
            Some(room_id.clone())
        }
        _ => None,
    };
    if let Some(scope) = scope {
        let before = match &state.threads_list {
            ThreadsListState::Open { items, .. } | ThreadsListState::Failed { items, .. } => {
                items.clone()
            }
            _ => Vec::new(),
        };
        let mut next = before.clone();
        next.retain(|item| !item.root_sender.is_empty() || item.unread_count > 0);
        append_observed_unread_roots(state, &scope, &mut next);
        if next != before {
            if let ThreadsListState::Open { items, .. } | ThreadsListState::Failed { items, .. } =
                &mut state.threads_list
            {
                *items = next;
            }
            changed = true;
        }
    }
    let room_before = state
        .rooms
        .iter()
        .find(|room| room.room_id == key.0)
        .map(|room| (room.thread_unread_count, room.thread_highlight_count));
    refresh_room_thread_badge_totals(state, &key.0);
    let room_changed = room_before.is_some_and(|(unread_before, highlight_before)| {
        state
            .rooms
            .iter()
            .find(|room| room.room_id == key.0)
            .is_some_and(|room| {
                (room.thread_unread_count, room.thread_highlight_count)
                    != (unread_before, highlight_before)
            })
    });
    let mut effects = Vec::new();
    if room_changed {
        super::recompute_room_list_projection(state);
        effects.push(AppEffect::EmitUiEvent(UiEvent::RoomListChanged));
        // The native badge shares the room's verified main+thread total.
        // A thread cache observation is not a new message notification.
        let (native_changed, diagnostic) =
            super::native_attention::recompute_native_attention_from_rooms(
                state,
                crate::state::NativeAttentionObservationKind::InitialSync,
            );
        effects.push(diagnostic);
        if native_changed {
            effects.push(AppEffect::EmitUiEvent(UiEvent::NativeAttentionChanged));
        }
    }
    if changed {
        effects.push(AppEffect::EmitUiEvent(UiEvent::ThreadsListChanged));
    }
    effects
}

pub(crate) fn handle_paginate_threads_list(
    state: &mut AppState,
    request_id: u64,
    room_id: String,
) -> Vec<AppEffect> {
    if !is_session_ready(state) {
        return Vec::new();
    }
    match &mut state.threads_list {
        ThreadsListState::Open {
            room_id: open_room_id,
            request_id: open_request_id,
            is_paginating,
            end_reached,
            ..
        } if open_room_id == &room_id
            && request_id > *open_request_id
            && !*is_paginating
            && !*end_reached =>
        {
            *open_request_id = request_id;
            *is_paginating = true;
        }
        _ => return Vec::new(),
    }
    vec![
        AppEffect::PaginateThreadsList {
            request_id,
            room_id,
        },
        AppEffect::EmitUiEvent(UiEvent::ThreadsListChanged),
    ]
}

pub(crate) fn handle_close_threads_list(state: &mut AppState) -> Vec<AppEffect> {
    if state.threads_list == ThreadsListState::Closed {
        return Vec::new();
    }
    state.threads_list = ThreadsListState::Closed;
    vec![
        AppEffect::UnsubscribeThreadsList,
        AppEffect::EmitUiEvent(UiEvent::ThreadsListChanged),
    ]
}

pub(crate) fn handle_thread_root_projection_observed(
    state: &mut AppState,
    room_id: String,
    root_event_id: String,
    activity_event_id: String,
    activity_timestamp_ms: Option<u64>,
) -> Vec<AppEffect> {
    if !is_session_ready(state) {
        return Vec::new();
    }
    if !state.thread_root_projections.observe(
        room_id,
        root_event_id,
        activity_event_id,
        activity_timestamp_ms,
    ) {
        return Vec::new();
    }
    vec![AppEffect::EmitUiEvent(UiEvent::ThreadChanged)]
}

pub(crate) fn handle_thread_root_projection_ready(
    state: &mut AppState,
    room_id: String,
    root_event_id: String,
    activity_event_id: String,
    activity_timestamp_ms: Option<u64>,
) -> Vec<AppEffect> {
    if !is_session_ready(state) {
        return Vec::new();
    }
    state
        .thread_root_projections
        .mark_ready(
            room_id,
            root_event_id,
            activity_event_id,
            activity_timestamp_ms,
        )
        .then_some(AppEffect::EmitUiEvent(UiEvent::ThreadChanged))
        .into_iter()
        .collect()
}

pub(crate) fn handle_thread_root_projection_failed(
    state: &mut AppState,
    room_id: String,
    root_event_id: String,
    activity_event_id: String,
    activity_timestamp_ms: Option<u64>,
    failure_kind: crate::state::OperationFailureKind,
) -> Vec<AppEffect> {
    if !is_session_ready(state) {
        return Vec::new();
    }
    state
        .thread_root_projections
        .mark_failed(
            room_id,
            root_event_id,
            activity_event_id,
            activity_timestamp_ms,
            failure_kind,
        )
        .then_some(AppEffect::EmitUiEvent(UiEvent::ThreadChanged))
        .into_iter()
        .collect()
}

pub(crate) fn handle_thread_root_projection_cleared(
    state: &mut AppState,
    room_id: String,
    root_event_id: String,
) -> Vec<AppEffect> {
    if !is_session_ready(state) {
        return Vec::new();
    }
    state
        .thread_root_projections
        .clear(&room_id, &root_event_id)
        .then_some(AppEffect::EmitUiEvent(UiEvent::ThreadChanged))
        .into_iter()
        .collect()
}

pub(crate) fn handle_thread_root_projections_cleared(
    state: &mut AppState,
    room_id: String,
) -> Vec<AppEffect> {
    if !is_session_ready(state) {
        return Vec::new();
    }
    state
        .thread_root_projections
        .clear_room(&room_id)
        .then_some(AppEffect::EmitUiEvent(UiEvent::ThreadChanged))
        .into_iter()
        .collect()
}
