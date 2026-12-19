use super::directory::{
    build_accept_invite_command, build_cancel_space_invite_command,
    build_close_invite_workflow_command, build_create_room_command, build_create_space_command,
    build_decline_invite_command, build_invite_targets_command, build_invite_user_command,
    build_invite_user_to_space_command, build_join_room_command,
    build_open_invite_workflow_command, build_remove_invite_target_command,
    build_search_invite_targets_command, build_seed_composer_draft_command,
    build_select_invite_target_command, build_set_invite_scope_command,
    build_set_space_child_command, build_start_direct_message_command,
};
use super::navigation::SELECT_ROOM_EVENT_TIMEOUT;
use super::*;

const INVITE_WORKFLOW_CONVERGENCE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(2);

#[tauri::command]
pub async fn request_history_keys(
    account_tab_id: Option<String>,
    room_id: String,
    force_all: bool,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandAdmission, String> {
    if room_id.trim().is_empty() {
        return Err("room id must not be blank".to_owned());
    }
    let request_id = next_request_id_for(state.inner(), account_tab_id.as_deref()).await?;
    submit_core_command_with_admission(
        state.inner(),
        CoreCommand::Room(RoomCommand::RequestHistoryKeys {
            request_id,
            room_id,
            force_all,
        }),
    )
    .await
}

async fn submit_invite_workflow_command(
    state: &CoreRuntimeState,
    account_tab_id: Option<&str>,
    request_id: RequestId,
    command: CoreCommand,
    room_id: Option<String>,
    context: &'static str,
) -> Result<FrontendCommandSettlement, String> {
    let mut event_conn = account_connection(state, account_tab_id).await?;
    let baseline = event_conn.versioned_snapshot();
    let account_key = account_key_from_app_state(&baseline.state);
    let room_id = room_id
        .or_else(|| baseline.state.invite_workflow.query.room_id.clone())
        .unwrap_or_default();
    let query = baseline.state.invite_workflow.query.query.clone();
    submit_core_command(state, command).await?;
    let outcome = event_conn
        .wait_for_request_outcome(
            OutcomeCorrelation::Request(request_id),
            RequestOutcomeExpectation::InviteWorkflow {
                request_id,
                account_key,
                room_id,
                query,
                closed: false,
            },
            baseline.generation,
            tokio::time::Instant::now() + INVITE_WORKFLOW_CONVERGENCE_TIMEOUT,
        )
        .await
        .map_err(|error| invoke_error_from_request_outcome(context, error))?;
    let RequestOutcome::InviteWorkflow { generation, .. } = outcome else {
        return Err(format!("{context} returned an invalid outcome"));
    };
    Ok(command_settlement(generation))
}

async fn submit_room_operation(
    state: &CoreRuntimeState,
    account_tab_id: Option<&str>,
    request_id: RequestId,
    command: CoreCommand,
    room_id: String,
    operation: RoomOperationKind,
    context: &'static str,
) -> Result<FrontendCommandSettlement, String> {
    let mut event_conn = account_connection(state, account_tab_id).await?;
    let baseline = event_conn.versioned_snapshot();
    let account_key = account_key_from_app_state(&baseline.state);
    submit_core_command(state, command).await?;
    let generation = wait_for_room_operation(
        &mut event_conn,
        request_id,
        baseline.generation,
        account_key,
        room_id,
        operation,
        ROOM_OPERATION_EVENT_TIMEOUT,
        context,
    )
    .await?;
    Ok(command_settlement(generation))
}

#[tauri::command]
pub async fn open_invite_workflow(
    account_tab_id: Option<String>,
    room_id: String,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandSettlement, String> {
    let mut event_conn = account_connection(state.inner(), account_tab_id.as_deref()).await?;
    let baseline = event_conn.versioned_snapshot();
    let account_key = account_key_from_app_state(&baseline.state);
    let request_id = event_conn.next_request_id();
    event_conn
        .command(build_open_invite_workflow_command(
            request_id,
            room_id.clone(),
        ))
        .await
        .map_err(|error| format!("command submit failed: {error}"))?;
    let outcome = event_conn
        .wait_for_request_outcome(
            OutcomeCorrelation::Request(request_id),
            RequestOutcomeExpectation::InviteWorkflow {
                request_id,
                account_key,
                room_id,
                query: baseline.state.invite_workflow.query.query.clone(),
                closed: false,
            },
            baseline.generation,
            tokio::time::Instant::now() + INVITE_WORKFLOW_CONVERGENCE_TIMEOUT,
        )
        .await
        .map_err(|error| invoke_error_from_request_outcome("invite workflow open", error))?;
    let RequestOutcome::InviteWorkflow { generation, .. } = outcome else {
        return Err("invite workflow open returned an invalid outcome".to_owned());
    };
    Ok(command_settlement(generation))
}

#[tauri::command]
pub async fn close_invite_workflow(
    account_tab_id: Option<String>,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandSettlement, String> {
    let mut event_conn = account_connection(state.inner(), account_tab_id.as_deref()).await?;
    let baseline = event_conn.versioned_snapshot();
    let account_key = account_key_from_app_state(&baseline.state);
    let request_id = event_conn.next_request_id();
    event_conn
        .command(build_close_invite_workflow_command(request_id))
        .await
        .map_err(|error| format!("command submit failed: {error}"))?;
    let outcome = event_conn
        .wait_for_request_outcome(
            OutcomeCorrelation::Request(request_id),
            RequestOutcomeExpectation::InviteWorkflow {
                request_id,
                account_key,
                room_id: String::new(),
                query: String::new(),
                closed: true,
            },
            baseline.generation,
            tokio::time::Instant::now() + INVITE_WORKFLOW_CONVERGENCE_TIMEOUT,
        )
        .await
        .map_err(|error| invoke_error_from_request_outcome("invite workflow close", error))?;
    let RequestOutcome::InviteWorkflow { generation, .. } = outcome else {
        return Err("invite workflow close returned an invalid outcome".to_owned());
    };
    Ok(command_settlement(generation))
}

#[tauri::command]
pub async fn search_invite_targets(
    account_tab_id: Option<String>,
    room_id: String,
    query: String,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandSettlement, String> {
    let mut event_conn = account_connection(state.inner(), account_tab_id.as_deref()).await?;
    let baseline = event_conn.versioned_snapshot();
    let account_key = account_key_from_app_state(&baseline.state);
    let request_id = event_conn.next_request_id();
    event_conn
        .command(build_search_invite_targets_command(
            request_id,
            room_id.clone(),
            query.clone(),
        ))
        .await
        .map_err(|error| format!("command submit failed: {error}"))?;
    let outcome = event_conn
        .wait_for_request_outcome(
            OutcomeCorrelation::Request(request_id),
            RequestOutcomeExpectation::InviteWorkflow {
                request_id,
                account_key,
                room_id,
                query,
                closed: false,
            },
            baseline.generation,
            tokio::time::Instant::now() + INVITE_WORKFLOW_CONVERGENCE_TIMEOUT,
        )
        .await
        .map_err(|error| invoke_error_from_request_outcome("invite target search", error))?;
    let RequestOutcome::InviteWorkflow { generation, .. } = outcome else {
        return Err("invite target search returned an invalid outcome".to_owned());
    };
    Ok(command_settlement(generation))
}

#[tauri::command]
pub async fn set_invite_scope(
    account_tab_id: Option<String>,
    room_id: String,
    scope: InviteScopeSelection,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandSettlement, String> {
    let request_id = next_request_id_for(state.inner(), account_tab_id.as_deref()).await?;
    let expected_room_id = room_id.clone();
    submit_invite_workflow_command(
        state.inner(),
        account_tab_id.as_deref(),
        request_id,
        build_set_invite_scope_command(request_id, room_id, scope),
        Some(expected_room_id),
        "invite scope update",
    )
    .await
}

#[tauri::command]
pub async fn select_invite_target(
    account_tab_id: Option<String>,
    room_id: String,
    user_id: String,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandSettlement, String> {
    let request_id = next_request_id_for(state.inner(), account_tab_id.as_deref()).await?;
    let expected_room_id = room_id.clone();
    submit_invite_workflow_command(
        state.inner(),
        account_tab_id.as_deref(),
        request_id,
        build_select_invite_target_command(request_id, room_id, user_id),
        Some(expected_room_id),
        "invite target selection",
    )
    .await
}

#[tauri::command]
pub async fn remove_invite_target(
    account_tab_id: Option<String>,
    user_id: String,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandSettlement, String> {
    let request_id = next_request_id_for(state.inner(), account_tab_id.as_deref()).await?;
    submit_invite_workflow_command(
        state.inner(),
        account_tab_id.as_deref(),
        request_id,
        build_remove_invite_target_command(request_id, user_id),
        None,
        "invite target removal",
    )
    .await
}

#[tauri::command]
pub async fn select_room_list_filter(
    account_tab_id: Option<String>,
    filter: RoomListFilter,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandAdmission, String> {
    let request_id = next_request_id_for(state.inner(), account_tab_id.as_deref()).await?;
    let admission = submit_core_command_with_admission(
        state.inner(),
        CoreCommand::App(AppCommand::SelectRoomListFilter { request_id, filter }),
    )
    .await?;
    Ok(admission)
}

#[tauri::command]
pub async fn mark_room_as_read(
    account_tab_id: Option<String>,
    room_id: String,
    event_id: String,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandAdmission, String> {
    let request_id = next_request_id_for(state.inner(), account_tab_id.as_deref()).await?;
    let admission = submit_core_command_with_admission(
        state.inner(),
        CoreCommand::Room(RoomCommand::MarkRoomAsRead {
            request_id,
            room_id,
            event_id,
        }),
    )
    .await?;
    Ok(admission)
}

#[tauri::command]
pub async fn mark_room_and_threads_as_read(
    account_tab_id: Option<String>,
    room_id: String,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandAdmission, String> {
    let request_id = next_request_id_for(state.inner(), account_tab_id.as_deref()).await?;
    let admission = submit_core_command_with_admission(
        state.inner(),
        CoreCommand::Room(RoomCommand::MarkRoomAndThreadsAsRead {
            request_id,
            room_id,
        }),
    )
    .await?;
    Ok(admission)
}

#[tauri::command]
pub async fn mark_room_as_unread(
    account_tab_id: Option<String>,
    room_id: String,
    unread: bool,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandAdmission, String> {
    let request_id = next_request_id_for(state.inner(), account_tab_id.as_deref()).await?;
    let admission = submit_core_command_with_admission(
        state.inner(),
        CoreCommand::Room(RoomCommand::MarkRoomAsUnread {
            request_id,
            room_id,
            unread,
        }),
    )
    .await?;
    Ok(admission)
}

#[tauri::command]
pub async fn force_rotate_outbound_session(
    account_tab_id: Option<String>,
    room_id: String,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandSettlement, String> {
    let request_id = next_request_id_for(state.inner(), account_tab_id.as_deref()).await?;
    submit_room_operation(
        state.inner(),
        account_tab_id.as_deref(),
        request_id,
        build_force_rotate_outbound_session_command(request_id, room_id.clone()),
        room_id,
        RoomOperationKind::OutboundSessionRotationForced,
        "outbound session rotation",
    )
    .await
}

#[tauri::command]
pub async fn set_room_notification_mode(
    account_tab_id: Option<String>,
    room_id: String,
    mode: RoomNotificationMode,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandAdmission, String> {
    let request_id = next_request_id_for(state.inner(), account_tab_id.as_deref()).await?;
    let admission = submit_core_command_with_admission(
        state.inner(),
        CoreCommand::Room(RoomCommand::SetRoomNotificationMode {
            request_id,
            room_id,
            mode,
        }),
    )
    .await?;
    Ok(admission)
}

#[tauri::command]
pub async fn leave_room(
    account_tab_id: Option<String>,
    room_id: String,
    app: AppHandle,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandAdmission, String> {
    let request_id = next_request_id_for(state.inner(), account_tab_id.as_deref()).await?;
    let admission = submit_core_command_with_admission(
        state.inner(),
        build_leave_room_command(request_id, room_id),
    )
    .await?;
    update_qa_window_title_from_state(&app, state.inner()).await;
    Ok(admission)
}

#[tauri::command]
pub async fn leave_space(
    account_tab_id: Option<String>,
    space_id: String,
    child_room_ids: Vec<String>,
    app: AppHandle,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandSettlement, String> {
    let mut event_conn = account_connection(state.inner(), account_tab_id.as_deref()).await?;
    let baseline = event_conn.versioned_snapshot();
    let account_key = account_key_from_app_state(&baseline.state);
    let request_id = event_conn.next_request_id();
    event_conn
        .command(build_leave_space_command(
            request_id,
            space_id.clone(),
            child_room_ids,
        ))
        .await
        .map_err(|error| format!("command submit failed: {error}"))?;
    let generation = wait_for_room_operation(
        &mut event_conn,
        request_id,
        baseline.generation,
        account_key,
        space_id,
        RoomOperationKind::RoomLeft,
        ROOM_OPERATION_EVENT_TIMEOUT,
        "Space leave",
    )
    .await?;
    update_qa_window_title_from_state(&app, state.inner()).await;
    Ok(command_settlement(generation))
}

#[tauri::command]
pub async fn forget_room(
    account_tab_id: Option<String>,
    room_id: String,
    app: AppHandle,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandAdmission, String> {
    let request_id = next_request_id_for(state.inner(), account_tab_id.as_deref()).await?;
    let admission = submit_core_command_with_admission(
        state.inner(),
        build_forget_room_command(request_id, room_id),
    )
    .await?;
    update_qa_window_title_from_state(&app, state.inner()).await;
    Ok(admission)
}

#[tauri::command]
pub async fn set_room_tag(
    account_tab_id: Option<String>,
    room_id: String,
    tag: RoomTagKind,
    order: Option<f64>,
    app: AppHandle,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandSettlement, String> {
    let request_id = next_request_id_for(state.inner(), account_tab_id.as_deref()).await?;
    let settlement = submit_room_operation(
        state.inner(),
        account_tab_id.as_deref(),
        request_id,
        build_set_room_tag_command(request_id, room_id.clone(), tag, order),
        room_id,
        RoomOperationKind::RoomTagSet { tag },
        "room tag update",
    )
    .await?;
    update_qa_window_title_from_state(&app, state.inner()).await;
    Ok(settlement)
}

#[tauri::command]
pub async fn remove_room_tag(
    account_tab_id: Option<String>,
    room_id: String,
    tag: RoomTagKind,
    app: AppHandle,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandSettlement, String> {
    let request_id = next_request_id_for(state.inner(), account_tab_id.as_deref()).await?;
    let settlement = submit_room_operation(
        state.inner(),
        account_tab_id.as_deref(),
        request_id,
        build_remove_room_tag_command(request_id, room_id.clone(), tag),
        room_id,
        RoomOperationKind::RoomTagRemoved { tag },
        "room tag removal",
    )
    .await?;
    update_qa_window_title_from_state(&app, state.inner()).await;
    Ok(settlement)
}

#[tauri::command]
pub async fn pin_event(
    account_tab_id: Option<String>,
    room_id: String,
    event_id: String,
    app: AppHandle,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandSettlement, String> {
    let request_id = next_request_id_for(state.inner(), account_tab_id.as_deref()).await?;
    let settlement = submit_room_operation(
        state.inner(),
        account_tab_id.as_deref(),
        request_id,
        build_pin_event_command(request_id, room_id.clone(), event_id),
        room_id,
        RoomOperationKind::PinnedEventsRefreshed,
        "event pin",
    )
    .await?;
    update_qa_window_title_from_state(&app, state.inner()).await;
    Ok(settlement)
}

#[tauri::command]
pub async fn unpin_event(
    account_tab_id: Option<String>,
    room_id: String,
    event_id: String,
    app: AppHandle,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandSettlement, String> {
    let request_id = next_request_id_for(state.inner(), account_tab_id.as_deref()).await?;
    let settlement = submit_room_operation(
        state.inner(),
        account_tab_id.as_deref(),
        request_id,
        build_unpin_event_command(request_id, room_id.clone(), event_id),
        room_id,
        RoomOperationKind::PinnedEventsRefreshed,
        "event unpin",
    )
    .await?;
    update_qa_window_title_from_state(&app, state.inner()).await;
    Ok(settlement)
}

#[tauri::command]
pub async fn load_room_settings(
    account_tab_id: Option<String>,
    room_id: String,
    app: AppHandle,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandSettlement, String> {
    let mut event_conn = account_connection(state.inner(), account_tab_id.as_deref()).await?;
    let baseline = event_conn.versioned_snapshot();
    let account_key = account_key_from_app_state(&baseline.state);
    let request_id = event_conn.next_request_id();
    event_conn
        .command(build_load_room_settings_command(
            request_id,
            room_id.clone(),
        ))
        .await
        .map_err(|e| format!("command submit failed: {e}"))?;
    let generation = wait_for_room_operation(
        &mut event_conn,
        request_id,
        baseline.generation,
        account_key,
        room_id,
        RoomOperationKind::RoomSettingsLoaded,
        ROOM_OPERATION_EVENT_TIMEOUT,
        "room settings load",
    )
    .await?;
    update_qa_window_title_from_state(&app, state.inner()).await;
    Ok(command_settlement(generation))
}

#[tauri::command]
pub async fn load_space_members(
    account_tab_id: Option<String>,
    space_id: String,
    generation: u64,
    app: AppHandle,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandSettlement, String> {
    let mut event_conn = account_connection(state.inner(), account_tab_id.as_deref()).await?;
    let baseline = event_conn.versioned_snapshot();
    let account_key = account_key_from_app_state(&baseline.state);
    let request_id = event_conn.next_request_id();
    event_conn
        .command(build_load_space_members_command(
            request_id,
            space_id.clone(),
            generation,
        ))
        .await
        .map_err(|e| format!("command submit failed: {e}"))?;
    let generation = wait_for_room_operation(
        &mut event_conn,
        request_id,
        baseline.generation,
        account_key,
        space_id,
        RoomOperationKind::SpaceMembersLoaded { generation },
        ROOM_OPERATION_EVENT_TIMEOUT,
        "Space member load",
    )
    .await?;
    update_qa_window_title_from_state(&app, state.inner()).await;
    Ok(command_settlement(generation))
}

/// Issue #961: load every child room the Space advertises.
#[tauri::command]
pub async fn load_space_children(
    account_tab_id: Option<String>,
    space_id: String,
    generation: u64,
    app: AppHandle,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandSettlement, String> {
    let mut event_conn = account_connection(state.inner(), account_tab_id.as_deref()).await?;
    let baseline = event_conn.versioned_snapshot();
    let account_key = account_key_from_app_state(&baseline.state);
    let request_id = event_conn.next_request_id();
    event_conn
        .command(build_load_space_children_command(
            request_id,
            space_id.clone(),
            generation,
        ))
        .await
        .map_err(|e| format!("command submit failed: {e}"))?;
    let generation = wait_for_room_operation(
        &mut event_conn,
        request_id,
        baseline.generation,
        account_key,
        space_id,
        RoomOperationKind::SpaceChildrenLoaded { generation },
        ROOM_OPERATION_EVENT_TIMEOUT,
        "Space children load",
    )
    .await?;
    update_qa_window_title_from_state(&app, state.inner()).await;
    Ok(command_settlement(generation))
}

#[tauri::command]
pub async fn query_mention_candidates(
    account_tab_id: Option<String>,
    room_id: String,
    surface: MentionSurface,
    query: String,
    state: State<'_, CoreRuntimeState>,
) -> Result<(), String> {
    let request_id = next_request_id_for(state.inner(), account_tab_id.as_deref()).await?;
    let account_key = account_key_from_snapshot(state.inner(), account_tab_id.as_deref()).await?;
    submit_core_command(
        state.inner(),
        CoreCommand::Room(RoomCommand::QueryMentionCandidates {
            request_id,
            account_key,
            room_id,
            surface,
            query,
        }),
    )
    .await
}

#[tauri::command]
pub async fn repair_room_timeline(
    account_tab_id: Option<String>,
    room_id: String,
    app: AppHandle,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandAdmission, String> {
    let request_id = next_request_id_for(state.inner(), account_tab_id.as_deref()).await?;
    let admission = submit_core_command_with_admission(
        state.inner(),
        build_repair_room_timeline_command(request_id, room_id),
    )
    .await?;
    update_qa_window_title_from_state(&app, state.inner()).await;
    Ok(admission)
}

#[tauri::command]
pub async fn update_room_setting(
    account_tab_id: Option<String>,
    room_id: String,
    change: RoomSettingChange,
    app: AppHandle,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandSettlement, String> {
    let mut event_conn = account_connection(state.inner(), account_tab_id.as_deref()).await?;
    let baseline = event_conn.versioned_snapshot();
    let account_key = account_key_from_app_state(&baseline.state);
    let request_id = event_conn.next_request_id();
    event_conn
        .command(build_update_room_setting_command(
            request_id,
            room_id.clone(),
            change,
        ))
        .await
        .map_err(|e| format!("command submit failed: {e}"))?;
    let generation = wait_for_room_operation(
        &mut event_conn,
        request_id,
        baseline.generation,
        account_key,
        room_id,
        RoomOperationKind::RoomSettingUpdated,
        ROOM_OPERATION_EVENT_TIMEOUT,
        "room setting update",
    )
    .await?;
    update_qa_window_title_from_state(&app, state.inner()).await;
    Ok(command_settlement(generation))
}

#[tauri::command]
pub async fn moderate_room_member(
    account_tab_id: Option<String>,
    room_id: String,
    target_user_id: String,
    action: RoomModerationAction,
    reason: Option<String>,
    app: AppHandle,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandSettlement, String> {
    let mut event_conn = account_connection(state.inner(), account_tab_id.as_deref()).await?;
    let baseline = event_conn.versioned_snapshot();
    let account_key = account_key_from_app_state(&baseline.state);
    let request_id = event_conn.next_request_id();
    event_conn
        .command(build_moderate_room_member_command(
            request_id,
            room_id.clone(),
            target_user_id.clone(),
            action,
            optional_non_blank(reason),
        ))
        .await
        .map_err(|e| format!("command submit failed: {e}"))?;
    let generation = wait_for_room_operation(
        &mut event_conn,
        request_id,
        baseline.generation,
        account_key,
        room_id,
        RoomOperationKind::MemberModerated {
            target_user_id,
            action,
        },
        ROOM_OPERATION_EVENT_TIMEOUT,
        "room member moderation",
    )
    .await?;
    update_qa_window_title_from_state(&app, state.inner()).await;
    Ok(command_settlement(generation))
}

#[tauri::command]
pub async fn update_room_member_role(
    account_tab_id: Option<String>,
    room_id: String,
    target_user_id: String,
    power_level: i64,
    app: AppHandle,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandSettlement, String> {
    let mut event_conn = account_connection(state.inner(), account_tab_id.as_deref()).await?;
    let baseline = event_conn.versioned_snapshot();
    let account_key = account_key_from_app_state(&baseline.state);
    let request_id = event_conn.next_request_id();
    event_conn
        .command(build_update_room_member_role_command(
            request_id,
            room_id.clone(),
            target_user_id.clone(),
            power_level,
        ))
        .await
        .map_err(|e| format!("command submit failed: {e}"))?;
    let generation = wait_for_room_operation(
        &mut event_conn,
        request_id,
        baseline.generation,
        account_key,
        room_id,
        RoomOperationKind::MemberRoleUpdated { target_user_id },
        ROOM_OPERATION_EVENT_TIMEOUT,
        "room member role update",
    )
    .await?;
    update_qa_window_title_from_state(&app, state.inner()).await;
    Ok(command_settlement(generation))
}

#[tauri::command]
pub async fn preview_room_address(
    account_tab_id: Option<String>,
    create_session_id: u64,
    alias_localpart: Option<String>,
    state: State<'_, CoreRuntimeState>,
) -> Result<koushi_state::RoomAddressPreview, String> {
    Ok(account_connection(state.inner(), account_tab_id.as_deref())
        .await?
        .preview_room_address(alias_localpart.as_deref(), create_session_id))
}

/// Mutate the Rust-owned access/history draft (#1177). Admission only: the
/// updated draft arrives in the next `StateDelta`.
#[tauri::command]
pub async fn set_room_access_draft(
    account_tab_id: Option<String>,
    command: koushi_protocol::command::RoomAccessDraftCommand,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandAdmission, String> {
    let request_id = next_request_id_for(state.inner(), account_tab_id.as_deref()).await?;
    submit_core_command_with_admission(
        state.inner(),
        CoreCommand::Room(RoomCommand::SetRoomAccessDraft {
            request_id,
            command,
        }),
    )
    .await
}

/// A stateless Rust preview of one Room Info access/history panel (#1177).
#[tauri::command]
pub async fn preview_room_access(
    account_tab_id: Option<String>,
    scope: koushi_state::RoomAccessDraftScope,
    context: koushi_state::RoomAccessPreviewContext,
    state: State<'_, CoreRuntimeState>,
) -> Result<koushi_state::RoomAccessPreview, String> {
    Ok(account_connection(state.inner(), account_tab_id.as_deref())
        .await?
        .preview_room_access(&scope, context))
}

/// A stateless Rust preview of the create dialog's effective proposed tuple
/// (#1177), normalized with the same rules Create applies.
#[tauri::command]
pub async fn preview_create_room_access(
    account_tab_id: Option<String>,
    scope: koushi_state::RoomAccessDraftScope,
    input: koushi_state::CreateRoomAccessPreviewInput,
    state: State<'_, CoreRuntimeState>,
) -> Result<koushi_state::CreateRoomAccessPreview, String> {
    Ok(account_connection(state.inner(), account_tab_id.as_deref())
        .await?
        .preview_create_room_access(&scope, input))
}

#[tauri::command]
pub async fn create_room(
    account_tab_id: Option<String>,
    options: koushi_protocol::CreateRoomOptions,
    app: AppHandle,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCreateRoomSettlement, CreateRoomInvokeError> {
    let mut event_conn = account_connection(state.inner(), account_tab_id.as_deref())
        .await
        .map_err(|message| CreateRoomInvokeError::Failed { message })?;
    let baseline = event_conn.versioned_snapshot();
    let account_key = account_key_from_app_state(&baseline.state);
    let request_id = event_conn.next_request_id();
    let parent_space_id = options
        .parent_space
        .as_ref()
        .map(|parent| parent.space_id.clone());
    event_conn
        .command(build_create_room_command(request_id, options))
        .await
        .map_err(|e| CreateRoomInvokeError::Failed {
            message: format!("command submit failed: {e}"),
        })?;
    let outcome = event_conn
        .wait_for_request_outcome(
            OutcomeCorrelation::Request(request_id),
            RequestOutcomeExpectation::RoomCreated {
                request_id,
                account_key,
            },
            baseline.generation,
            tokio::time::Instant::now() + CREATE_EVENT_TIMEOUT,
        )
        .await
        .map_err(CreateRoomInvokeError::from)?;
    let RequestOutcome::RoomCreated {
        generation,
        room_id,
        ..
    } = outcome
    else {
        return Err(CreateRoomInvokeError::Failed {
            message: "room creation returned an invalid outcome".to_owned(),
        });
    };
    // The RoomCreated outcome waits for the creation to settle, which Core
    // does only after recording the parent-Space linking result.
    let space_link_failure = parent_space_id.and_then(|space_id| {
        create_room_space_link_failure(&event_conn.versioned_snapshot().state, &space_id, &room_id)
    });
    update_qa_window_title_from_state(&app, state.inner()).await;
    Ok(FrontendCreateRoomSettlement {
        settlement: command_settlement(generation),
        space_link_failure,
    })
}

pub(super) fn create_room_space_link_failure(
    state: &koushi_state::AppState,
    space_id: &str,
    room_id: &str,
) -> Option<koushi_state::OperationFailureKind> {
    match state.space_child_links.latest(space_id, room_id)?.outcome {
        koushi_state::SpaceChildLinkOutcome::Failed { reason } => Some(reason),
        koushi_state::SpaceChildLinkOutcome::Linked => None,
    }
}

#[tauri::command]
pub async fn create_space(
    account_tab_id: Option<String>,
    name: String,
    app: AppHandle,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandSettlement, String> {
    let mut event_conn = account_connection(state.inner(), account_tab_id.as_deref()).await?;
    let baseline = event_conn.versioned_snapshot();
    let account_key = account_key_from_app_state(&baseline.state);
    let request_id = event_conn.next_request_id();
    event_conn
        .command(build_create_space_command(request_id, name))
        .await
        .map_err(|e| format!("command submit failed: {e}"))?;
    let outcome = event_conn
        .wait_for_request_outcome(
            OutcomeCorrelation::Request(request_id),
            RequestOutcomeExpectation::SpaceCreated {
                request_id,
                account_key,
            },
            baseline.generation,
            tokio::time::Instant::now() + CREATE_EVENT_TIMEOUT,
        )
        .await
        .map_err(|error| invoke_error_from_request_outcome("space creation", error))?;
    let RequestOutcome::SpaceCreated { generation, .. } = outcome else {
        return Err("space creation returned an invalid outcome".to_owned());
    };
    update_qa_window_title_from_state(&app, state.inner()).await;
    Ok(command_settlement(generation))
}

/// Start the Rust-owned advisory availability check of a create-room address
/// (#1006). The result arrives as `ui.room_address_availability`.
#[tauri::command]
pub async fn check_room_address_availability(
    account_tab_id: Option<String>,
    alias_localpart: String,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandAdmission, String> {
    let request_id = next_request_id_for(state.inner(), account_tab_id.as_deref()).await?;
    submit_core_command_with_admission(
        state.inner(),
        CoreCommand::Room(RoomCommand::CheckRoomAddressAvailability {
            request_id,
            alias_localpart,
        }),
    )
    .await
}

#[tauri::command]
pub async fn clear_room_address_availability(
    account_tab_id: Option<String>,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandAdmission, String> {
    let request_id = next_request_id_for(state.inner(), account_tab_id.as_deref()).await?;
    submit_core_command_with_admission(
        state.inner(),
        CoreCommand::Room(RoomCommand::ClearRoomAddressAvailability { request_id }),
    )
    .await
}

#[tauri::command]
pub async fn set_space_child(
    account_tab_id: Option<String>,
    space_id: String,
    child_room_id: String,
    app: AppHandle,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandAdmission, String> {
    let request_id = next_request_id_for(state.inner(), account_tab_id.as_deref()).await?;
    let admission = submit_core_command_with_admission(
        state.inner(),
        build_set_space_child_command(request_id, space_id, child_room_id),
    )
    .await?;
    update_qa_window_title_from_state(&app, state.inner()).await;
    Ok(admission)
}

/// Issue #1410: an admin marks a Space child as suggested to members, or not.
#[tauri::command]
pub async fn set_space_child_suggested(
    account_tab_id: Option<String>,
    space_id: String,
    child_room_id: String,
    suggested: bool,
    app: AppHandle,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandAdmission, String> {
    let request_id = next_request_id_for(state.inner(), account_tab_id.as_deref()).await?;
    let admission = submit_core_command_with_admission(
        state.inner(),
        build_set_space_child_suggested_command(request_id, space_id, child_room_id, suggested),
    )
    .await?;
    update_qa_window_title_from_state(&app, state.inner()).await;
    Ok(admission)
}

/// Issue #1410: accept the one-time suggested-rooms offer. Core joins the
/// rooms of the offer it holds; the GUI names none.
#[tauri::command]
pub async fn join_suggested_space_rooms(
    account_tab_id: Option<String>,
    space_id: String,
    app: AppHandle,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandAdmission, String> {
    let request_id = next_request_id_for(state.inner(), account_tab_id.as_deref()).await?;
    let admission = submit_core_command_with_admission(
        state.inner(),
        build_join_suggested_space_rooms_command(request_id, space_id),
    )
    .await?;
    update_qa_window_title_from_state(&app, state.inner()).await;
    Ok(admission)
}

/// Issue #1410: skip the suggested-rooms offer, or close its results.
#[tauri::command]
pub async fn dismiss_suggested_space_rooms(
    account_tab_id: Option<String>,
    space_id: String,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandAdmission, String> {
    let request_id = next_request_id_for(state.inner(), account_tab_id.as_deref()).await?;
    submit_core_command_with_admission(
        state.inner(),
        build_dismiss_suggested_space_rooms_command(request_id, space_id),
    )
    .await
}

#[tauri::command]
pub async fn join_room(
    account_tab_id: Option<String>,
    room_id: String,
    app: AppHandle,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandSettlement, String> {
    let mut event_conn = account_connection(state.inner(), account_tab_id.as_deref()).await?;
    let baseline = event_conn.versioned_snapshot();
    let account_key = account_key_from_app_state(&baseline.state);
    let request_id = event_conn.next_request_id();
    let Some(command) = build_join_room_command(request_id, room_id.clone()) else {
        return Err("room id must not be blank".to_owned());
    };

    event_conn
        .command(command)
        .await
        .map_err(|e| format!("command submit failed: {e}"))?;
    let outcome = event_conn
        .wait_for_request_outcome(
            OutcomeCorrelation::Request(request_id),
            RequestOutcomeExpectation::RoomJoined {
                request_id,
                account_key,
                room_id,
            },
            baseline.generation,
            tokio::time::Instant::now() + ROOM_OPERATION_EVENT_TIMEOUT,
        )
        .await
        .map_err(|error| invoke_error_from_request_outcome("room join", error))?;
    let RequestOutcome::RoomJoined { generation, .. } = outcome else {
        return Err("room join returned an invalid outcome".to_owned());
    };
    update_qa_window_title_from_state(&app, state.inner()).await;
    Ok(command_settlement(generation))
}

#[tauri::command]
pub async fn accept_invite(
    account_tab_id: Option<String>,
    room_id: String,
    app: AppHandle,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandSettlement, String> {
    let mut event_conn = account_connection(state.inner(), account_tab_id.as_deref()).await?;
    let baseline = event_conn.versioned_snapshot();
    let account_key = account_key_from_app_state(&baseline.state);
    let request_id = event_conn.next_request_id();
    event_conn
        .command(build_accept_invite_command(request_id, room_id.clone()))
        .await
        .map_err(|e| format!("command submit failed: {e}"))?;
    let generation = wait_for_room_operation(
        &mut event_conn,
        request_id,
        baseline.generation,
        account_key,
        room_id,
        RoomOperationKind::InviteAccepted,
        ROOM_OPERATION_EVENT_TIMEOUT,
        "invite acceptance",
    )
    .await?;
    update_qa_window_title_from_state(&app, state.inner()).await;
    Ok(command_settlement(generation))
}

#[tauri::command]
pub async fn decline_invite(
    account_tab_id: Option<String>,
    room_id: String,
    app: AppHandle,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandSettlement, String> {
    let mut event_conn = account_connection(state.inner(), account_tab_id.as_deref()).await?;
    let baseline = event_conn.versioned_snapshot();
    let account_key = account_key_from_app_state(&baseline.state);
    let request_id = event_conn.next_request_id();
    event_conn
        .command(build_decline_invite_command(request_id, room_id.clone()))
        .await
        .map_err(|e| format!("command submit failed: {e}"))?;
    let generation = wait_for_room_operation(
        &mut event_conn,
        request_id,
        baseline.generation,
        account_key,
        room_id,
        RoomOperationKind::InviteDeclined,
        ROOM_OPERATION_EVENT_TIMEOUT,
        "invite decline",
    )
    .await?;
    update_qa_window_title_from_state(&app, state.inner()).await;
    Ok(command_settlement(generation))
}

/// #1702: the policy for a missing direct chat. Only an explicit request
/// creates one; otherwise Core reports it missing and creates nothing.
pub(super) fn direct_message_missing_policy(
    create_if_missing: bool,
) -> koushi_protocol::command::DirectMessageMissingPolicy {
    if create_if_missing {
        koushi_protocol::command::DirectMessageMissingPolicy::Create
    } else {
        koushi_protocol::command::DirectMessageMissingPolicy::Report
    }
}

/// What a direct-message start settled to.
enum DirectMessageStart {
    Missing { generation: u64 },
    Started { room_id: String },
}

/// Submit `StartDirectMessage` and wait for its composite outcome (#368): the
/// event payload and the same-account room projection, or `Missing` when the
/// policy reports instead of creating (#1494). The caller passes the account
/// key and generation of the one baseline snapshot it read, so the start is
/// correlated with the session the caller checked. The caller finishes
/// `operation`.
async fn start_direct_message_outcome(
    event_conn: &mut CoreConnection,
    account_key: AccountKey,
    baseline_generation: u64,
    user_id: String,
    create_if_missing: bool,
    label: &str,
) -> Result<(DirectMessageStart, koushi_core::NavigationOperation), String> {
    let request_id = event_conn.next_request_id();
    let operation = event_conn.begin_navigation_operation_for_request(
        koushi_diagnostics::NavigationCause::StartDm,
        koushi_diagnostics::NavigationOrigin::RendererProgrammatic,
        request_id,
    );
    event_conn
        .command(build_start_direct_message_command(
            request_id,
            user_id,
            direct_message_missing_policy(create_if_missing),
        ))
        .await
        .map_err(|e| format!("command submit failed: {e}"))?;
    let outcome = event_conn
        .wait_for_request_outcome(
            OutcomeCorrelation::Request(request_id),
            RequestOutcomeExpectation::DirectMessageStarted {
                request_id,
                account_key,
            },
            baseline_generation,
            tokio::time::Instant::now() + ROOM_OPERATION_EVENT_TIMEOUT,
        )
        .await
        .map_err(|error| invoke_error_from_request_outcome(label, error))?;
    let start = match outcome {
        RequestOutcome::DirectMessageMissing { generation, .. } => {
            DirectMessageStart::Missing { generation }
        }
        RequestOutcome::DirectMessageStarted { room_id, .. } => {
            DirectMessageStart::Started { room_id }
        }
        _ => return Err(format!("{label} returned an invalid outcome")),
    };
    Ok((start, operation))
}

/// Open the direct chat with `user_id`, creating it only when
/// `create_if_missing` (#1702). Without it, a missing direct chat settles as
/// a benign no-op with `status = "missing"` and nothing is created; the
/// renderer asks the user before calling again with `create_if_missing`.
#[tauri::command]
pub async fn start_direct_message(
    account_tab_id: Option<String>,
    user_id: String,
    create_if_missing: bool,
    app: AppHandle,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendDirectMessageSettlement, String> {
    let mut event_conn = account_connection(state.inner(), account_tab_id.as_deref()).await?;
    let baseline = event_conn.versioned_snapshot();
    let account_key = account_key_from_app_state(&baseline.state);
    let (start, operation) = start_direct_message_outcome(
        &mut event_conn,
        account_key,
        baseline.generation,
        user_id,
        create_if_missing,
        "direct message start",
    )
    .await?;
    let room_id = match start {
        DirectMessageStart::Missing { generation } => {
            operation.finish(true);
            return Ok(FrontendDirectMessageSettlement {
                settlement: command_settlement(generation),
                status: FrontendDirectMessageStatus::Missing,
            });
        }
        DirectMessageStart::Started { room_id } => room_id,
    };
    let selected_generation = event_conn
        .select_room_and_wait(room_id.clone(), SELECT_ROOM_EVENT_TIMEOUT)
        .await
        .map_err(super::navigation::invoke_error_from_select_room_error)?;
    operation.finish(true);
    update_qa_window_title_from_state(&app, state.inner()).await;
    Ok(FrontendDirectMessageSettlement {
        settlement: command_settlement(selected_generation),
        status: FrontendDirectMessageStatus::Opened,
    })
}

/// #1494: open (or, only when `create_if_missing`, create) the direct chat
/// with `user_id` and seed the advisory draft before selecting it. Without
/// `create_if_missing`, a missing direct chat settles as a benign no-op with
/// `status = "missing"` and nothing is created. The renderer passes
/// `occupied_editor_room_id` when the open timeline's editor shows text.
#[tauri::command]
pub async fn start_advisory_direct_message(
    account_tab_id: Option<String>,
    user_id: String,
    document: koushi_state::ComposerDocument,
    create_if_missing: bool,
    occupied_editor_room_id: Option<String>,
    app: AppHandle,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendAdvisoryDirectMessageSettlement, String> {
    let mut event_conn = account_connection(state.inner(), account_tab_id.as_deref()).await?;
    // One baseline binds the session check, the seed's account and the start's
    // correlation together.
    let baseline = event_conn.versioned_snapshot();
    let account_key = account_key_from_app_state(&baseline.state);
    let koushi_state::SessionState::Ready(info) = &baseline.state.session else {
        return Err("advisory direct message: session required".to_owned());
    };
    let expected_account = koushi_core::store::session_key_id_from_info(info);
    let (start, operation) = start_direct_message_outcome(
        &mut event_conn,
        account_key,
        baseline.generation,
        user_id,
        create_if_missing,
        "advisory direct message",
    )
    .await?;
    let room_id = match start {
        DirectMessageStart::Missing { generation } => {
            operation.finish(true);
            return Ok(FrontendAdvisoryDirectMessageSettlement {
                settlement: command_settlement(generation),
                status: FrontendDirectMessageStatus::Missing,
                draft: None,
            });
        }
        DirectMessageStart::Started { room_id } => room_id,
    };
    // The renderer names the room whose mounted editor already shows text; it
    // never decides which room is the direct chat. A stored draft is never
    // replaced either (the reducer enforces it; this decides the report).
    let keep_existing = occupied_editor_room_id.as_deref() == Some(room_id.as_str())
        || !event_conn
            .versioned_snapshot()
            .state
            .composer_drafts
            .composer_for_room(&room_id)
            .document
            .is_empty();
    // The seed runs on the same FIFO command lane before the selection, so
    // the selected room hydrates the seeded draft.
    if !keep_existing {
        event_conn
            .command(build_seed_composer_draft_command(
                event_conn.next_request_id(),
                expected_account,
                room_id.clone(),
                document,
            ))
            .await
            .map_err(|e| format!("command submit failed: {e}"))?;
    }
    let selected_generation = event_conn
        .select_room_and_wait(room_id.clone(), SELECT_ROOM_EVENT_TIMEOUT)
        .await
        .map_err(super::navigation::invoke_error_from_select_room_error)?;
    operation.finish(true);
    update_qa_window_title_from_state(&app, state.inner()).await;
    Ok(FrontendAdvisoryDirectMessageSettlement {
        settlement: command_settlement(selected_generation),
        status: FrontendDirectMessageStatus::Opened,
        draft: Some(if keep_existing {
            FrontendAdvisoryDraft::KeptExisting
        } else {
            FrontendAdvisoryDraft::Seeded
        }),
    })
}

#[tauri::command]
pub async fn invite_user(
    account_tab_id: Option<String>,
    room_id: String,
    user_id: String,
    app: AppHandle,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandSettlement, String> {
    let mut event_conn = account_connection(state.inner(), account_tab_id.as_deref()).await?;
    let baseline = event_conn.versioned_snapshot();
    let account_key = account_key_from_app_state(&baseline.state);
    let request_id = event_conn.next_request_id();
    event_conn
        .command(build_invite_user_command(
            request_id,
            room_id.clone(),
            user_id.clone(),
        ))
        .await
        .map_err(|e| format!("command submit failed: {e}"))?;
    let generation = wait_for_room_operation(
        &mut event_conn,
        request_id,
        baseline.generation,
        account_key,
        room_id,
        RoomOperationKind::UserInvited { user_id },
        ROOM_OPERATION_EVENT_TIMEOUT,
        "user invite",
    )
    .await?;
    update_qa_window_title_from_state(&app, state.inner()).await;
    Ok(command_settlement(generation))
}

#[tauri::command]
pub async fn invite_user_to_space(
    account_tab_id: Option<String>,
    space_id: String,
    user_id: String,
    generation: u64,
    app: AppHandle,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandSettlement, String> {
    let mut event_conn = account_connection(state.inner(), account_tab_id.as_deref()).await?;
    let baseline = event_conn.versioned_snapshot();
    let account_key = account_key_from_app_state(&baseline.state);
    let request_id = event_conn.next_request_id();
    event_conn
        .command(build_invite_user_to_space_command(
            request_id,
            space_id.clone(),
            user_id.clone(),
            generation,
        ))
        .await
        .map_err(|e| format!("command submit failed: {e}"))?;
    let generation = wait_for_room_operation(
        &mut event_conn,
        request_id,
        baseline.generation,
        account_key,
        space_id,
        RoomOperationKind::SpaceMemberInviteSettled {
            target_user_id: user_id,
            generation,
        },
        ROOM_OPERATION_EVENT_TIMEOUT,
        "Space member invite",
    )
    .await?;
    update_qa_window_title_from_state(&app, state.inner()).await;
    Ok(command_settlement(generation))
}

#[tauri::command]
#[expect(
    clippy::too_many_arguments,
    reason = "Tauri command: each parameter is a named IPC argument of the renderer contract"
)]
pub async fn update_space_member_role(
    account_tab_id: Option<String>,
    space_id: String,
    user_id: String,
    generation: u64,
    expected_power_levels_revision: Option<String>,
    expected_power_level: i64,
    power_level: i64,
    confirmed: bool,
    app: AppHandle,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandSettlement, String> {
    let mut event_conn = account_connection(state.inner(), account_tab_id.as_deref()).await?;
    let baseline = event_conn.versioned_snapshot();
    let account_key = account_key_from_app_state(&baseline.state);
    let request_id = event_conn.next_request_id();
    event_conn
        .command(build_update_space_member_role_command(
            request_id,
            space_id.clone(),
            user_id.clone(),
            generation,
            expected_power_levels_revision,
            expected_power_level,
            power_level,
            confirmed,
        ))
        .await
        .map_err(|e| format!("command submit failed: {e}"))?;
    let generation = wait_for_room_operation(
        &mut event_conn,
        request_id,
        baseline.generation,
        account_key,
        space_id,
        RoomOperationKind::SpaceMemberRoleUpdated {
            target_user_id: user_id,
            generation,
        },
        ROOM_OPERATION_EVENT_TIMEOUT,
        "Space member role update",
    )
    .await?;
    update_qa_window_title_from_state(&app, state.inner()).await;
    Ok(command_settlement(generation))
}

#[tauri::command]
pub async fn cancel_space_invite(
    account_tab_id: Option<String>,
    space_id: String,
    user_id: String,
    generation: u64,
    app: AppHandle,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandSettlement, String> {
    let mut event_conn = account_connection(state.inner(), account_tab_id.as_deref()).await?;
    let baseline = event_conn.versioned_snapshot();
    let account_key = account_key_from_app_state(&baseline.state);
    let request_id = event_conn.next_request_id();
    event_conn
        .command(build_cancel_space_invite_command(
            request_id,
            space_id.clone(),
            user_id.clone(),
            generation,
        ))
        .await
        .map_err(|e| format!("command submit failed: {e}"))?;
    let generation = wait_for_room_operation(
        &mut event_conn,
        request_id,
        baseline.generation,
        account_key,
        space_id,
        RoomOperationKind::SpaceMemberInviteCancellationSettled {
            target_user_id: user_id,
            generation,
        },
        ROOM_OPERATION_EVENT_TIMEOUT,
        "Space member invite cancellation",
    )
    .await?;
    update_qa_window_title_from_state(&app, state.inner()).await;
    Ok(command_settlement(generation))
}

#[tauri::command]
pub async fn invite_targets(
    account_tab_id: Option<String>,
    room_id: String,
    user_ids: Vec<String>,
    scope: InviteScopeSelection,
    app: AppHandle,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandSettlement, String> {
    let mut event_conn = account_connection(state.inner(), account_tab_id.as_deref()).await?;
    let baseline = event_conn.versioned_snapshot();
    let account_key = account_key_from_app_state(&baseline.state);
    let request_id = event_conn.next_request_id();
    event_conn
        .command(build_invite_targets_command(
            request_id,
            room_id.clone(),
            user_ids.clone(),
            scope.clone(),
        ))
        .await
        .map_err(|e| format!("command submit failed: {e}"))?;
    let generation = wait_for_room_operation(
        &mut event_conn,
        request_id,
        baseline.generation,
        account_key,
        room_id,
        RoomOperationKind::InviteBatch { user_ids, scope },
        ROOM_OPERATION_EVENT_TIMEOUT,
        "invite batch",
    )
    .await?;
    update_qa_window_title_from_state(&app, state.inner()).await;
    Ok(command_settlement(generation))
}

#[expect(
    clippy::too_many_arguments,
    reason = "pre-existing internal signature; grouping its inputs is a separate refactor"
)]
pub(super) async fn wait_for_room_operation(
    event_conn: &mut CoreConnection,
    operation_request_id: RequestId,
    baseline_generation: u64,
    account_key: AccountKey,
    room_id: String,
    operation: RoomOperationKind,
    timeout: std::time::Duration,
    context: &'static str,
) -> Result<u64, String> {
    let outcome = event_conn
        .wait_for_request_outcome(
            OutcomeCorrelation::Request(operation_request_id),
            RequestOutcomeExpectation::RoomOperation {
                request_id: operation_request_id,
                account_key,
                room_id,
                operation,
            },
            baseline_generation,
            tokio::time::Instant::now() + timeout,
        )
        .await
        .map_err(|error| invoke_error_from_request_outcome(context, error))?;
    let RequestOutcome::RoomOperation { generation, .. } = outcome else {
        return Err(format!("{context} returned an invalid outcome"));
    };
    Ok(generation)
}

#[expect(
    clippy::too_many_arguments,
    reason = "mirrors the Tauri command IPC arguments one-to-one"
)]
pub(super) fn build_update_space_member_role_command(
    request_id: koushi_protocol::RequestId,
    space_id: String,
    user_id: String,
    generation: u64,
    expected_power_levels_revision: Option<String>,
    expected_power_level: i64,
    power_level: i64,
    confirmed: bool,
) -> CoreCommand {
    CoreCommand::Room(RoomCommand::UpdateSpaceMemberRole {
        request_id,
        space_id,
        user_id,
        generation,
        expected_power_levels_revision,
        expected_power_level,
        power_level,
        confirmed,
    })
}

pub(super) fn build_leave_room_command(
    request_id: koushi_protocol::RequestId,
    room_id: String,
) -> CoreCommand {
    CoreCommand::Room(RoomCommand::LeaveRoom {
        request_id,
        room_id,
    })
}

pub(super) fn build_leave_space_command(
    request_id: koushi_protocol::RequestId,
    space_id: String,
    child_room_ids: Vec<String>,
) -> CoreCommand {
    CoreCommand::Room(RoomCommand::LeaveSpace {
        request_id,
        space_id,
        child_room_ids,
    })
}

pub(super) fn build_set_space_child_suggested_command(
    request_id: koushi_protocol::RequestId,
    space_id: String,
    child_room_id: String,
    suggested: bool,
) -> CoreCommand {
    CoreCommand::Room(RoomCommand::SetSpaceChildSuggested {
        request_id,
        space_id,
        child_room_id,
        suggested,
    })
}

pub(super) fn build_join_suggested_space_rooms_command(
    request_id: koushi_protocol::RequestId,
    space_id: String,
) -> CoreCommand {
    CoreCommand::Room(RoomCommand::JoinSuggestedSpaceRooms {
        request_id,
        space_id,
        room_ids: Vec::new(),
    })
}

pub(super) fn build_dismiss_suggested_space_rooms_command(
    request_id: koushi_protocol::RequestId,
    space_id: String,
) -> CoreCommand {
    CoreCommand::Room(RoomCommand::DismissSuggestedSpaceRooms {
        request_id,
        space_id,
    })
}

pub(super) fn build_forget_room_command(
    request_id: koushi_protocol::RequestId,
    room_id: String,
) -> CoreCommand {
    CoreCommand::Room(RoomCommand::ForgetRoom {
        request_id,
        room_id,
    })
}

pub(super) fn build_set_room_tag_command(
    request_id: koushi_protocol::RequestId,
    room_id: String,
    tag: RoomTagKind,
    order: Option<f64>,
) -> CoreCommand {
    CoreCommand::Room(RoomCommand::SetTag {
        request_id,
        room_id,
        tag,
        order,
    })
}

pub(super) fn build_remove_room_tag_command(
    request_id: koushi_protocol::RequestId,
    room_id: String,
    tag: RoomTagKind,
) -> CoreCommand {
    CoreCommand::Room(RoomCommand::RemoveTag {
        request_id,
        room_id,
        tag,
    })
}

pub(super) fn build_pin_event_command(
    request_id: koushi_protocol::RequestId,
    room_id: String,
    event_id: String,
) -> CoreCommand {
    CoreCommand::Room(RoomCommand::PinEvent {
        request_id,
        room_id,
        event_id,
    })
}

pub(super) fn build_unpin_event_command(
    request_id: koushi_protocol::RequestId,
    room_id: String,
    event_id: String,
) -> CoreCommand {
    CoreCommand::Room(RoomCommand::UnpinEvent {
        request_id,
        room_id,
        event_id,
    })
}

pub(super) fn build_load_room_settings_command(
    request_id: koushi_protocol::RequestId,
    room_id: String,
) -> CoreCommand {
    CoreCommand::Room(RoomCommand::LoadRoomSettings {
        request_id,
        room_id,
    })
}

pub(super) fn build_load_space_members_command(
    request_id: koushi_protocol::RequestId,
    space_id: String,
    generation: u64,
) -> CoreCommand {
    CoreCommand::Room(RoomCommand::LoadSpaceMembers {
        request_id,
        space_id,
        generation,
    })
}

pub(super) fn build_load_space_children_command(
    request_id: koushi_protocol::RequestId,
    space_id: String,
    generation: u64,
) -> CoreCommand {
    CoreCommand::Room(RoomCommand::LoadSpaceChildren {
        request_id,
        space_id,
        generation,
    })
}

pub(super) fn build_repair_room_timeline_command(
    request_id: koushi_protocol::RequestId,
    room_id: String,
) -> CoreCommand {
    CoreCommand::App(AppCommand::RepairRoomTimeline {
        request_id,
        room_id,
    })
}

pub(super) fn build_force_rotate_outbound_session_command(
    request_id: RequestId,
    room_id: String,
) -> CoreCommand {
    CoreCommand::Room(RoomCommand::ForceRotateOutboundSession {
        request_id,
        room_id,
    })
}

pub(super) fn build_update_room_setting_command(
    request_id: koushi_protocol::RequestId,
    room_id: String,
    change: RoomSettingChange,
) -> CoreCommand {
    CoreCommand::Room(RoomCommand::UpdateRoomSetting {
        request_id,
        room_id,
        change,
    })
}

pub(super) fn build_moderate_room_member_command(
    request_id: koushi_protocol::RequestId,
    room_id: String,
    target_user_id: String,
    action: RoomModerationAction,
    reason: Option<String>,
) -> CoreCommand {
    CoreCommand::Room(RoomCommand::ModerateRoomMember {
        request_id,
        room_id,
        target_user_id,
        action,
        reason,
    })
}

pub(super) fn build_update_room_member_role_command(
    request_id: koushi_protocol::RequestId,
    room_id: String,
    target_user_id: String,
    power_level: i64,
) -> CoreCommand {
    CoreCommand::Room(RoomCommand::UpdateRoomMemberRole {
        request_id,
        room_id,
        target_user_id,
        power_level,
    })
}

pub(super) const ROOM_OPERATION_EVENT_TIMEOUT: std::time::Duration =
    std::time::Duration::from_secs(60);

const CREATE_EVENT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);

mod create_error;
use create_error::CreateRoomInvokeError;

#[cfg(test)]
mod tests;
