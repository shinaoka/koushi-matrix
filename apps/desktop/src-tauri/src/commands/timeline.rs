use super::*;

pub(super) const TIMELINE_PAGE_EVENT_COUNT: u16 = 100;

pub(super) fn trace_tauri_timeline_command(
    stage: &'static str,
    kind: &'static str,
    request_id: RequestId,
) {
    record(
        DiagnosticEvent::new(DiagnosticLevel::Debug, "desktop.timeline", stage)
            .field(DiagnosticField::token("operation", kind))
            .field(DiagnosticField::request_id(
                "request_id",
                request_id.connection_id.0,
                request_id.sequence,
            )),
    );
}

pub(super) fn trace_tauri_timeline_command_elapsed(
    stage: &'static str,
    kind: &'static str,
    request_id: RequestId,
    elapsed_ms: u128,
) {
    record(
        DiagnosticEvent::new(DiagnosticLevel::Debug, "desktop.timeline", stage)
            .field(DiagnosticField::token("operation", kind))
            .field(DiagnosticField::request_id(
                "request_id",
                request_id.connection_id.0,
                request_id.sequence,
            ))
            .field(DiagnosticField::milliseconds("elapsed_ms", elapsed_ms)),
    );
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StageUploadBytesInputItem {
    staged_id: String,
    position: u64,
    filename: String,
    mime_type: String,
    bytes: Vec<u8>,
}

impl std::fmt::Debug for StageUploadBytesInputItem {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("StageUploadBytesInputItem")
            .field("staged_id", &"StagedUploadId(..)")
            .field("position", &self.position)
            .field("filename", &"MediaFilename(..)")
            .field("mime_type", &self.mime_type)
            .field("byte_count", &self.bytes.len())
            .finish()
    }
}

pub(super) fn build_timeline_key(account_key: AccountKey, room_id: String) -> TimelineKey {
    TimelineKey {
        account_key,
        kind: TimelineKind::Room { room_id },
    }
}

#[cfg(test)]
pub(super) fn build_subscribe_focused_timeline_command(
    request_id: koushi_protocol::RequestId,
    account_key: AccountKey,
    room_id: String,
    event_id: String,
) -> CoreCommand {
    CoreCommand::Timeline(TimelineCommand::Subscribe {
        request_id,
        key: TimelineKey {
            account_key,
            kind: TimelineKind::Focused { room_id, event_id },
        },
        initial_backfill: koushi_protocol::command::InitialBackfillPolicy::Disabled,
    })
}

pub(super) fn build_paginate_timeline_backwards_command(
    request_id: koushi_protocol::RequestId,
    account_key: AccountKey,
    room_id: String,
) -> CoreCommand {
    CoreCommand::Timeline(TimelineCommand::Paginate {
        request_id,
        key: build_timeline_key(account_key, room_id),
        direction: PaginationDirection::Backward,
        event_count: TIMELINE_PAGE_EVENT_COUNT,
    })
}

/// #1668/#1675: an anchored (`Focused`) timeline pages in both directions on
/// its full key. Core owns the direction rule (forward only on `Focused`).
pub(super) fn build_paginate_timeline_command(
    request_id: koushi_protocol::RequestId,
    account_key: AccountKey,
    kind: TimelineKind,
    direction: PaginationDirection,
) -> CoreCommand {
    CoreCommand::Timeline(TimelineCommand::Paginate {
        request_id,
        key: TimelineKey { account_key, kind },
        direction,
        event_count: TIMELINE_PAGE_EVENT_COUNT,
    })
}

pub(super) fn build_paginate_thread_timeline_backwards_command(
    request_id: koushi_protocol::RequestId,
    account_key: AccountKey,
    room_id: String,
    root_event_id: String,
) -> CoreCommand {
    CoreCommand::Timeline(TimelineCommand::Paginate {
        request_id,
        key: TimelineKey {
            account_key,
            kind: TimelineKind::Thread {
                room_id,
                root_event_id,
            },
        },
        direction: PaginationDirection::Backward,
        event_count: TIMELINE_PAGE_EVENT_COUNT,
    })
}

pub(super) fn build_open_timeline_at_timestamp_command(
    request_id: koushi_protocol::RequestId,
    room_id: String,
    timestamp_ms: u64,
) -> CoreCommand {
    CoreCommand::App(AppCommand::OpenTimelineAtTimestamp {
        request_id,
        room_id,
        timestamp_ms,
    })
}

pub(super) fn build_update_navigation_scroll_anchor_command(
    request_id: koushi_protocol::RequestId,
    room_id: String,
    anchor: TimelineScrollAnchor,
) -> CoreCommand {
    CoreCommand::App(AppCommand::TimelineScrollAnchorUpdated {
        request_id,
        room_id,
        anchor,
    })
}

#[expect(
    clippy::too_many_arguments,
    reason = "mirrors the Tauri command IPC arguments one-to-one"
)]
pub(super) fn build_observe_timeline_viewport_command(
    request_id: koushi_protocol::RequestId,
    account_key: AccountKey,
    room_id: String,
    first_visible_event_id: Option<String>,
    last_visible_event_id: Option<String>,
    visible_gap_ids: Vec<TimelineGapId>,
    at_bottom: bool,
    bottom_arrival: TimelineBottomArrival,
    thread_root_event_id: Option<String>,
    display_window_revision: Option<u64>,
    settled_thread_reply_event_ids: Vec<String>,
    settled_thread_reply_generation: Option<u64>,
    settled_thread_reply_actor_generation: Option<u64>,
) -> CoreCommand {
    let key = match thread_root_event_id {
        Some(root_event_id) => TimelineKey {
            account_key,
            kind: TimelineKind::Thread {
                room_id,
                root_event_id,
            },
        },
        None => build_timeline_key(account_key, room_id),
    };
    CoreCommand::Timeline(TimelineCommand::ObserveViewport {
        request_id,
        key,
        observation: TimelineViewportObservation {
            settled_thread_reply_event_ids,
            settled_thread_reply_generation,
            settled_thread_reply_actor_generation,
            first_visible_event_id,
            last_visible_event_id,
            visible_gap_ids,
            at_bottom,
            bottom_arrival,
            display_window_revision,
        },
    })
}

#[cfg(test)]
pub(super) fn build_send_text_command(
    request_id: koushi_protocol::RequestId,
    account_key: AccountKey,
    room_id: String,
    transaction_id: String,
    document: ComposerDocument,
) -> Option<CoreCommand> {
    if document.plain_body().trim().is_empty() {
        return None;
    }
    Some(CoreCommand::Timeline(TimelineCommand::SendText {
        request_id,
        key: build_timeline_key(account_key, room_id),
        transaction_id,
        document,
    }))
}

#[expect(
    clippy::too_many_arguments,
    reason = "mirrors the Tauri command IPC arguments one-to-one"
)]
pub(super) fn build_submit_text_command(
    request_id: RequestId,
    expected_account: koushi_protocol::SessionKeyId,
    submission_id: SubmissionId,
    account_key: AccountKey,
    room_id: String,
    transaction_id: String,
    document: ComposerDocument,
    draft_revision: ComposerDraftRevision,
) -> Option<CoreCommand> {
    if document.plain_body().trim().is_empty() {
        return None;
    }
    Some(CoreCommand::Timeline(TimelineCommand::SubmitText {
        request_id,
        expected_account,
        submission_id,
        key: build_timeline_key(account_key, room_id),
        transaction_id,
        document,
        draft_revision,
    }))
}

pub(super) fn build_schedule_send_command(
    request_id: koushi_protocol::RequestId,
    expected_account: koushi_protocol::SessionKeyId,
    target: koushi_state::ComposerTarget,
    document: ComposerDocument,
    send_at_ms: u64,
    draft_revision: ComposerDraftRevision,
) -> Option<CoreCommand> {
    if document.plain_body().trim().is_empty() {
        return None;
    }
    let (room_id, thread_root_event_id) = match target {
        koushi_state::ComposerTarget::Main { room_id } => (room_id, None),
        koushi_state::ComposerTarget::Thread {
            room_id,
            root_event_id,
        } => (room_id, Some(root_event_id)),
    };
    Some(CoreCommand::App(AppCommand::ScheduleSend {
        request_id,
        expected_account,
        room_id,
        thread_root_event_id,
        document,
        send_at_ms,
        draft_revision,
    }))
}

pub(super) fn build_cancel_scheduled_send_command(
    request_id: koushi_protocol::RequestId,
    scheduled_id: String,
) -> Option<CoreCommand> {
    if scheduled_id.trim().is_empty() {
        return None;
    }
    Some(CoreCommand::App(AppCommand::CancelScheduledSend {
        request_id,
        scheduled_id,
    }))
}

pub(super) fn build_reschedule_scheduled_send_command(
    request_id: koushi_protocol::RequestId,
    scheduled_id: String,
    document: koushi_state::ComposerDocument,
    send_at_ms: u64,
) -> Option<CoreCommand> {
    if scheduled_id.trim().is_empty() || document.plain_body().trim().is_empty() {
        return None;
    }
    Some(CoreCommand::App(AppCommand::RescheduleScheduledSend {
        request_id,
        scheduled_id,
        document,
        send_at_ms,
    }))
}

pub(super) fn build_retry_send_command(
    request_id: koushi_protocol::RequestId,
    account_key: AccountKey,
    room_id: String,
    transaction_id: String,
) -> Option<CoreCommand> {
    if transaction_id.trim().is_empty() {
        return None;
    }
    Some(CoreCommand::Timeline(TimelineCommand::RetrySend {
        request_id,
        key: build_timeline_key(account_key, room_id),
        transaction_id,
    }))
}

pub(super) fn build_cancel_send_command(
    request_id: koushi_protocol::RequestId,
    account_key: AccountKey,
    room_id: String,
    transaction_id: String,
) -> Option<CoreCommand> {
    if transaction_id.trim().is_empty() {
        return None;
    }
    Some(CoreCommand::Timeline(TimelineCommand::CancelSend {
        request_id,
        key: build_timeline_key(account_key, room_id),
        transaction_id,
    }))
}

pub(super) fn build_download_media_command(
    request_id: koushi_protocol::RequestId,
    account_key: AccountKey,
    room_id: String,
    event_id: String,
    timeline_key: Option<TimelineKey>,
) -> Option<CoreCommand> {
    if event_id.trim().is_empty() {
        return None;
    }
    let key = timeline_key
        .map(|timeline_key| TimelineKey {
            account_key: account_key.clone(),
            kind: timeline_key.kind,
        })
        .unwrap_or_else(|| build_timeline_key(account_key, room_id));
    Some(CoreCommand::Timeline(TimelineCommand::DownloadMedia {
        request_id,
        key,
        event_id,
        selection: MediaDownloadSelection::File,
    }))
}

pub(super) fn build_request_reply_quote_thumbnail_command(
    request_id: koushi_protocol::RequestId,
    account_key: AccountKey,
    room_id: String,
    quoted_event_id: String,
    timeline_key: Option<TimelineKey>,
) -> Option<CoreCommand> {
    if quoted_event_id.trim().is_empty() {
        return None;
    }
    let key = timeline_key
        .map(|timeline_key| TimelineKey {
            account_key: account_key.clone(),
            kind: timeline_key.kind,
        })
        .unwrap_or_else(|| build_timeline_key(account_key, room_id));
    Some(CoreCommand::Timeline(
        TimelineCommand::RequestReplyQuoteThumbnail {
            request_id,
            key,
            quoted_event_id,
        },
    ))
}

/// The gallery is per room, so the command always targets the room's main
/// (live) timeline actor, which owns the media browser.
pub(super) fn build_paginate_media_gallery_command(
    request_id: koushi_protocol::RequestId,
    account_key: AccountKey,
    room_id: String,
) -> Option<CoreCommand> {
    if room_id.trim().is_empty() {
        return None;
    }
    Some(CoreCommand::Timeline(
        TimelineCommand::PaginateMediaGallery {
            request_id,
            key: build_timeline_key(account_key, room_id),
        },
    ))
}

pub(super) fn build_load_message_source_command(
    request_id: koushi_protocol::RequestId,
    account_key: AccountKey,
    room_id: String,
    event_id: String,
) -> Option<CoreCommand> {
    if event_id.trim().is_empty() {
        return None;
    }
    Some(CoreCommand::Timeline(TimelineCommand::LoadMessageSource {
        request_id,
        key: build_timeline_key(account_key, room_id),
        event_id,
    }))
}

pub(super) fn build_request_room_key_command(
    request_id: koushi_protocol::RequestId,
    account_key: AccountKey,
    room_id: String,
    event_id: String,
    origin: koushi_protocol::KeyRequestOrigin,
    timeline_key: Option<TimelineKey>,
) -> Option<CoreCommand> {
    if event_id.trim().is_empty() {
        return None;
    }
    let key = match timeline_key {
        Some(timeline_key) => TimelineKey {
            account_key,
            kind: timeline_key.kind,
        },
        None => build_timeline_key(account_key, room_id),
    };
    Some(CoreCommand::Timeline(TimelineCommand::RequestRoomKey {
        request_id,
        key,
        event_id,
        origin,
    }))
}

pub(super) fn build_request_late_decryption_command(
    request_id: koushi_protocol::RequestId,
    account_key: AccountKey,
    room_id: String,
    timeline_key: Option<TimelineKey>,
) -> Option<CoreCommand> {
    let key = match timeline_key {
        Some(timeline_key) => TimelineKey {
            account_key,
            kind: timeline_key.kind,
        },
        None => build_timeline_key(account_key, room_id),
    };
    Some(CoreCommand::Timeline(
        TimelineCommand::RequestLateDecryption { request_id, key },
    ))
}

pub(super) fn build_load_link_previews_command(
    request_id: koushi_protocol::RequestId,
    account_key: AccountKey,
    room_id: String,
    event_id: String,
) -> Option<CoreCommand> {
    if event_id.trim().is_empty() {
        return None;
    }
    Some(CoreCommand::Timeline(TimelineCommand::LoadLinkPreviews {
        request_id,
        key: build_timeline_key(account_key, room_id),
        event_id,
    }))
}

pub(super) fn build_hide_link_preview_command(
    request_id: koushi_protocol::RequestId,
    account_key: AccountKey,
    room_id: String,
    event_id: String,
) -> Option<CoreCommand> {
    if event_id.trim().is_empty() {
        return None;
    }
    Some(CoreCommand::Timeline(TimelineCommand::HideLinkPreview {
        request_id,
        key: build_timeline_key(account_key, room_id),
        event_id,
    }))
}

pub(super) fn build_forward_message_command(
    request_id: koushi_protocol::RequestId,
    account_key: AccountKey,
    room_id: String,
    source_event_id: String,
    destination_room_id: String,
    transaction_id: String,
) -> Option<CoreCommand> {
    if source_event_id.trim().is_empty()
        || destination_room_id.trim().is_empty()
        || transaction_id.trim().is_empty()
    {
        return None;
    }
    Some(CoreCommand::Timeline(TimelineCommand::ForwardMessage {
        request_id,
        key: build_timeline_key(account_key, room_id),
        source_event_id,
        destination_room_id,
        transaction_id,
    }))
}

pub(super) fn build_edit_message_command(
    request_id: koushi_protocol::RequestId,
    account_key: AccountKey,
    room_id: String,
    event_id: String,
    document: ComposerDocument,
) -> Option<CoreCommand> {
    if document.plain_body().trim().is_empty() {
        return None;
    }
    Some(CoreCommand::Timeline(TimelineCommand::EditText {
        request_id,
        key: build_timeline_key(account_key, room_id),
        event_id,
        document,
    }))
}

pub(super) fn build_redact_message_command(
    request_id: koushi_protocol::RequestId,
    account_key: AccountKey,
    room_id: String,
    event_id: String,
) -> CoreCommand {
    CoreCommand::Timeline(TimelineCommand::Redact {
        request_id,
        key: build_timeline_key(account_key, room_id),
        event_id,
    })
}

pub(super) fn build_send_reaction_command(
    request_id: koushi_protocol::RequestId,
    account_key: AccountKey,
    room_id: String,
    event_id: String,
    reaction_key: String,
) -> Option<CoreCommand> {
    if event_id.trim().is_empty() || reaction_key.trim().is_empty() {
        return None;
    }
    Some(CoreCommand::Timeline(TimelineCommand::SendReaction {
        request_id,
        key: build_timeline_key(account_key, room_id),
        event_id,
        reaction_key,
    }))
}

pub(super) fn build_redact_reaction_command(
    request_id: koushi_protocol::RequestId,
    account_key: AccountKey,
    room_id: String,
    event_id: String,
    reaction_key: String,
    reaction_event_id: String,
) -> Option<CoreCommand> {
    if event_id.trim().is_empty()
        || reaction_key.trim().is_empty()
        || reaction_event_id.trim().is_empty()
    {
        return None;
    }
    Some(CoreCommand::Timeline(TimelineCommand::RedactReaction {
        request_id,
        key: build_timeline_key(account_key, room_id),
        event_id,
        reaction_key,
        reaction_event_id,
    }))
}

pub(super) fn build_start_poll_command(
    request_id: koushi_protocol::RequestId,
    account_key: AccountKey,
    room_id: String,
    question: String,
    options: Vec<String>,
    kind: koushi_state::PollKind,
    max_selections: u8,
) -> Option<CoreCommand> {
    if room_id.trim().is_empty() || question.trim().is_empty() || options.len() < 2 {
        return None;
    }
    Some(CoreCommand::Timeline(TimelineCommand::StartPoll {
        request_id,
        key: build_timeline_key(account_key, room_id),
        question,
        options,
        kind,
        max_selections,
    }))
}

/// #2519: the renderer reports the clicked option only; Rust derives the
/// `CastVote` payload from its pending selection (`TogglePollOption`).
pub(super) fn build_cast_poll_vote_command(
    request_id: koushi_protocol::RequestId,
    account_key: AccountKey,
    room_id: String,
    poll_event_id: String,
    option_id: String,
) -> Option<CoreCommand> {
    if room_id.trim().is_empty() || poll_event_id.trim().is_empty() || option_id.trim().is_empty() {
        return None;
    }
    Some(CoreCommand::Timeline(TimelineCommand::TogglePollOption {
        request_id,
        key: build_timeline_key(account_key, room_id),
        poll_event_id,
        option_id,
    }))
}

pub(super) fn build_end_poll_command(
    request_id: koushi_protocol::RequestId,
    account_key: AccountKey,
    room_id: String,
    poll_event_id: String,
) -> Option<CoreCommand> {
    if room_id.trim().is_empty() || poll_event_id.trim().is_empty() {
        return None;
    }
    Some(CoreCommand::Timeline(TimelineCommand::EndPoll {
        request_id,
        key: build_timeline_key(account_key, room_id),
        poll_event_id,
    }))
}

pub(super) fn build_send_read_receipt_command(
    request_id: koushi_protocol::RequestId,
    account_key: AccountKey,
    room_id: String,
    event_id: String,
    thread_root_event_id: Option<String>,
) -> Option<CoreCommand> {
    if event_id.trim().is_empty() {
        return None;
    }
    let key = match thread_root_event_id.filter(|root_event_id| !root_event_id.trim().is_empty()) {
        Some(root_event_id) => TimelineKey {
            account_key,
            kind: TimelineKind::Thread {
                room_id,
                root_event_id,
            },
        },
        None => build_timeline_key(account_key, room_id),
    };
    Some(CoreCommand::Timeline(TimelineCommand::SendReadReceipt {
        request_id,
        key,
        event_id,
    }))
}

pub(super) fn build_set_fully_read_command(
    request_id: koushi_protocol::RequestId,
    account_key: AccountKey,
    room_id: String,
    event_id: String,
) -> Option<CoreCommand> {
    if event_id.trim().is_empty() {
        return None;
    }
    Some(CoreCommand::Timeline(TimelineCommand::SetFullyRead {
        request_id,
        key: build_timeline_key(account_key, room_id),
        event_id,
    }))
}

const SUBMISSION_SETTLEMENT_TIMEOUT: Duration = Duration::from_secs(10);
const COMPOSER_DRAFT_ACCEPTANCE_TIMEOUT: Duration = Duration::from_secs(10);

async fn submit_required_admission(
    state: &CoreRuntimeState,
    command: Option<CoreCommand>,
    validation_error: &'static str,
) -> Result<FrontendCommandAdmission, String> {
    let command = command.ok_or_else(|| validation_error.to_owned())?;
    submit_core_command_with_admission(state, command).await
}

fn composer_draft_revision(
    state: &koushi_state::AppState,
    target: &koushi_state::ComposerTarget,
) -> koushi_state::ComposerDraftRevision {
    match target {
        koushi_state::ComposerTarget::Main { room_id } => {
            state.composer_drafts.room_revision(room_id)
        }
        koushi_state::ComposerTarget::Thread {
            room_id,
            root_event_id,
        } => state
            .composer_drafts
            .thread_revision(room_id, root_event_id),
    }
}

fn parse_composer_wire_tokens(
    renderer_generation: &str,
    lease_id: &str,
) -> Result<
    (
        koushi_core::composer_draft_lifecycle::ComposerRendererGeneration,
        koushi_core::composer_draft_lifecycle::ComposerDraftLeaseId,
    ),
    String,
> {
    let generation = koushi_core::composer_draft_lifecycle::ComposerRendererGeneration::parse_wire(
        renderer_generation,
    )
    .map_err(|_| "composer renderer generation is invalid".to_owned())?;
    let lease = koushi_core::composer_draft_lifecycle::ComposerDraftLeaseId::parse_wire(lease_id)
        .map_err(|_| "composer draft lease is invalid".to_owned())?;
    Ok((generation, lease))
}

fn acquire_terminal_composer_permit(
    connection: &CoreConnection,
    generation: koushi_core::composer_draft_lifecycle::ComposerRendererGeneration,
    lease_id: koushi_core::composer_draft_lifecycle::ComposerDraftLeaseId,
    account: &koushi_protocol::SessionKeyId,
    target: &koushi_state::ComposerTarget,
) -> Result<koushi_core::composer_draft_lifecycle::ComposerDraftCommandPermit, String> {
    connection
        .acquire_composer_draft_command_permit_for_active_target(
            account.clone(),
            target.clone(),
            generation,
            lease_id,
        )
        .map_err(|_| "composer draft lease mismatch".to_owned())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ComposerDraftLeaseResponse {
    renderer_generation: String,
    lease_id: String,
    revision: koushi_state::ComposerDraftRevision,
    last_accepted_clear_revision: koushi_state::ComposerDraftRevision,
    has_authoritative_content: bool,
}

#[tauri::command]
pub async fn begin_composer_draft_renderer_generation(
    account_tab_id: Option<String>,
    state: State<'_, CoreRuntimeState>,
) -> Result<String, String> {
    let connection = account_connection(state.inner(), account_tab_id.as_deref()).await?;
    connection
        .begin_composer_draft_renderer_generation()
        .map(|generation| generation.to_wire_string())
        .map_err(|_| "composer renderer generation unavailable".to_owned())
}

#[tauri::command]
pub async fn acquire_composer_draft_lease(
    account_tab_id: Option<String>,
    account_homeserver: String,
    account_user_id: String,
    account_device_id: String,
    target: koushi_state::ComposerTarget,
    renderer_generation: String,
    state: State<'_, CoreRuntimeState>,
) -> Result<ComposerDraftLeaseResponse, String> {
    if account_homeserver.is_empty() || account_user_id.is_empty() || account_device_id.is_empty() {
        return Err("composer draft owner is incomplete".to_owned());
    }
    let expected_account = koushi_protocol::SessionKeyId {
        homeserver: account_homeserver,
        user_id: account_user_id,
        device_id: account_device_id,
    };
    let generation = koushi_core::composer_draft_lifecycle::ComposerRendererGeneration::parse_wire(
        &renderer_generation,
    )
    .map_err(|_| "composer renderer generation is invalid".to_owned())?;
    let connection = account_connection(state.inner(), account_tab_id.as_deref()).await?;
    let admission = connection
        .acquire_composer_draft_lease_for_active_target(expected_account, generation, target)
        .map_err(|_| "composer draft lease unavailable".to_owned())?;
    Ok(ComposerDraftLeaseResponse {
        renderer_generation: generation.to_wire_string(),
        lease_id: admission.lease_id.to_wire_string(),
        revision: admission.revision,
        last_accepted_clear_revision: admission.last_accepted_clear_revision,
        has_authoritative_content: admission.has_authoritative_content,
    })
}

#[tauri::command]
pub async fn release_composer_draft_lease(
    account_tab_id: Option<String>,
    lease_id: String,
    renderer_generation: String,
    state: State<'_, CoreRuntimeState>,
) -> Result<(), String> {
    let (generation, lease) = parse_composer_wire_tokens(&renderer_generation, &lease_id)?;
    account_connection(state.inner(), account_tab_id.as_deref())
        .await?
        .release_composer_draft_lease(generation, lease)
        .map_err(|_| "composer draft lease mismatch".to_owned())
}

fn next_composer_draft_acceptance_revision(
    state: &koushi_state::AppState,
    target: &koushi_state::ComposerTarget,
    submitted_revision: koushi_state::ComposerDraftRevision,
) -> Result<koushi_state::ComposerDraftRevision, String> {
    koushi_state::ComposerDraftRevision::checked_successor(
        composer_draft_revision(state, target),
        submitted_revision,
    )
    .map_err(|_| "composer draft revision exhausted".to_owned())
}

async fn wait_for_composer_draft_acceptance(
    event_conn: &mut CoreConnection,
    request_id: RequestId,
    account_key: AccountKey,
    target: koushi_state::ComposerTarget,
    expected_revision: koushi_state::ComposerDraftRevision,
    baseline_generation: u64,
) -> Result<(koushi_state::ComposerDraftRevision, u64), String> {
    match event_conn
        .wait_for_request_outcome(
            OutcomeCorrelation::Request(request_id),
            RequestOutcomeExpectation::ComposerAccepted {
                request_id,
                account_key,
                target,
                expected_revision,
            },
            baseline_generation,
            tokio::time::Instant::now() + COMPOSER_DRAFT_ACCEPTANCE_TIMEOUT,
        )
        .await
        .map_err(|error| invoke_error_from_request_outcome("composer draft acceptance", error))?
    {
        RequestOutcome::ComposerAccepted {
            revision,
            generation,
            ..
        } => Ok((revision, generation)),
        _ => Err("composer draft acceptance: invalid request outcome".to_owned()),
    }
}

async fn wait_for_submission_settlement(
    event_conn: &mut CoreConnection,
    request_id: RequestId,
    account_key: AccountKey,
    target: koushi_state::ComposerTarget,
    submission_id: SubmissionId,
    baseline_generation: u64,
) -> Result<SubmissionResponse, SubmissionFailure> {
    let outcome = event_conn
        .wait_for_request_outcome(
            OutcomeCorrelation::Submission {
                request_id,
                submission_id: submission_id.clone(),
            },
            RequestOutcomeExpectation::Submission {
                request_id,
                account_key,
                target,
                submission_id: submission_id.clone(),
            },
            baseline_generation,
            tokio::time::Instant::now() + SUBMISSION_SETTLEMENT_TIMEOUT,
        )
        .await
        .map_err(submission_failure_from_outcome_error)?;
    let (outcome, transaction_id, generation) = match outcome {
        RequestOutcome::SubmissionAccepted {
            transaction_id,
            generation,
            ..
        } => (
            SubmissionOutcome::Accepted,
            Some(transaction_id),
            generation,
        ),
        RequestOutcome::SubmissionRejected {
            kind, generation, ..
        } => (SubmissionOutcome::Rejected { kind }, None, generation),
        _ => return Err(SubmissionFailure::SubmitFailed),
    };
    Ok(SubmissionResponse {
        outcome,
        submission_id,
        transaction_id,
        settlement: command_settlement(generation),
    })
}

fn submission_failure_from_outcome_error(error: RequestOutcomeError) -> SubmissionFailure {
    match error {
        RequestOutcomeError::TimedOut => SubmissionFailure::Timeout,
        RequestOutcomeError::Disconnected => SubmissionFailure::Disconnected,
        RequestOutcomeError::Lagged => SubmissionFailure::Lagged,
        RequestOutcomeError::OperationFailed { .. }
        | RequestOutcomeError::FailedNoOp { .. }
        | RequestOutcomeError::InvalidOutcome => SubmissionFailure::SubmitFailed,
    }
}

/// #2341 / #52: the composer draft as the timeline will draw it once sent.
///
/// A pure Core computation over the draft, this account's composer formatting
/// settings, and the Rust-owned image packs (for custom-emoji shortcodes); the
/// renderer draws the answer with the message renderer and never parses
/// Markdown or resolves shortcodes itself.
#[tauri::command]
pub async fn render_composer_preview(
    account_tab_id: Option<String>,
    room_id: Option<String>,
    document: koushi_state::ComposerDocument,
    state: State<'_, CoreRuntimeState>,
) -> Result<koushi_protocol::event::ComposerPreview, String> {
    let snapshot = account_connection(state.inner(), account_tab_id.as_deref())
        .await?
        .snapshot();
    Ok(koushi_core::timeline::render_composer_preview_for_state(
        document,
        &snapshot,
        room_id.as_deref(),
    ))
}

/// #52: resolve custom-emoji shortcodes present in a composer draft using the
/// Rust-owned image-pack precedence rules (room packs first, then account pack).
#[tauri::command]
pub async fn resolve_composer_shortcodes(
    account_tab_id: Option<String>,
    room_id: Option<String>,
    text: String,
    state: State<'_, CoreRuntimeState>,
) -> Result<Vec<koushi_state::ResolvedCustomEmoji>, String> {
    let snapshot = account_connection(state.inner(), account_tab_id.as_deref())
        .await?
        .snapshot();
    Ok(koushi_state::resolve_composer_text_custom_emojis(
        &text,
        snapshot.settings.values.composer.formatting_options(),
        &snapshot.image_packs,
        room_id.as_deref(),
    ))
}

#[tauri::command]
pub async fn resolve_composer_key_action(
    account_tab_id: Option<String>,
    surface: ComposerSurface,
    key_event: ComposerKeyEvent,
    autocomplete_open: bool,
    send_enabled: bool,
    state: State<'_, CoreRuntimeState>,
) -> Result<ComposerResolvedAction, String> {
    let snapshot = account_connection(state.inner(), account_tab_id.as_deref())
        .await?
        .snapshot();
    Ok(koushi_state::resolve_composer_key_action(
        key_event,
        ComposerResolverContext {
            surface,
            send_shortcut: snapshot.settings.values.keyboard.composer_send_shortcut,
            autocomplete_open,
            send_enabled,
        },
    ))
}

#[tauri::command]
pub async fn paginate_timeline_backwards(
    account_tab_id: Option<String>,
    room_id: String,
    app: AppHandle,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandAdmission, String> {
    let account_key = account_key_from_snapshot(state.inner(), account_tab_id.as_deref()).await?;
    let request_id = next_request_id_for(state.inner(), account_tab_id.as_deref()).await?;
    trace_tauri_timeline_command("submit", "paginate_backwards", request_id);
    let admission = submit_core_command_with_admission(
        state.inner(),
        build_paginate_timeline_backwards_command(request_id, account_key, room_id),
    )
    .await?;
    update_qa_window_title_from_state(&app, state.inner()).await;
    Ok(admission)
}

#[tauri::command]
pub async fn paginate_timeline(
    account_tab_id: Option<String>,
    timeline_key: TimelineKey,
    direction: PaginationDirection,
    app: AppHandle,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandAdmission, String> {
    let account_key = account_key_from_snapshot(state.inner(), account_tab_id.as_deref()).await?;
    let request_id = next_request_id_for(state.inner(), account_tab_id.as_deref()).await?;
    let operation = match direction {
        PaginationDirection::Forward => "paginate_forwards",
        PaginationDirection::Backward => "paginate_backwards",
    };
    trace_tauri_timeline_command("submit", operation, request_id);
    let admission = submit_core_command_with_admission(
        state.inner(),
        build_paginate_timeline_command(request_id, account_key, timeline_key.kind, direction),
    )
    .await?;
    update_qa_window_title_from_state(&app, state.inner()).await;
    Ok(admission)
}

#[tauri::command]
pub async fn return_timeline_to_live(
    account_tab_id: Option<String>,
    timeline_key: TimelineKey,
    app: AppHandle,
    state: State<'_, CoreRuntimeState>,
) -> Result<(), String> {
    let account_key = account_key_from_snapshot(state.inner(), account_tab_id.as_deref()).await?;
    let request_id = next_request_id_for(state.inner(), account_tab_id.as_deref()).await?;
    let key = TimelineKey {
        account_key,
        kind: timeline_key.kind,
    };
    submit_core_command(
        state.inner(),
        CoreCommand::Timeline(TimelineCommand::ReturnToLive { request_id, key }),
    )
    .await?;
    update_qa_window_title_from_state(&app, state.inner()).await;
    Ok(())
}

#[tauri::command]
pub async fn ensure_timeline_subscribed(
    account_tab_id: Option<String>,
    timeline_key: TimelineKey,
    app: AppHandle,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandAdmission, String> {
    let account_key = account_key_from_snapshot(state.inner(), account_tab_id.as_deref()).await?;
    let request_id = next_request_id_for(state.inner(), account_tab_id.as_deref()).await?;
    trace_tauri_timeline_command("submit", "ensure_subscribed", request_id);
    let key = TimelineKey {
        account_key,
        kind: timeline_key.kind,
    };
    // #1473: a thread recovery only replays a retained actor; Core builds
    // thread actors solely through the `OpenThread` hydration path.
    let command = if matches!(key.kind, TimelineKind::Thread { .. }) {
        TimelineCommand::EnsureSubscribed {
            request_id,
            key,
            replay_existing: true,
        }
    } else {
        TimelineCommand::Subscribe {
            request_id,
            key,
            initial_backfill: koushi_protocol::command::InitialBackfillPolicy::Disabled,
        }
    };
    let admission =
        submit_core_command_with_admission(state.inner(), CoreCommand::Timeline(command)).await?;
    update_qa_window_title_from_state(&app, state.inner()).await;
    Ok(admission)
}

#[tauri::command]
pub async fn paginate_thread_timeline_backwards(
    account_tab_id: Option<String>,
    room_id: String,
    root_event_id: String,
    app: AppHandle,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandAdmission, String> {
    let account_key = account_key_from_snapshot(state.inner(), account_tab_id.as_deref()).await?;
    let request_id = next_request_id_for(state.inner(), account_tab_id.as_deref()).await?;
    let admission = submit_core_command_with_admission(
        state.inner(),
        build_paginate_thread_timeline_backwards_command(
            request_id,
            account_key,
            room_id,
            root_event_id,
        ),
    )
    .await?;
    update_qa_window_title_from_state(&app, state.inner()).await;
    Ok(admission)
}

#[tauri::command]
#[expect(
    clippy::too_many_arguments,
    reason = "Tauri command: each parameter is a named IPC argument of the renderer contract"
)]
pub async fn send_text(
    account_tab_id: Option<String>,
    account_homeserver: String,
    account_user_id: String,
    account_device_id: String,
    lease_id: String,
    renderer_generation: String,
    submission_id: String,
    room_id: String,
    document: koushi_state::ComposerDocument,
    draft_revision: koushi_state::ComposerDraftRevision,
    app: AppHandle,
    state: State<'_, CoreRuntimeState>,
) -> Result<SubmissionResponse, SubmissionFailure> {
    if document.plain_body().trim().is_empty() {
        return Err(SubmissionFailure::Invalid);
    }

    let transaction_id = super::next_transaction_id("desktop");
    let expected_account = koushi_protocol::SessionKeyId {
        homeserver: account_homeserver,
        user_id: account_user_id,
        device_id: account_device_id,
    };
    let (generation, lease) = parse_composer_wire_tokens(&renderer_generation, &lease_id)
        .map_err(|_| SubmissionFailure::SubmitFailed)?;
    let mut event_conn = account_connection(state.inner(), account_tab_id.as_deref())
        .await
        .map_err(|_| SubmissionFailure::SubmitFailed)?;
    let target = koushi_state::ComposerTarget::Main {
        room_id: room_id.clone(),
    };
    let _terminal_permit = acquire_terminal_composer_permit(
        &event_conn,
        generation,
        lease,
        &expected_account,
        &target,
    )
    .map_err(|_| SubmissionFailure::SubmitFailed)?;
    let baseline_generation = event_conn.state_generation();
    let request_id = event_conn.next_request_id();
    let account_key = account_key_from_app_state(&event_conn.snapshot());
    let submission_id = SubmissionId::new(submission_id);
    if let Some(command) = build_submit_text_command(
        request_id,
        expected_account,
        submission_id.clone(),
        account_key.clone(),
        room_id,
        transaction_id,
        document,
        draft_revision,
    ) {
        event_conn
            .command_with_composer_lease(generation, lease, command)
            .await
            .map_err(|_| SubmissionFailure::SubmitFailed)?;
    }
    let response = wait_for_submission_settlement(
        &mut event_conn,
        request_id,
        account_key,
        target,
        submission_id,
        baseline_generation,
    )
    .await?;
    update_qa_window_title_from_state(&app, state.inner()).await;
    Ok(response)
}

#[tauri::command]
#[expect(
    clippy::too_many_arguments,
    reason = "Tauri command: each parameter is a named IPC argument of the renderer contract"
)]
pub async fn schedule_send(
    account_tab_id: Option<String>,
    account_homeserver: String,
    account_user_id: String,
    account_device_id: String,
    lease_id: String,
    renderer_generation: String,
    target: koushi_state::ComposerTarget,
    document: koushi_state::ComposerDocument,
    send_at_ms: u64,
    draft_revision: koushi_state::ComposerDraftRevision,
    app: AppHandle,
    state: State<'_, CoreRuntimeState>,
) -> Result<ComposerDraftAcceptanceResponse, String> {
    let (generation, lease) = parse_composer_wire_tokens(&renderer_generation, &lease_id)?;
    let mut event_conn = account_connection(state.inner(), account_tab_id.as_deref()).await?;
    let expected_account = koushi_protocol::SessionKeyId {
        homeserver: account_homeserver,
        user_id: account_user_id,
        device_id: account_device_id,
    };
    let expected_revision =
        next_composer_draft_acceptance_revision(&event_conn.snapshot(), &target, draft_revision)?;
    let account_key = account_key_from_app_state(&event_conn.snapshot());
    let baseline_generation = event_conn.state_generation();
    let _terminal_permit = acquire_terminal_composer_permit(
        &event_conn,
        generation,
        lease,
        &expected_account,
        &target,
    )?;
    let request_id = event_conn.next_request_id();
    let Some(command) = build_schedule_send_command(
        request_id,
        expected_account,
        target.clone(),
        document,
        send_at_ms,
        draft_revision,
    ) else {
        return Err("scheduled send body must not be blank".to_owned());
    };
    event_conn
        .command_with_composer_lease(generation, lease, command)
        .await
        .map_err(|error| format!("command submit failed: {error}"))?;
    let (accepted_revision, settled_snapshot) = wait_for_composer_draft_acceptance(
        &mut event_conn,
        request_id,
        account_key,
        target,
        expected_revision,
        baseline_generation,
    )
    .await?;
    update_qa_window_title_from_state(&app, state.inner()).await;
    Ok(ComposerDraftAcceptanceResponse {
        accepted_revision,
        settlement: command_settlement(settled_snapshot),
    })
}

#[tauri::command]
pub async fn stage_upload_bytes(
    account_tab_id: Option<String>,
    target: koushi_state::ComposerTarget,
    items: Vec<StageUploadBytesInputItem>,
    composer_document: Option<koushi_state::ComposerDocument>,
    app: AppHandle,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandSettlement, String> {
    let items = items
        .into_iter()
        .map(
            |item| koushi_core::media_preparation::StageUploadBytesInput {
                staged_id: item.staged_id,
                position: item.position,
                filename: item.filename,
                mime_type: item.mime_type,
                bytes: item.bytes,
            },
        )
        .collect();
    let settled = account_connection(state.inner(), account_tab_id.as_deref())
        .await?
        .stage_upload_bytes(target, items, composer_document)
        .await
        .map_err(|error| error.to_string())?;
    update_qa_window_title_from_state(&app, state.inner()).await;
    Ok(command_settlement(settled))
}

#[tauri::command]
pub async fn select_staged_upload_output(
    account_tab_id: Option<String>,
    target: koushi_state::ComposerTarget,
    staged_id: String,
    selection: koushi_state::StagedUploadOutputSelection,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandSettlement, String> {
    let settled = account_connection(state.inner(), account_tab_id.as_deref())
        .await?
        .select_staged_upload_output(target, staged_id, selection)
        .await
        .map_err(|error| error.to_string())?;
    Ok(command_settlement(settled))
}

#[tauri::command]
pub async fn retry_staged_upload_preparation(
    account_tab_id: Option<String>,
    target: koushi_state::ComposerTarget,
    staged_id: String,
    app: AppHandle,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandSettlement, String> {
    let settled = account_connection(state.inner(), account_tab_id.as_deref())
        .await?
        .retry_staged_upload_preparation(target, staged_id)
        .await
        .map_err(|error| error.to_string())?;
    update_qa_window_title_from_state(&app, state.inner()).await;
    Ok(command_settlement(settled))
}

#[tauri::command]
pub async fn use_original_staged_upload(
    account_tab_id: Option<String>,
    target: koushi_state::ComposerTarget,
    staged_id: String,
    app: AppHandle,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandSettlement, String> {
    let settled = account_connection(state.inner(), account_tab_id.as_deref())
        .await?
        .use_original_staged_upload(target, staged_id)
        .await
        .map_err(|error| error.to_string())?;
    update_qa_window_title_from_state(&app, state.inner()).await;
    Ok(command_settlement(settled))
}

#[tauri::command]
pub async fn prepared_upload_preview(
    account_tab_id: Option<String>,
    target: koushi_state::ComposerTarget,
    staged_id: String,
    variant_id: String,
    state: State<'_, CoreRuntimeState>,
) -> Result<Vec<u8>, String> {
    account_connection(state.inner(), account_tab_id.as_deref())
        .await?
        .prepared_upload_preview(target, staged_id, variant_id)
        .await
        .map_err(|error| error.to_string())
}

/// Result of a prepared-upload send: `consumed_draft` reports whether Core moved the
/// composer draft into the message caption (#1204).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PreparedUploadSendResponse {
    #[serde(flatten)]
    pub settlement: FrontendCommandSettlement,
    pub consumed_draft: bool,
}

#[tauri::command]
#[expect(
    clippy::too_many_arguments,
    reason = "Tauri command: each parameter is a named IPC argument of the renderer contract"
)]
pub async fn send_prepared_uploads(
    account_tab_id: Option<String>,
    account_homeserver: String,
    account_user_id: String,
    account_device_id: String,
    lease_id: String,
    renderer_generation: String,
    target: koushi_state::ComposerTarget,
    draft_revision: koushi_state::ComposerDraftRevision,
    draft_document: Option<koushi_state::ComposerDocument>,
    app: AppHandle,
    state: State<'_, CoreRuntimeState>,
) -> Result<PreparedUploadSendResponse, String> {
    let expected_account = koushi_protocol::SessionKeyId {
        homeserver: account_homeserver,
        user_id: account_user_id,
        device_id: account_device_id,
    };
    let (generation, lease) = parse_composer_wire_tokens(&renderer_generation, &lease_id)?;
    let settled = account_connection(state.inner(), account_tab_id.as_deref())
        .await?
        .send_prepared_uploads(
            expected_account,
            generation,
            lease,
            target,
            draft_revision,
            draft_document,
        )
        .await
        .map_err(|error| error.to_string())?;
    update_qa_window_title_from_state(&app, state.inner()).await;
    // #1130/#1204: Core decides whether this send consumed the draft (a single
    // attachment whose caption is the submitted text) and reports it, so the renderer
    // clears through its established overlay path without re-deciding the policy.
    Ok(PreparedUploadSendResponse {
        settlement: command_settlement(settled.generation),
        consumed_draft: settled.consumed_draft,
    })
}

#[tauri::command]
pub async fn update_staged_upload_caption(
    account_tab_id: Option<String>,
    target: koushi_state::ComposerTarget,
    staged_id: String,
    document: Option<ComposerDocument>,
    app: AppHandle,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandSettlement, String> {
    let settled = account_connection(state.inner(), account_tab_id.as_deref())
        .await?
        .update_staged_upload_caption(target, staged_id, document)
        .await
        .map_err(|error| error.to_string())?;
    update_qa_window_title_from_state(&app, state.inner()).await;
    Ok(command_settlement(settled))
}

#[tauri::command]
pub async fn update_staged_upload_compression(
    account_tab_id: Option<String>,
    target: koushi_state::ComposerTarget,
    staged_id: String,
    compression_choice: StagedUploadCompressionChoice,
    app: AppHandle,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandSettlement, String> {
    let settled = account_connection(state.inner(), account_tab_id.as_deref())
        .await?
        .update_staged_upload_compression(target, staged_id, compression_choice)
        .await
        .map_err(|error| error.to_string())?;
    update_qa_window_title_from_state(&app, state.inner()).await;
    Ok(command_settlement(settled))
}

#[tauri::command]
pub async fn clear_upload_staging(
    account_tab_id: Option<String>,
    target: koushi_state::ComposerTarget,
    app: AppHandle,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandSettlement, String> {
    let settled = account_connection(state.inner(), account_tab_id.as_deref())
        .await?
        .clear_upload_staging(target)
        .await
        .map_err(|error| error.to_string())?;
    update_qa_window_title_from_state(&app, state.inner()).await;
    Ok(command_settlement(settled))
}

#[tauri::command]
pub async fn cancel_scheduled_send(
    account_tab_id: Option<String>,
    scheduled_id: String,
    app: AppHandle,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandAdmission, String> {
    let request_id = next_request_id_for(state.inner(), account_tab_id.as_deref()).await?;
    let Some(command) = build_cancel_scheduled_send_command(request_id, scheduled_id) else {
        return Err("scheduled send id must not be blank".to_owned());
    };
    let admission = submit_core_command_with_admission(state.inner(), command).await?;
    update_qa_window_title_from_state(&app, state.inner()).await;
    Ok(admission.with_request_id(request_id))
}

#[tauri::command]
pub async fn reschedule_scheduled_send(
    account_tab_id: Option<String>,
    scheduled_id: String,
    document: koushi_state::ComposerDocument,
    send_at_ms: u64,
    app: AppHandle,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandAdmission, String> {
    let request_id = next_request_id_for(state.inner(), account_tab_id.as_deref()).await?;
    let Some(command) =
        build_reschedule_scheduled_send_command(request_id, scheduled_id, document, send_at_ms)
    else {
        return Err("scheduled send id and body must not be blank".to_owned());
    };
    let admission = submit_core_command_with_admission(state.inner(), command).await?;
    update_qa_window_title_from_state(&app, state.inner()).await;
    Ok(admission.with_request_id(request_id))
}

#[tauri::command]
pub async fn retry_send(
    account_tab_id: Option<String>,
    room_id: String,
    transaction_id: String,
    app: AppHandle,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandAdmission, String> {
    let account_key = account_key_from_snapshot(state.inner(), account_tab_id.as_deref()).await?;
    let request_id = next_request_id_for(state.inner(), account_tab_id.as_deref()).await?;
    let Some(command) = build_retry_send_command(request_id, account_key, room_id, transaction_id)
    else {
        return Err("send transaction id must not be blank".to_owned());
    };
    let admission = submit_core_command_with_admission(state.inner(), command).await?;
    update_qa_window_title_from_state(&app, state.inner()).await;
    Ok(admission)
}

#[tauri::command]
pub async fn cancel_send(
    account_tab_id: Option<String>,
    room_id: String,
    transaction_id: String,
    app: AppHandle,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandAdmission, String> {
    let account_key = account_key_from_snapshot(state.inner(), account_tab_id.as_deref()).await?;
    let request_id = next_request_id_for(state.inner(), account_tab_id.as_deref()).await?;
    let Some(command) = build_cancel_send_command(request_id, account_key, room_id, transaction_id)
    else {
        return Err("send transaction id must not be blank".to_owned());
    };
    let admission = submit_core_command_with_admission(state.inner(), command).await?;
    update_qa_window_title_from_state(&app, state.inner()).await;
    Ok(admission)
}

#[tauri::command]
pub async fn download_media(
    account_tab_id: Option<String>,
    room_id: String,
    event_id: String,
    timeline_key: Option<TimelineKey>,
    app: AppHandle,
    state: State<'_, CoreRuntimeState>,
) -> Result<(), String> {
    if event_id.trim().is_empty() {
        return Err("media event id must not be blank".to_owned());
    }

    let account_key = account_key_from_snapshot(state.inner(), account_tab_id.as_deref()).await?;
    let request_id = next_request_id_for(state.inner(), account_tab_id.as_deref()).await?;
    let Some(command) =
        build_download_media_command(request_id, account_key, room_id, event_id, timeline_key)
    else {
        return Err("media event id must not be blank".to_owned());
    };
    submit_core_command(state.inner(), command).await?;
    update_qa_window_title_from_state(&app, state.inner()).await;
    Ok(())
}

#[tauri::command]
pub async fn request_reply_quote_thumbnail(
    account_tab_id: Option<String>,
    room_id: String,
    quoted_event_id: String,
    timeline_key: Option<TimelineKey>,
    app: AppHandle,
    state: State<'_, CoreRuntimeState>,
) -> Result<(), String> {
    if quoted_event_id.trim().is_empty() {
        return Err("quoted event id must not be blank".to_owned());
    }

    let account_key = account_key_from_snapshot(state.inner(), account_tab_id.as_deref()).await?;
    let request_id = next_request_id_for(state.inner(), account_tab_id.as_deref()).await?;
    let Some(command) = build_request_reply_quote_thumbnail_command(
        request_id,
        account_key,
        room_id,
        quoted_event_id,
        timeline_key,
    ) else {
        return Err("quoted event id must not be blank".to_owned());
    };
    submit_core_command(state.inner(), command).await?;
    update_qa_window_title_from_state(&app, state.inner()).await;
    Ok(())
}

#[tauri::command]
pub async fn paginate_media_gallery(
    account_tab_id: Option<String>,
    room_id: String,
    app: AppHandle,
    state: State<'_, CoreRuntimeState>,
) -> Result<(), String> {
    let account_key = account_key_from_snapshot(state.inner(), account_tab_id.as_deref()).await?;
    let request_id = next_request_id_for(state.inner(), account_tab_id.as_deref()).await?;
    let Some(command) = build_paginate_media_gallery_command(request_id, account_key, room_id)
    else {
        return Err("room id must not be blank".to_owned());
    };
    submit_core_command(state.inner(), command).await?;
    update_qa_window_title_from_state(&app, state.inner()).await;
    Ok(())
}

#[tauri::command]
pub async fn save_downloaded_media(
    account_tab_id: Option<String>,
    source_ref: String,
    destination_path: String,
    state: State<'_, CoreRuntimeState>,
) -> Result<(), String> {
    let tab_id = account_tab_id
        .map(koushi_core::account_runtime_manager::AccountTabId::from_string)
        .unwrap_or_else(|| state.runtime.selected_tab_id());
    let cache_root = state
        .runtime
        .media_cache_dir_for_tab(&tab_id)
        .ok_or_else(|| "media cache is unavailable".to_owned())?;
    // React only names the opaque ref; the adapter resolves it inside the
    // account's managed cache (#1619).
    let source_path = crate::media_download::cache_path_for_tab(&cache_root, &source_ref)
        .ok_or_else(|| "media download reference is unavailable".to_owned())?;
    let filesystem = crate::media_save::NativeMediaSaveFilesystem;
    koushi_core::save_downloaded_media(
        &filesystem,
        &cache_root,
        &source_path,
        std::path::Path::new(destination_path.trim()),
    )
    .map_err(|error| error.to_string())
}

/// #2509: hold a managed download for a consumer that reads it after an
/// interaction the timeline cannot see — `Save` opens its destination dialog
/// before it copies the file, and the row may leave the window (releasing the
/// timeline's own pin) while the dialog is open. Returns a lease id, or `None`
/// when the ref does not resolve to a cached file; the renderer releases it
/// with `release_downloaded_media` when the save is done. Core bounds leases by
/// age and count, so a release that never arrives cannot pin the cache.
#[tauri::command]
pub async fn hold_downloaded_media(
    account_tab_id: Option<String>,
    source_ref: String,
    state: State<'_, CoreRuntimeState>,
) -> Result<Option<u64>, String> {
    let tab_id = account_tab_id
        .map(koushi_core::account_runtime_manager::AccountTabId::from_string)
        .unwrap_or_else(|| state.runtime.selected_tab_id());
    let runtime = state.runtime.clone();
    // #2605: Core binds the lease to the tab's current session epoch, so a
    // logout, disconnect or account switch releases it.
    tauri::async_runtime::spawn_blocking(move || {
        runtime
            .hold_downloaded_media(&tab_id, &source_ref)
            .map_err(|_| "lease_capacity".to_owned())
    })
    .await
    .map_err(|error| format!("media hold failed: {error}"))?
}

/// #2605: renew a live external reader's lease before its 30-minute inactivity
/// expiry (10-minute heartbeat). `false` when the lease is unknown, expired,
/// released, or belongs to an earlier session of the tab; the renderer then
/// holds the file again or reports it unavailable.
#[tauri::command]
pub async fn renew_downloaded_media_lease(
    account_tab_id: Option<String>,
    lease_id: u64,
    state: State<'_, CoreRuntimeState>,
) -> Result<bool, String> {
    let tab_id = account_tab_id
        .map(koushi_core::account_runtime_manager::AccountTabId::from_string)
        .unwrap_or_else(|| state.runtime.selected_tab_id());
    Ok(state
        .runtime
        .renew_downloaded_media_lease(&tab_id, lease_id)
        .is_ok())
}

/// #2509: release a lease from `hold_downloaded_media`. An unknown, expired or
/// another session's id is a no-op.
#[tauri::command]
pub async fn release_downloaded_media(
    account_tab_id: Option<String>,
    lease_id: u64,
    state: State<'_, CoreRuntimeState>,
) -> Result<(), String> {
    let tab_id = account_tab_id
        .map(koushi_core::account_runtime_manager::AccountTabId::from_string)
        .unwrap_or_else(|| state.runtime.selected_tab_id());
    state.runtime.release_downloaded_media(&tab_id, lease_id);
    Ok(())
}

/// #2096: the bounded text of a downloaded attachment, for an inline preview.
///
/// React names the opaque download ref; the adapter resolves it inside the
/// account's managed cache. Nothing here writes to the user's Downloads folder,
/// and the file is never sent anywhere: it is read in process and returned as a
/// string capped by `media_download::MAX_TEXT_PREVIEW_BYTES`.
#[tauri::command]
pub async fn read_downloaded_media_text(
    account_tab_id: Option<String>,
    source_ref: String,
    state: State<'_, CoreRuntimeState>,
) -> Result<String, String> {
    let tab_id = account_tab_id
        .map(koushi_core::account_runtime_manager::AccountTabId::from_string)
        .unwrap_or_else(|| state.runtime.selected_tab_id());
    let cache_root = state
        .runtime
        .media_cache_dir_for_tab(&tab_id)
        .ok_or_else(|| "media cache is unavailable".to_owned())?;
    // The read is file IO on a local cache; keep it off the async worker.
    tauri::async_runtime::spawn_blocking(move || {
        crate::media_download::read_managed_text(
            &[cache_root],
            &source_ref,
            crate::media_download::MAX_TEXT_PREVIEW_BYTES,
        )
        .map_err(|error| error.message().to_owned())
    })
    .await
    .map_err(|error| format!("media text read failed: {error}"))?
}

/// #2097: a downloaded `.md` attachment rendered for the document view.
///
/// Same ref, cache confinement and 256 KB cap as `read_downloaded_media_text`;
/// the answer is the sanitized formatted DTO a message body carries, so React
/// draws it with the message renderer and never parses Markdown itself.
#[tauri::command]
pub async fn read_downloaded_media_markdown(
    account_tab_id: Option<String>,
    source_ref: String,
    state: State<'_, CoreRuntimeState>,
) -> Result<koushi_core::timeline::RenderedMarkdownDocument, String> {
    let tab_id = account_tab_id
        .map(koushi_core::account_runtime_manager::AccountTabId::from_string)
        .unwrap_or_else(|| state.runtime.selected_tab_id());
    let cache_root = state
        .runtime
        .media_cache_dir_for_tab(&tab_id)
        .ok_or_else(|| "media cache is unavailable".to_owned())?;
    tauri::async_runtime::spawn_blocking(move || {
        crate::media_download::read_managed_markdown(
            &[cache_root],
            &source_ref,
            crate::media_download::MAX_TEXT_PREVIEW_BYTES,
        )
        .map_err(|error| error.message().to_owned())
    })
    .await
    .map_err(|error| format!("media markdown read failed: {error}"))?
}

/// #2097: line-level diff between two downloaded `.md` attachment versions.
///
/// Both refs are resolved inside the active account's managed media cache and
/// bounded by `MAX_TEXT_PREVIEW_BYTES`; the diff itself is computed in Core.
#[tauri::command]
pub async fn read_downloaded_media_markdown_diff(
    account_tab_id: Option<String>,
    previous_source_ref: String,
    current_source_ref: String,
    state: State<'_, CoreRuntimeState>,
) -> Result<koushi_core::timeline::MarkdownDocumentDiff, String> {
    let tab_id = account_tab_id
        .map(koushi_core::account_runtime_manager::AccountTabId::from_string)
        .unwrap_or_else(|| state.runtime.selected_tab_id());
    let cache_root = state
        .runtime
        .media_cache_dir_for_tab(&tab_id)
        .ok_or_else(|| "media cache is unavailable".to_owned())?;
    tauri::async_runtime::spawn_blocking(move || {
        crate::media_download::read_managed_markdown_diff(
            &[cache_root],
            &previous_source_ref,
            &current_source_ref,
            crate::media_download::MAX_TEXT_PREVIEW_BYTES,
        )
        .map_err(|error| error.message().to_owned())
    })
    .await
    .map_err(|error| format!("media markdown diff failed: {error}"))?
}

/// #2096 stage 2: the bytes of a downloaded PDF, for the in-app viewer.
///
/// Same transport and account-tab routing as [`read_downloaded_media_text`]; no
/// path crosses the boundary. A file above `MAX_PDF_PREVIEW_BYTES` is refused,
/// never truncated. The bytes travel as a raw IPC response, not JSON numbers.
#[tauri::command]
pub async fn read_downloaded_media_pdf(
    account_tab_id: Option<String>,
    source_ref: String,
    state: State<'_, CoreRuntimeState>,
) -> Result<tauri::ipc::Response, String> {
    let tab_id = account_tab_id
        .map(koushi_core::account_runtime_manager::AccountTabId::from_string)
        .unwrap_or_else(|| state.runtime.selected_tab_id());
    let cache_root = state
        .runtime
        .media_cache_dir_for_tab(&tab_id)
        .ok_or_else(|| "media cache is unavailable".to_owned())?;
    let bytes = tauri::async_runtime::spawn_blocking(move || {
        crate::media_download::read_managed_pdf(
            &[cache_root],
            &source_ref,
            crate::media_download::MAX_PDF_PREVIEW_BYTES,
        )
        .map_err(|error| error.message().to_owned())
    })
    .await
    .map_err(|error| format!("media pdf read failed: {error}"))??;
    Ok(tauri::ipc::Response::new(bytes))
}

/// #2315: the bytes of a downloaded audio/video file for the inline player.
///
/// Linux WebKitGTK cannot play `koushi-media://` in a media element, so the
/// renderer builds a `blob:` URL from these bytes. Refused above
/// `MAX_INLINE_PLAYER_BYTES` with the stable `media-player:too-large` error;
/// an unknown ref is `media-player:not-found`.
#[tauri::command]
pub async fn read_downloaded_media_bytes(
    account_tab_id: Option<String>,
    source_ref: String,
    state: State<'_, CoreRuntimeState>,
) -> Result<tauri::ipc::Response, String> {
    let tab_id = account_tab_id
        .map(koushi_core::account_runtime_manager::AccountTabId::from_string)
        .unwrap_or_else(|| state.runtime.selected_tab_id());
    let cache_root = state
        .runtime
        .media_cache_dir_for_tab(&tab_id)
        .ok_or_else(|| "media cache is unavailable".to_owned())?;
    let bytes = tauri::async_runtime::spawn_blocking(move || {
        crate::media_download::read_managed_media(
            &[cache_root],
            &source_ref,
            crate::media_download::MAX_INLINE_PLAYER_BYTES,
        )
        .map_err(|error| error.message().to_owned())
    })
    .await
    .map_err(|error| format!("media bytes read failed: {error}"))??;
    Ok(tauri::ipc::Response::new(bytes))
}

#[tauri::command]
pub async fn default_media_save_path(
    filename: String,
    media_kind: String,
    timestamp_ms: Option<i64>,
    utc_offset_minutes: i32,
    local_name_prefix: String,
    app: AppHandle,
) -> Result<String, String> {
    let downloads_dir = app.path().download_dir().ok();
    // #1135: the renderer resolves the catalog-owned prefix and the event's local
    // offset; the naming decision itself stays in Core.
    let facts = koushi_core::MediaSaveNameFacts {
        local_name_prefix: &local_name_prefix,
        kind: if media_kind == "image" {
            koushi_core::MediaSaveKind::Image
        } else {
            koushi_core::MediaSaveKind::File
        },
        timestamp_ms: timestamp_ms.and_then(|value| u64::try_from(value).ok()),
        utc_offset_minutes,
    };
    let filename = koushi_core::default_media_save_filename(&filename, facts);
    Ok(
        koushi_core::default_media_save_path(&filename, downloads_dir.as_deref())
            .to_string_lossy()
            .into_owned(),
    )
}

#[tauri::command]
pub async fn load_message_source(
    account_tab_id: Option<String>,
    room_id: String,
    event_id: String,
    app: AppHandle,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandAdmission, String> {
    let account_key = account_key_from_snapshot(state.inner(), account_tab_id.as_deref()).await?;
    let request_id = next_request_id_for(state.inner(), account_tab_id.as_deref()).await?;
    let admission = submit_required_admission(
        state.inner(),
        build_load_message_source_command(request_id, account_key, room_id, event_id),
        "message event id must not be blank",
    )
    .await?;
    update_qa_window_title_from_state(&app, state.inner()).await;
    Ok(admission)
}

#[tauri::command]
pub async fn request_room_key(
    account_tab_id: Option<String>,
    room_id: String,
    event_id: String,
    origin: Option<koushi_protocol::KeyRequestOrigin>,
    timeline_key: Option<TimelineKey>,
    app: AppHandle,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandAdmission, String> {
    let account_key = account_key_from_snapshot(state.inner(), account_tab_id.as_deref()).await?;
    let request_id = next_request_id_for(state.inner(), account_tab_id.as_deref()).await?;
    // Only absent origin defaults to User; unknown wire values are rejected by
    // the typed deserializer instead of being silently coerced.
    let origin = origin.unwrap_or(koushi_protocol::KeyRequestOrigin::User);
    let admission = submit_required_admission(
        state.inner(),
        build_request_room_key_command(
            request_id,
            account_key,
            room_id,
            event_id,
            origin,
            timeline_key,
        ),
        "room key event id must not be blank",
    )
    .await?;
    update_qa_window_title_from_state(&app, state.inner()).await;
    Ok(admission)
}

/// Trigger the bounded local late-decryption retry for the given room's
/// visible timeline (issue #476). Requests no new keys and redistributes
/// nothing.
#[tauri::command]
pub async fn request_late_decryption(
    account_tab_id: Option<String>,
    room_id: String,
    timeline_key: Option<TimelineKey>,
    app: AppHandle,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandAdmission, String> {
    let account_key = account_key_from_snapshot(state.inner(), account_tab_id.as_deref()).await?;
    let request_id = next_request_id_for(state.inner(), account_tab_id.as_deref()).await?;
    let admission = submit_required_admission(
        state.inner(),
        build_request_late_decryption_command(request_id, account_key, room_id, timeline_key),
        "room id must not be blank",
    )
    .await?;
    update_qa_window_title_from_state(&app, state.inner()).await;
    Ok(admission)
}

#[tauri::command]
pub async fn load_link_previews(
    account_tab_id: Option<String>,
    room_id: String,
    event_id: String,
    app: AppHandle,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandAdmission, String> {
    let account_key = account_key_from_snapshot(state.inner(), account_tab_id.as_deref()).await?;
    let request_id = next_request_id_for(state.inner(), account_tab_id.as_deref()).await?;
    trace_tauri_timeline_command("submit", "load_link_previews", request_id);
    let admission = submit_required_admission(
        state.inner(),
        build_load_link_previews_command(request_id, account_key, room_id, event_id),
        "link preview event id must not be blank",
    )
    .await?;
    update_qa_window_title_from_state(&app, state.inner()).await;
    Ok(admission)
}

#[tauri::command]
pub async fn hide_link_preview(
    account_tab_id: Option<String>,
    room_id: String,
    event_id: String,
    app: AppHandle,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandAdmission, String> {
    let account_key = account_key_from_snapshot(state.inner(), account_tab_id.as_deref()).await?;
    let request_id = next_request_id_for(state.inner(), account_tab_id.as_deref()).await?;
    let admission = submit_required_admission(
        state.inner(),
        build_hide_link_preview_command(request_id, account_key, room_id, event_id),
        "link preview event id must not be blank",
    )
    .await?;
    update_qa_window_title_from_state(&app, state.inner()).await;
    Ok(admission)
}

#[tauri::command]
pub async fn forward_message(
    account_tab_id: Option<String>,
    room_id: String,
    source_event_id: String,
    destination_room_id: String,
    app: AppHandle,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandAdmission, String> {
    let transaction_id = super::next_transaction_id("desktop-forward");
    let account_key = account_key_from_snapshot(state.inner(), account_tab_id.as_deref()).await?;
    let request_id = next_request_id_for(state.inner(), account_tab_id.as_deref()).await?;
    let admission = submit_required_admission(
        state.inner(),
        build_forward_message_command(
            request_id,
            account_key,
            room_id,
            source_event_id,
            destination_room_id,
            transaction_id,
        ),
        "forward source and destination must not be blank",
    )
    .await?;
    update_qa_window_title_from_state(&app, state.inner()).await;
    Ok(admission)
}

#[tauri::command]
pub async fn edit_message(
    account_tab_id: Option<String>,
    room_id: String,
    event_id: String,
    document: koushi_state::ComposerDocument,
    app: AppHandle,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandAdmission, String> {
    if document.plain_body().trim().is_empty() {
        return Err("message body must not be blank".to_owned());
    }
    let account_key = account_key_from_snapshot(state.inner(), account_tab_id.as_deref()).await?;
    let request_id = next_request_id_for(state.inner(), account_tab_id.as_deref()).await?;
    let admission = submit_required_admission(
        state.inner(),
        build_edit_message_command(request_id, account_key, room_id, event_id, document),
        "message target must not be blank",
    )
    .await?;
    update_qa_window_title_from_state(&app, state.inner()).await;
    Ok(admission)
}

#[tauri::command]
pub async fn redact_message(
    account_tab_id: Option<String>,
    room_id: String,
    event_id: String,
    app: AppHandle,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandAdmission, String> {
    let account_key = account_key_from_snapshot(state.inner(), account_tab_id.as_deref()).await?;
    let request_id = next_request_id_for(state.inner(), account_tab_id.as_deref()).await?;
    let admission = submit_core_command_with_admission(
        state.inner(),
        build_redact_message_command(request_id, account_key, room_id, event_id),
    )
    .await?;
    update_qa_window_title_from_state(&app, state.inner()).await;
    Ok(admission)
}

pub(super) fn build_send_sticker_command(
    request_id: koushi_protocol::RequestId,
    account_key: AccountKey,
    room_id: String,
    thread_root_event_id: Option<String>,
    body: String,
    url: String,
    info: Option<koushi_state::ImagePackImageInfo>,
) -> Option<CoreCommand> {
    if body.trim().is_empty() || url.trim().is_empty() {
        return None;
    }
    let key = match thread_root_event_id {
        Some(root_event_id) => TimelineKey {
            account_key,
            kind: TimelineKind::Thread {
                room_id,
                root_event_id,
            },
        },
        None => build_timeline_key(account_key, room_id),
    };
    Some(CoreCommand::Timeline(TimelineCommand::SendSticker {
        request_id,
        key,
        body,
        url,
        info,
    }))
}

/// #52: send a Matrix `m.sticker` event to a room or thread timeline.
#[tauri::command]
#[expect(
    clippy::too_many_arguments,
    reason = "Tauri command: each parameter is a named IPC argument of the renderer contract"
)]
pub async fn send_sticker(
    account_tab_id: Option<String>,
    room_id: String,
    thread_root_event_id: Option<String>,
    body: String,
    url: String,
    info: Option<koushi_state::ImagePackImageInfo>,
    app: AppHandle,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandAdmission, String> {
    let account_key = account_key_from_snapshot(state.inner(), account_tab_id.as_deref()).await?;
    let request_id = next_request_id_for(state.inner(), account_tab_id.as_deref()).await?;
    let trace_started = std::time::Instant::now();
    trace_tauri_timeline_command("submit", "send_sticker", request_id);
    let admission = submit_required_admission(
        state.inner(),
        build_send_sticker_command(
            request_id,
            account_key,
            room_id,
            thread_root_event_id,
            body,
            url,
            info,
        ),
        "sticker body and url must not be blank",
    )
    .await?;
    update_qa_window_title_from_state(&app, state.inner()).await;
    trace_tauri_timeline_command_elapsed(
        "done",
        "send_sticker",
        request_id,
        trace_started.elapsed().as_millis(),
    );
    Ok(admission)
}

#[tauri::command]
pub async fn send_reaction(
    account_tab_id: Option<String>,
    room_id: String,
    event_id: String,
    reaction_key: String,
    app: AppHandle,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandAdmission, String> {
    if reaction_key.trim().is_empty() || event_id.trim().is_empty() {
        return Err("reaction key and event id must not be blank".to_owned());
    }

    let account_key = account_key_from_snapshot(state.inner(), account_tab_id.as_deref()).await?;
    let request_id = next_request_id_for(state.inner(), account_tab_id.as_deref()).await?;
    let trace_started = std::time::Instant::now();
    trace_tauri_timeline_command("submit", "send_reaction", request_id);
    let admission = submit_required_admission(
        state.inner(),
        build_send_reaction_command(request_id, account_key, room_id, event_id, reaction_key),
        "reaction target must not be blank",
    )
    .await?;
    update_qa_window_title_from_state(&app, state.inner()).await;
    trace_tauri_timeline_command_elapsed(
        "done",
        "send_reaction",
        request_id,
        trace_started.elapsed().as_millis(),
    );
    Ok(admission)
}

#[tauri::command]
pub async fn redact_reaction(
    account_tab_id: Option<String>,
    room_id: String,
    event_id: String,
    reaction_key: String,
    reaction_event_id: String,
    app: AppHandle,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandAdmission, String> {
    if reaction_key.trim().is_empty()
        || event_id.trim().is_empty()
        || reaction_event_id.trim().is_empty()
    {
        return Err("reaction target must not be blank".to_owned());
    }

    let account_key = account_key_from_snapshot(state.inner(), account_tab_id.as_deref()).await?;
    let request_id = next_request_id_for(state.inner(), account_tab_id.as_deref()).await?;
    let trace_started = std::time::Instant::now();
    trace_tauri_timeline_command("submit", "redact_reaction", request_id);
    let admission = submit_required_admission(
        state.inner(),
        build_redact_reaction_command(
            request_id,
            account_key,
            room_id,
            event_id,
            reaction_key,
            reaction_event_id,
        ),
        "reaction target must not be blank",
    )
    .await?;
    update_qa_window_title_from_state(&app, state.inner()).await;
    trace_tauri_timeline_command_elapsed(
        "done",
        "redact_reaction",
        request_id,
        trace_started.elapsed().as_millis(),
    );
    Ok(admission)
}

#[tauri::command]
#[expect(
    clippy::too_many_arguments,
    reason = "Tauri command: each parameter is a named IPC argument of the renderer contract"
)]
pub async fn start_poll(
    account_tab_id: Option<String>,
    room_id: String,
    question: String,
    options: Vec<String>,
    kind: koushi_state::PollKind,
    max_selections: Option<u8>,
    app: AppHandle,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandAdmission, String> {
    let account_key = account_key_from_snapshot(state.inner(), account_tab_id.as_deref()).await?;
    let request_id = next_request_id_for(state.inner(), account_tab_id.as_deref()).await?;
    let trace_started = std::time::Instant::now();
    trace_tauri_timeline_command("submit", "start_poll", request_id);
    let admission = submit_required_admission(
        state.inner(),
        build_start_poll_command(
            request_id,
            account_key,
            room_id,
            question,
            options,
            kind,
            max_selections.unwrap_or(1),
        ),
        "poll question and at least two options are required",
    )
    .await?;
    update_qa_window_title_from_state(&app, state.inner()).await;
    trace_tauri_timeline_command_elapsed(
        "done",
        "start_poll",
        request_id,
        trace_started.elapsed().as_millis(),
    );
    Ok(admission)
}

#[tauri::command]
pub async fn cast_poll_vote(
    account_tab_id: Option<String>,
    room_id: String,
    poll_event_id: String,
    option_id: String,
    app: AppHandle,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandAdmission, String> {
    let account_key = account_key_from_snapshot(state.inner(), account_tab_id.as_deref()).await?;
    let request_id = next_request_id_for(state.inner(), account_tab_id.as_deref()).await?;
    let trace_started = std::time::Instant::now();
    trace_tauri_timeline_command("submit", "cast_poll_vote", request_id);
    let admission = submit_required_admission(
        state.inner(),
        build_cast_poll_vote_command(request_id, account_key, room_id, poll_event_id, option_id),
        "poll target and vote option must not be blank",
    )
    .await?;
    update_qa_window_title_from_state(&app, state.inner()).await;
    trace_tauri_timeline_command_elapsed(
        "done",
        "cast_poll_vote",
        request_id,
        trace_started.elapsed().as_millis(),
    );
    Ok(admission)
}

#[tauri::command]
pub async fn end_poll(
    account_tab_id: Option<String>,
    room_id: String,
    poll_event_id: String,
    app: AppHandle,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandAdmission, String> {
    let account_key = account_key_from_snapshot(state.inner(), account_tab_id.as_deref()).await?;
    let request_id = next_request_id_for(state.inner(), account_tab_id.as_deref()).await?;
    let trace_started = std::time::Instant::now();
    trace_tauri_timeline_command("submit", "end_poll", request_id);
    let admission = submit_required_admission(
        state.inner(),
        build_end_poll_command(request_id, account_key, room_id, poll_event_id),
        "poll target must not be blank",
    )
    .await?;
    update_qa_window_title_from_state(&app, state.inner()).await;
    trace_tauri_timeline_command_elapsed(
        "done",
        "end_poll",
        request_id,
        trace_started.elapsed().as_millis(),
    );
    Ok(admission)
}

#[tauri::command]
pub async fn set_composer_reply_target(
    account_tab_id: Option<String>,
    room_id: String,
    event_id: String,
    app: AppHandle,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandAdmission, String> {
    let request_id = next_request_id_for(state.inner(), account_tab_id.as_deref()).await?;
    let admission = submit_core_command_with_admission(
        state.inner(),
        CoreCommand::App(AppCommand::SetComposerReplyTarget {
            request_id,
            room_id,
            event_id,
        }),
    )
    .await?;
    update_qa_window_title_from_state(&app, state.inner()).await;
    Ok(admission)
}

#[tauri::command]
pub async fn cancel_composer_reply(
    account_tab_id: Option<String>,
    app: AppHandle,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandAdmission, String> {
    let request_id = next_request_id_for(state.inner(), account_tab_id.as_deref()).await?;
    let admission = submit_core_command_with_admission(
        state.inner(),
        CoreCommand::App(AppCommand::CancelComposerReply { request_id }),
    )
    .await?;
    update_qa_window_title_from_state(&app, state.inner()).await;
    Ok(admission)
}

/// #1644: the user dismissed the assistant marker on a staged draft. Only the
/// marker goes; the text and its revision stay, so this holds no composer
/// lease. The account owner is revalidated in Core like the other draft
/// commands.
#[tauri::command]
pub async fn dismiss_assistant_draft_marker(
    account_tab_id: Option<String>,
    account_homeserver: String,
    account_user_id: String,
    account_device_id: String,
    target: koushi_state::ComposerTarget,
    app: AppHandle,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandAdmission, String> {
    let event_conn = account_connection(state.inner(), account_tab_id.as_deref()).await?;
    let request_id = event_conn.next_request_id();
    let admission = event_conn
        .command_with_admission(build_dismiss_assistant_draft_marker_command(
            request_id,
            koushi_protocol::SessionKeyId {
                homeserver: account_homeserver,
                user_id: account_user_id,
                device_id: account_device_id,
            },
            target,
        ))
        .await
        .map_err(|error| format!("command submit failed: {error}"))?;
    update_qa_window_title_from_state(&app, state.inner()).await;
    Ok(FrontendCommandAdmission::from_core(admission))
}

pub(super) fn build_dismiss_assistant_draft_marker_command(
    request_id: koushi_protocol::RequestId,
    expected_account: koushi_protocol::SessionKeyId,
    target: koushi_state::ComposerTarget,
) -> CoreCommand {
    CoreCommand::App(AppCommand::DismissAssistantDraftMarker {
        request_id,
        expected_account,
        target,
    })
}

#[tauri::command]
pub async fn set_thread_composer_reply_target(
    account_tab_id: Option<String>,
    room_id: String,
    root_event_id: String,
    event_id: String,
    app: AppHandle,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandAdmission, String> {
    let request_id = next_request_id_for(state.inner(), account_tab_id.as_deref()).await?;
    let admission = submit_core_command_with_admission(
        state.inner(),
        CoreCommand::App(AppCommand::SetThreadComposerReplyTarget {
            request_id,
            room_id,
            root_event_id,
            event_id,
        }),
    )
    .await?;
    update_qa_window_title_from_state(&app, state.inner()).await;
    Ok(admission)
}

#[tauri::command]
pub async fn cancel_thread_composer_reply(
    account_tab_id: Option<String>,
    room_id: String,
    root_event_id: String,
    app: AppHandle,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandAdmission, String> {
    let request_id = next_request_id_for(state.inner(), account_tab_id.as_deref()).await?;
    let admission = submit_core_command_with_admission(
        state.inner(),
        CoreCommand::App(AppCommand::CancelThreadComposerReply {
            request_id,
            room_id,
            root_event_id,
        }),
    )
    .await?;
    update_qa_window_title_from_state(&app, state.inner()).await;
    Ok(admission)
}

#[tauri::command]
#[expect(
    clippy::too_many_arguments,
    reason = "Tauri command: each parameter is a named IPC argument of the renderer contract"
)]
pub async fn set_composer_draft(
    account_tab_id: Option<String>,
    account_homeserver: String,
    account_user_id: String,
    account_device_id: String,
    lease_id: String,
    renderer_generation: String,
    room_id: String,
    document: koushi_state::ComposerDocument,
    draft_revision: koushi_state::ComposerDraftRevision,
    app: AppHandle,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandAdmission, String> {
    let (generation, lease) = parse_composer_wire_tokens(&renderer_generation, &lease_id)?;
    let event_conn = account_connection(state.inner(), account_tab_id.as_deref()).await?;
    let expected_account = koushi_protocol::SessionKeyId {
        homeserver: account_homeserver,
        user_id: account_user_id,
        device_id: account_device_id,
    };
    let target = koushi_state::ComposerTarget::Main {
        room_id: room_id.clone(),
    };
    let _terminal_permit = acquire_terminal_composer_permit(
        &event_conn,
        generation,
        lease,
        &expected_account,
        &target,
    )?;
    let request_id = event_conn.next_request_id();
    let admission = event_conn
        .command_with_composer_lease_and_admission(
            generation,
            lease,
            build_set_composer_draft_command(
                request_id,
                expected_account,
                room_id,
                document,
                draft_revision,
            ),
        )
        .await
        .map_err(|error| format!("command submit failed: {error}"))?;
    update_qa_window_title_from_state(&app, state.inner()).await;
    Ok(FrontendCommandAdmission::from_core(admission))
}

#[tauri::command]
#[expect(
    clippy::too_many_arguments,
    reason = "Tauri command: each parameter is a named IPC argument of the renderer contract"
)]
pub async fn set_thread_composer_draft(
    account_tab_id: Option<String>,
    account_homeserver: String,
    account_user_id: String,
    account_device_id: String,
    lease_id: String,
    renderer_generation: String,
    room_id: String,
    root_event_id: String,
    document: koushi_state::ComposerDocument,
    draft_revision: koushi_state::ComposerDraftRevision,
    app: AppHandle,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendCommandAdmission, String> {
    let (generation, lease) = parse_composer_wire_tokens(&renderer_generation, &lease_id)?;
    let event_conn = account_connection(state.inner(), account_tab_id.as_deref()).await?;
    let expected_account = koushi_protocol::SessionKeyId {
        homeserver: account_homeserver,
        user_id: account_user_id,
        device_id: account_device_id,
    };
    let target = koushi_state::ComposerTarget::Thread {
        room_id: room_id.clone(),
        root_event_id: root_event_id.clone(),
    };
    let _terminal_permit = acquire_terminal_composer_permit(
        &event_conn,
        generation,
        lease,
        &expected_account,
        &target,
    )?;
    let request_id = event_conn.next_request_id();
    let admission = event_conn
        .command_with_composer_lease_and_admission(
            generation,
            lease,
            build_set_thread_composer_draft_command(
                request_id,
                expected_account,
                room_id,
                root_event_id,
                document,
                draft_revision,
            ),
        )
        .await
        .map_err(|error| format!("command submit failed: {error}"))?;
    update_qa_window_title_from_state(&app, state.inner()).await;
    Ok(FrontendCommandAdmission::from_core(admission))
}

#[tauri::command]
#[expect(
    clippy::too_many_arguments,
    reason = "Tauri command: each parameter is a named IPC argument of the renderer contract"
)]
pub async fn send_reply(
    account_tab_id: Option<String>,
    account_homeserver: String,
    account_user_id: String,
    account_device_id: String,
    lease_id: String,
    renderer_generation: String,
    submission_id: String,
    room_id: String,
    in_reply_to_event_id: String,
    document: koushi_state::ComposerDocument,
    draft_revision: koushi_state::ComposerDraftRevision,
    app: AppHandle,
    state: State<'_, CoreRuntimeState>,
) -> Result<SubmissionResponse, SubmissionFailure> {
    if document.plain_body().trim().is_empty() {
        return Err(SubmissionFailure::Invalid);
    }

    let transaction_id = super::next_transaction_id("desktop");
    let expected_account = koushi_protocol::SessionKeyId {
        homeserver: account_homeserver,
        user_id: account_user_id,
        device_id: account_device_id,
    };
    let (generation, lease) = parse_composer_wire_tokens(&renderer_generation, &lease_id)
        .map_err(|_| SubmissionFailure::SubmitFailed)?;
    let mut event_conn = account_connection(state.inner(), account_tab_id.as_deref())
        .await
        .map_err(|_| SubmissionFailure::SubmitFailed)?;
    let target = koushi_state::ComposerTarget::Main {
        room_id: room_id.clone(),
    };
    let _terminal_permit = acquire_terminal_composer_permit(
        &event_conn,
        generation,
        lease,
        &expected_account,
        &target,
    )
    .map_err(|_| SubmissionFailure::SubmitFailed)?;
    let baseline_generation = event_conn.state_generation();
    let request_id = event_conn.next_request_id();
    let account_key = account_key_from_app_state(&event_conn.snapshot());
    let submission_id = SubmissionId::new(submission_id);
    if let Some(command) = build_submit_reply_command(
        request_id,
        expected_account,
        submission_id.clone(),
        account_key.clone(),
        room_id,
        transaction_id,
        in_reply_to_event_id,
        document,
        draft_revision,
    ) {
        event_conn
            .command_with_composer_lease(generation, lease, command)
            .await
            .map_err(|_| SubmissionFailure::SubmitFailed)?;
    }
    let response = wait_for_submission_settlement(
        &mut event_conn,
        request_id,
        account_key,
        target,
        submission_id,
        baseline_generation,
    )
    .await?;
    update_qa_window_title_from_state(&app, state.inner()).await;
    Ok(response)
}

#[tauri::command]
#[expect(
    clippy::too_many_arguments,
    reason = "Tauri command: each parameter is a named IPC argument of the renderer contract"
)]
pub async fn send_thread_reply(
    account_tab_id: Option<String>,
    account_homeserver: String,
    account_user_id: String,
    account_device_id: String,
    lease_id: String,
    renderer_generation: String,
    submission_id: String,
    room_id: String,
    root_event_id: String,
    in_reply_to_event_id: Option<String>,
    document: koushi_state::ComposerDocument,
    draft_revision: koushi_state::ComposerDraftRevision,
    app: AppHandle,
    state: State<'_, CoreRuntimeState>,
) -> Result<SubmissionResponse, SubmissionFailure> {
    if document.plain_body().trim().is_empty() {
        return Err(SubmissionFailure::Invalid);
    }

    let transaction_id = super::next_transaction_id("desktop");
    let expected_account = koushi_protocol::SessionKeyId {
        homeserver: account_homeserver,
        user_id: account_user_id,
        device_id: account_device_id,
    };
    let (generation, lease) = parse_composer_wire_tokens(&renderer_generation, &lease_id)
        .map_err(|_| SubmissionFailure::SubmitFailed)?;
    let mut event_conn = account_connection(state.inner(), account_tab_id.as_deref())
        .await
        .map_err(|_| SubmissionFailure::SubmitFailed)?;
    let target = koushi_state::ComposerTarget::Thread {
        room_id: room_id.clone(),
        root_event_id: root_event_id.clone(),
    };
    let _terminal_permit = acquire_terminal_composer_permit(
        &event_conn,
        generation,
        lease,
        &expected_account,
        &target,
    )
    .map_err(|_| SubmissionFailure::SubmitFailed)?;
    let baseline_generation = event_conn.state_generation();
    let request_id = event_conn.next_request_id();
    let account_key = account_key_from_app_state(&event_conn.snapshot());
    let submission_id = SubmissionId::new(submission_id);
    if let Some(command) = build_submit_thread_composer_command(
        request_id,
        expected_account,
        submission_id.clone(),
        account_key.clone(),
        room_id,
        root_event_id,
        transaction_id,
        in_reply_to_event_id,
        document,
        draft_revision,
    ) {
        event_conn
            .command_with_composer_lease(generation, lease, command)
            .await
            .map_err(|_| SubmissionFailure::SubmitFailed)?;
    }
    let response = wait_for_submission_settlement(
        &mut event_conn,
        request_id,
        account_key,
        target,
        submission_id,
        baseline_generation,
    )
    .await?;
    update_qa_window_title_from_state(&app, state.inner()).await;
    Ok(response)
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ComposerDraftAcceptanceResponse {
    pub accepted_revision: ComposerDraftRevision,
    pub settlement: FrontendCommandSettlement,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum SubmissionFailure {
    Invalid,
    SubmitFailed,
    Timeout,
    Disconnected,
    Lagged,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum SubmissionOutcome {
    Accepted,
    Rejected {
        kind: koushi_protocol::TimelineFailureKind,
    },
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SubmissionResponse {
    pub outcome: SubmissionOutcome,
    pub submission_id: SubmissionId,
    pub transaction_id: Option<String>,
    pub settlement: FrontendCommandSettlement,
}

#[cfg(test)]
pub(super) fn build_send_reply_command(
    request_id: koushi_protocol::RequestId,
    account_key: AccountKey,
    room_id: String,
    transaction_id: String,
    in_reply_to_event_id: String,
    document: ComposerDocument,
) -> Option<CoreCommand> {
    if document.plain_body().trim().is_empty() {
        return None;
    }
    Some(CoreCommand::Timeline(TimelineCommand::SendReply {
        request_id,
        key: build_timeline_key(account_key, room_id),
        transaction_id,
        in_reply_to_event_id,
        document,
    }))
}

#[cfg(test)]
pub(super) fn build_send_thread_reply_command(
    request_id: koushi_protocol::RequestId,
    account_key: AccountKey,
    room_id: String,
    root_event_id: String,
    transaction_id: String,
    document: ComposerDocument,
) -> Option<CoreCommand> {
    if document.plain_body().trim().is_empty() {
        return None;
    }
    Some(CoreCommand::Timeline(TimelineCommand::SendReply {
        request_id,
        key: TimelineKey {
            account_key,
            kind: TimelineKind::Thread {
                room_id,
                root_event_id: root_event_id.clone(),
            },
        },
        transaction_id,
        in_reply_to_event_id: root_event_id,
        document,
    }))
}

pub(super) fn build_set_composer_draft_command(
    request_id: koushi_protocol::RequestId,
    expected_account: koushi_protocol::SessionKeyId,
    room_id: String,
    document: ComposerDocument,
    revision: ComposerDraftRevision,
) -> CoreCommand {
    CoreCommand::App(AppCommand::SetComposerDraft {
        request_id,
        expected_account,
        room_id,
        document,
        revision,
    })
}

pub(super) fn build_set_thread_composer_draft_command(
    request_id: koushi_protocol::RequestId,
    expected_account: koushi_protocol::SessionKeyId,
    room_id: String,
    root_event_id: String,
    document: ComposerDocument,
    revision: ComposerDraftRevision,
) -> CoreCommand {
    CoreCommand::App(AppCommand::SetThreadComposerDraft {
        request_id,
        expected_account,
        room_id,
        root_event_id,
        document,
        revision,
    })
}

#[expect(
    clippy::too_many_arguments,
    reason = "mirrors the Tauri command IPC arguments one-to-one"
)]
pub(super) fn build_submit_reply_command(
    request_id: RequestId,
    expected_account: koushi_protocol::SessionKeyId,
    submission_id: SubmissionId,
    account_key: AccountKey,
    room_id: String,
    transaction_id: String,
    in_reply_to_event_id: String,
    document: ComposerDocument,
    draft_revision: ComposerDraftRevision,
) -> Option<CoreCommand> {
    if document.plain_body().trim().is_empty() {
        return None;
    }
    Some(CoreCommand::Timeline(TimelineCommand::SubmitReply {
        request_id,
        expected_account,
        submission_id,
        key: build_timeline_key(account_key, room_id),
        transaction_id,
        in_reply_to_event_id,
        document,
        draft_revision,
    }))
}

#[expect(
    clippy::too_many_arguments,
    reason = "mirrors the Tauri command IPC arguments one-to-one"
)]
/// Build the thread pane's composer submission.
///
/// The renderer's IPC name is `send_thread_reply`, but without a reply target a
/// message typed in the thread pane is a plain thread message: `SubmitText` on a
/// thread key makes `make_offline_thread_content` send the falling-back
/// `m.thread` relation that Element X and Element Web send. Routing it through
/// `SubmitReply` with the root as the reply target made every thread message a
/// genuine in-thread reply — quoted above it, and mentioning the root's sender
/// (#1426). Only the thread composer's Rust-owned reply mode supplies
/// `in_reply_to_event_id` (#1643); then `SubmitReply` on the thread key sends a
/// reply within the thread to that event.
pub(super) fn build_submit_thread_composer_command(
    request_id: RequestId,
    expected_account: koushi_protocol::SessionKeyId,
    submission_id: SubmissionId,
    account_key: AccountKey,
    room_id: String,
    root_event_id: String,
    transaction_id: String,
    in_reply_to_event_id: Option<String>,
    document: ComposerDocument,
    draft_revision: ComposerDraftRevision,
) -> Option<CoreCommand> {
    if document.plain_body().trim().is_empty() {
        return None;
    }
    let key = TimelineKey {
        account_key,
        kind: TimelineKind::Thread {
            room_id,
            root_event_id,
        },
    };
    Some(CoreCommand::Timeline(match in_reply_to_event_id {
        Some(in_reply_to_event_id) => TimelineCommand::SubmitReply {
            request_id,
            expected_account,
            submission_id,
            key,
            transaction_id,
            in_reply_to_event_id,
            document,
            draft_revision,
        },
        None => TimelineCommand::SubmitText {
            request_id,
            expected_account,
            submission_id,
            key,
            transaction_id,
            document,
            draft_revision,
        },
    }))
}

#[cfg(test)]
mod composer_preview_wire_tests;
#[cfg(test)]
mod composer_wire_tests;
#[cfg(test)]
mod issue551_moved_tests;
#[cfg(test)]
mod media_lease_wire_tests;
#[cfg(test)]
mod outcome_delegation_tests;
