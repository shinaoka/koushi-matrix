use super::timeline::{
    build_observe_timeline_viewport_command, build_open_timeline_at_timestamp_command,
    build_update_navigation_scroll_anchor_command,
};
use super::*;
use koushi_core::EventNavigationError;

#[derive(Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NavigationInput {
    Pointer,
    Keyboard,
    #[default]
    Programmatic,
    Notification,
}
impl NavigationInput {
    fn origin(self) -> koushi_diagnostics::NavigationOrigin {
        use koushi_diagnostics::NavigationOrigin as Origin;
        match self {
            Self::Pointer => Origin::RendererPointer,
            Self::Keyboard => Origin::RendererKeyboard,
            Self::Programmatic => Origin::RendererProgrammatic,
            Self::Notification => Origin::NativeNotification,
        }
    }
}

#[tauri::command]
pub async fn update_navigation_preference(
    account_tab_id: Option<String>,
    update: koushi_state::NavigationPreferenceUpdate,
    app: AppHandle,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandAdmission, String> {
    let request_id = next_request_id_for(state.inner(), account_tab_id.as_deref()).await?;
    let admission = submit_core_command_with_admission(
        state.inner(),
        build_update_navigation_preference_command(request_id, update),
    )
    .await?;
    update_qa_window_title_from_state(&app, state.inner()).await;
    Ok(admission)
}

#[tauri::command]
pub async fn select_space(
    account_tab_id: Option<String>,
    space_id: Option<String>,
    input: Option<NavigationInput>,
    app: AppHandle,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandAdmission, String> {
    let started = std::time::Instant::now();
    let requested_space_id = space_id.clone();
    let request_id = next_request_id_for(state.inner(), account_tab_id.as_deref()).await?;
    record(
        DiagnosticEvent::new(DiagnosticLevel::Debug, "desktop.space.transition", "submit")
            .field(DiagnosticField::request_id(
                "request_id",
                request_id.connection_id.0,
                request_id.sequence,
            ))
            .field(DiagnosticField::boolean(
                "target_present",
                requested_space_id.is_some(),
            )),
    );
    let connection = account_connection(state.inner(), account_tab_id.as_deref()).await?;
    let operation = connection.begin_navigation_operation_for_request(
        koushi_diagnostics::NavigationCause::SelectSpace,
        input.unwrap_or_default().origin(),
        request_id,
    );
    let admission = submit_core_command_with_admission(
        state.inner(),
        build_select_space_command(request_id, space_id),
    )
    .await?;
    update_qa_window_title_from_state(&app, state.inner()).await;
    record(
        DiagnosticEvent::new(
            DiagnosticLevel::Debug,
            "desktop.space.transition",
            "admitted",
        )
        .field(DiagnosticField::request_id(
            "request_id",
            request_id.connection_id.0,
            request_id.sequence,
        ))
        .field(DiagnosticField::milliseconds(
            "elapsed_ms",
            started.elapsed().as_millis(),
        )),
    );
    operation.finish(true);
    Ok(admission)
}

#[tauri::command]
pub async fn reorder_spaces(
    account_tab_id: Option<String>,
    space_ids: Vec<String>,
    app: AppHandle,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandAdmission, String> {
    let request_id = next_request_id_for(state.inner(), account_tab_id.as_deref()).await?;
    let admission = submit_core_command_with_admission(
        state.inner(),
        build_reorder_spaces_command(request_id, space_ids),
    )
    .await?;
    update_qa_window_title_from_state(&app, state.inner()).await;
    Ok(admission)
}

#[tauri::command]
pub async fn select_room(
    account_tab_id: Option<String>,
    room_id: String,
    input: Option<NavigationInput>,
    activation_id: Option<u64>,
    app: AppHandle,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandSettlement, String> {
    let origin = input.unwrap_or_default().origin();
    record_notification_activation_navigation(activation_id);
    let mut event_conn = account_connection(state.inner(), account_tab_id.as_deref()).await?;
    let generation = event_conn
        .select_room_and_wait_with_origin(room_id, SELECT_ROOM_EVENT_TIMEOUT, origin)
        .await
        .map_err(invoke_error_from_select_room_error)?;
    // Pinned-event bodies may require network fetches. Core schedules their
    // refresh after the committed selection (#1060); the adapter never waits
    // for that supplementary work or its admission.
    update_qa_window_title_from_state(&app, state.inner()).await;
    Ok(FrontendCommandSettlement::from_published_generation(
        generation,
    ))
}

pub(super) fn build_dismiss_event_navigation_failure_command(
    request_id: koushi_protocol::RequestId,
) -> CoreCommand {
    CoreCommand::App(AppCommand::DismissEventNavigationFailure { request_id })
}

pub(super) fn build_dismiss_unverified_own_sessions_alert_command(
    request_id: koushi_protocol::RequestId,
) -> CoreCommand {
    CoreCommand::App(AppCommand::DismissUnverifiedOwnSessionsAlert { request_id })
}

/// Dismiss the unverified own-sessions popup (#1505). The popup reflects
/// Rust-owned `e2ee_trust.unverified_own_sessions_alert`; the next check
/// (24 hours later) may raise it again.
#[tauri::command]
pub async fn dismiss_unverified_own_sessions_alert(
    account_tab_id: Option<String>,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandAdmission, String> {
    let request_id = next_request_id_for(state.inner(), account_tab_id.as_deref()).await?;
    submit_core_command_with_admission(
        state.inner(),
        build_dismiss_unverified_own_sessions_alert_command(request_id),
    )
    .await
}

/// Dismiss the navigation-failure banner (#980). The banner reflects
/// Rust-owned `ui.navigation.event_navigation`, so dismissal is a core command
/// rather than renderer-local state.
#[tauri::command]
pub async fn dismiss_event_navigation_failure(
    account_tab_id: Option<String>,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandAdmission, String> {
    let request_id = next_request_id_for(state.inner(), account_tab_id.as_deref()).await?;
    submit_core_command_with_admission(
        state.inner(),
        build_dismiss_event_navigation_failure_command(request_id),
    )
    .await
}

#[tauri::command]
pub async fn open_activity_event(
    account_tab_id: Option<String>,
    room_id: String,
    event_id: String,
    app: AppHandle,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandSettlement, String> {
    navigate_to_event(
        room_id,
        event_id,
        account_tab_id.as_deref(),
        koushi_state::EventNavigationSource::Activity,
        app,
        state,
    )
    .await
}

#[tauri::command]
pub async fn open_pinned_event(
    account_tab_id: Option<String>,
    room_id: String,
    event_id: String,
    app: AppHandle,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandSettlement, String> {
    navigate_to_event(
        room_id,
        event_id,
        account_tab_id.as_deref(),
        koushi_state::EventNavigationSource::Pinned,
        app,
        state,
    )
    .await
}

/// Navigate to the message a desktop notification named.
///
/// Unlike activity and search, a notification already points at one exact
/// event, so a missing target must explain itself instead of silently landing
/// at the live edge. The room is selected before the event lookup, and the
/// webview keeps the pointer there when the event is gone.
#[tauri::command]
pub async fn open_notification_event(
    account_tab_id: Option<String>,
    room_id: String,
    event_id: String,
    activation_id: Option<u64>,
    app: AppHandle,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandSettlement, String> {
    record_notification_activation_navigation(activation_id);
    navigate_to_event(
        room_id,
        event_id,
        account_tab_id.as_deref(),
        koushi_state::EventNavigationSource::Notification,
        app,
        state,
    )
    .await
}

/// Join a notification click's receipt to the navigation it caused (#1953).
///
/// Only the process-local activation ordinal is recorded, so the diagnostic
/// export still names no account, room, or event.
fn record_notification_activation_navigation(activation_id: Option<u64>) {
    let Some(activation_id) = activation_id else {
        return;
    };
    record(
        DiagnosticEvent::new(
            DiagnosticLevel::Debug,
            "desktop.native_notification",
            "activation_navigation",
        )
        .field(DiagnosticField::correlation("activation", activation_id)),
    );
}

/// Open the original message a reply quote points at.
///
/// The quote already names one exact event, so a miss uses the failing policy
/// and the runtime's existing navigation-failure surface; the user stays in
/// the room and the quote remains inert.
#[tauri::command]
pub async fn open_reply_quote_event(
    account_tab_id: Option<String>,
    room_id: String,
    event_id: String,
    app: AppHandle,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandSettlement, String> {
    navigate_to_event(
        room_id,
        event_id,
        account_tab_id.as_deref(),
        koushi_state::EventNavigationSource::ReplyQuote,
        app,
        state,
    )
    .await
}

#[tauri::command]
pub async fn select_search_result(
    account_tab_id: Option<String>,
    room_id: String,
    event_id: String,
    app: AppHandle,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandSettlement, String> {
    navigate_to_event(
        room_id,
        event_id,
        account_tab_id.as_deref(),
        koushi_state::EventNavigationSource::Search,
        app,
        state,
    )
    .await
}

async fn navigate_to_event(
    room_id: String,
    event_id: String,
    account_tab_id: Option<&str>,
    source: koushi_state::EventNavigationSource,
    app: AppHandle,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandSettlement, String> {
    let mut event_conn = account_connection(state.inner(), account_tab_id).await?;
    let snapshot = event_conn
        .navigate_to_event_and_wait(
            room_id,
            event_id,
            source,
            event_navigation_policy(source),
            FOCUSED_CONTEXT_EVENT_TIMEOUT,
        )
        .await
        .map_err(invoke_error_from_event_navigation_error)?;
    update_qa_window_title_from_state(&app, state.inner()).await;
    Ok(FrontendCommandSettlement::from_published_generation(
        snapshot.generation,
    ))
}

#[tauri::command]
pub async fn close_focused_context(
    account_tab_id: Option<String>,
    app: AppHandle,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandSettlement, String> {
    let mut event_conn = account_connection(state.inner(), account_tab_id.as_deref()).await?;
    let baseline_snapshot = event_conn.versioned_snapshot();
    let account_key = account_key_from_app_state(&baseline_snapshot.state);
    let room_id = baseline_snapshot.state.navigation.active_room_id.clone();
    // #1848: closing a pending navigation restores the room it displaced.
    let allow_room_restore = matches!(
        baseline_snapshot.state.navigation.event_navigation,
        koushi_state::EventNavigationState::Opening { .. }
    );
    let baseline_generation = baseline_snapshot.generation;
    let deadline = tokio::time::Instant::now() + FOCUSED_CONTEXT_EVENT_TIMEOUT;
    let request_id = event_conn.next_request_id();
    event_conn
        .command(CoreCommand::App(AppCommand::CloseFocusedContext {
            request_id,
        }))
        .await
        .map_err(|e| format!("command submit failed: {e}"))?;
    let generation = wait_for_focused_context_closed(
        &mut event_conn,
        request_id,
        account_key,
        room_id,
        allow_room_restore,
        baseline_generation,
        deadline,
    )
    .await?;
    update_qa_window_title_from_state(&app, state.inner()).await;
    Ok(FrontendCommandSettlement::from_published_generation(
        generation,
    ))
}

#[tauri::command]
pub async fn open_timeline_at_timestamp(
    account_tab_id: Option<String>,
    room_id: String,
    timestamp_ms: u64,
    app: AppHandle,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandSettlement, String> {
    let mut event_conn = account_connection(state.inner(), account_tab_id.as_deref()).await?;
    let baseline_snapshot = event_conn.versioned_snapshot();
    let account_key = account_key_from_app_state(&baseline_snapshot.state);
    let baseline_generation = baseline_snapshot.generation;
    let deadline = tokio::time::Instant::now() + FOCUSED_CONTEXT_EVENT_TIMEOUT;
    let request_id = event_conn.next_request_id();
    event_conn
        .command(build_open_timeline_at_timestamp_command(
            request_id,
            room_id.clone(),
            timestamp_ms,
        ))
        .await
        .map_err(|e| format!("command submit failed: {e}"))?;
    let generation = wait_for_focused_context(
        &mut event_conn,
        request_id,
        account_key,
        room_id,
        None,
        baseline_generation,
        deadline,
    )
    .await?;
    update_qa_window_title_from_state(&app, state.inner()).await;
    Ok(FrontendCommandSettlement::from_published_generation(
        generation,
    ))
}

#[tauri::command]
pub async fn update_navigation_scroll_anchor(
    account_tab_id: Option<String>,
    room_id: String,
    anchor: koushi_state::TimelineScrollAnchor,
    app: AppHandle,
    state: State<'_, CoreRuntimeState>,
) -> Result<(), String> {
    let request_id = next_request_id_for(state.inner(), account_tab_id.as_deref()).await?;
    submit_core_command(
        state.inner(),
        build_update_navigation_scroll_anchor_command(request_id, room_id, anchor),
    )
    .await?;
    update_qa_window_title_from_state(&app, state.inner()).await;
    Ok(())
}

fn event_navigation_policy(
    source: koushi_state::EventNavigationSource,
) -> koushi_core::EventNavigationMissingTargetPolicy {
    match source {
        koushi_state::EventNavigationSource::Activity
        | koushi_state::EventNavigationSource::Search => {
            koushi_core::EventNavigationMissingTargetPolicy::LiveFallback
        }
        koushi_state::EventNavigationSource::Pinned
        | koushi_state::EventNavigationSource::Notification
        | koushi_state::EventNavigationSource::ReplyQuote => {
            koushi_core::EventNavigationMissingTargetPolicy::Fail
        }
    }
}

fn invoke_error_from_event_navigation_error(error: koushi_core::EventNavigationError) -> String {
    match error {
        EventNavigationError::CommandSubmit(_) => {
            "event navigation command submit failed".to_owned()
        }
        EventNavigationError::Rejected => "event navigation rejected".to_owned(),
        EventNavigationError::Failed(kind) => match kind {
            koushi_state::EventNavigationFailureKind::TargetMissing => {
                "event navigation target unavailable".to_owned()
            }
            koushi_state::EventNavigationFailureKind::RoomUnavailable => {
                "event navigation room unavailable".to_owned()
            }
            koushi_state::EventNavigationFailureKind::SessionUnavailable => {
                "event navigation session unavailable".to_owned()
            }
            koushi_state::EventNavigationFailureKind::Timeline => {
                "event navigation failed".to_owned()
            }
        },
        EventNavigationError::EventStreamClosed | EventNavigationError::Timeout => {
            "event navigation did not complete".to_owned()
        }
    }
}

pub(super) fn invoke_error_from_select_room_error(error: koushi_core::SelectRoomError) -> String {
    match error {
        koushi_core::SelectRoomError::CommandSubmit(error) => {
            format!("command submit failed: {error}")
        }
        koushi_core::SelectRoomError::SessionNotReady => "session not ready".to_owned(),
        koushi_core::SelectRoomError::RoomNotInState => "room not yet loaded".to_owned(),
        koushi_core::SelectRoomError::FailedNoOp(IntentNoOpReason::TimelineTargetMissing) => {
            "timeline target not available".to_owned()
        }
        koushi_core::SelectRoomError::FailedNoOp(IntentNoOpReason::AlreadyActive) => {
            "room selection did not complete".to_owned()
        }
        koushi_core::SelectRoomError::FailedNoOp(
            IntentNoOpReason::SessionNotReady
            | IntentNoOpReason::RoomNotInState
            | IntentNoOpReason::Superseded,
        ) => "room selection did not complete".to_owned(),
        koushi_core::SelectRoomError::OperationFailed(failure) => {
            invoke_error_from_core_failure("room selection failed", failure)
        }
        koushi_core::SelectRoomError::EventStreamClosed | koushi_core::SelectRoomError::Timeout => {
            "room selection did not complete".to_owned()
        }
    }
}

#[tauri::command]
#[expect(
    clippy::too_many_arguments,
    reason = "Tauri command: each parameter is a named IPC argument of the renderer contract"
)]
pub async fn observe_timeline_viewport(
    account_tab_id: Option<String>,
    room_id: String,
    first_visible_event_id: Option<String>,
    last_visible_event_id: Option<String>,
    visible_gap_ids: Vec<TimelineGapId>,
    at_bottom: bool,
    bottom_arrival: TimelineBottomArrival,
    thread_root_event_id: Option<String>,
    display_window_revision: Option<u64>,
    settled_thread_reply_event_ids: Option<Vec<String>>,
    settled_thread_reply_generation: Option<u64>,
    settled_thread_reply_actor_generation: Option<u64>,
    app: AppHandle,
    state: State<'_, CoreRuntimeState>,
) -> Result<(), String> {
    let account_key = account_key_from_snapshot(state.inner(), account_tab_id.as_deref()).await?;
    let request_id = next_request_id_for(state.inner(), account_tab_id.as_deref()).await?;
    submit_core_command(
        state.inner(),
        build_observe_timeline_viewport_command(
            request_id,
            account_key,
            room_id,
            first_visible_event_id,
            last_visible_event_id,
            visible_gap_ids,
            at_bottom,
            bottom_arrival,
            thread_root_event_id,
            display_window_revision,
            settled_thread_reply_event_ids.unwrap_or_default(),
            settled_thread_reply_generation,
            settled_thread_reply_actor_generation,
        ),
    )
    .await?;
    update_qa_window_title_from_state(&app, state.inner()).await;
    Ok(())
}

async fn wait_for_focused_context_closed(
    event_conn: &mut CoreConnection,
    request_id: RequestId,
    account_key: AccountKey,
    room_id: Option<String>,
    allow_room_restore: bool,
    baseline_generation: u64,
    deadline: tokio::time::Instant,
) -> Result<u64, String> {
    let outcome = event_conn
        .wait_for_request_outcome(
            OutcomeCorrelation::Request(request_id),
            RequestOutcomeExpectation::FocusedContextClosed {
                request_id,
                account_key,
                room_id,
                allow_projection_only: !allow_room_restore,
                allow_room_restore,
            },
            baseline_generation,
            deadline,
        )
        .await
        .map_err(|error| match error {
            RequestOutcomeError::OperationFailed { failure } => {
                invoke_error_from_core_failure("focused context close", failure)
            }
            error => invoke_error_from_request_outcome("focused context close", error),
        })?;
    match outcome {
        RequestOutcome::FocusedContext { generation } => Ok(generation),
        _ => Err("focused context close returned an invalid outcome".to_owned()),
    }
}

async fn wait_for_focused_context(
    event_conn: &mut CoreConnection,
    request_id: RequestId,
    account_key: AccountKey,
    room_id: String,
    event_id: Option<String>,
    baseline_generation: u64,
    deadline: tokio::time::Instant,
) -> Result<u64, String> {
    let outcome = event_conn
        .wait_for_request_outcome(
            OutcomeCorrelation::Request(request_id),
            RequestOutcomeExpectation::FocusedContextOpened {
                request_id,
                account_key,
                room_id,
                event_id,
            },
            baseline_generation,
            deadline,
        )
        .await
        .map_err(|error| match error {
            RequestOutcomeError::OperationFailed { failure } => {
                invoke_error_from_core_failure("focused context open", failure)
            }
            error => invoke_error_from_request_outcome("focused context open", error),
        })?;
    match outcome {
        RequestOutcome::FocusedContext { generation } => Ok(generation),
        _ => Err("focused context open returned an invalid outcome".to_owned()),
    }
}

pub(super) fn build_update_navigation_preference_command(
    request_id: koushi_protocol::RequestId,
    update: koushi_state::NavigationPreferenceUpdate,
) -> CoreCommand {
    CoreCommand::App(AppCommand::UpdateNavigationPreference { request_id, update })
}

pub(super) fn build_select_space_command(
    request_id: koushi_protocol::RequestId,
    space_id: Option<String>,
) -> CoreCommand {
    CoreCommand::Room(RoomCommand::SelectSpace {
        request_id,
        space_id,
    })
}

pub(super) fn build_reorder_spaces_command(
    request_id: koushi_protocol::RequestId,
    space_ids: Vec<String>,
) -> CoreCommand {
    CoreCommand::Room(RoomCommand::ReorderSpaces {
        request_id,
        space_ids,
    })
}

#[cfg(test)]
pub(super) fn build_select_room_command(
    request_id: koushi_protocol::RequestId,
    room_id: String,
) -> CoreCommand {
    CoreCommand::Room(RoomCommand::SelectRoom {
        request_id,
        room_id,
    })
}

pub(super) const SELECT_ROOM_EVENT_TIMEOUT: std::time::Duration =
    std::time::Duration::from_secs(10);

/// #1848: must outlast the core event-navigation backstop (45 s), so a core
/// timeout reaches the waiter as the core's own `Failed` outcome.
const FOCUSED_CONTEXT_EVENT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(50);

#[cfg(test)]
mod tests;
