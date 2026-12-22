//! `routing` ownership for AccountActor.

use std::time::Duration;

use koushi_diagnostics::{DiagnosticEvent, DiagnosticField, DiagnosticLevel, record};
use koushi_protocol::SessionKeyId;
use koushi_state::{AppAction, OperationFailureKind};

use crate::command_policy::{
    SEARCH_UNAVAILABLE_MESSAGE, search_scope_to_state, space_member_forward_failure_action,
    timeline_composer_account_fence,
};
use crate::composer_draft_lifecycle::ForwardedComposerDraftPermit;
use crate::room::RoomMessage;
use crate::sync::SyncMessage;
use crate::timeline::TimelineMessage;
use koushi_protocol::command::{
    RoomCommand, SearchCommand, SyncCommand, ThreadsListCommand, TimelineCommand,
};
use koushi_protocol::event::{CoreEvent, TimelineEvent};
#[cfg(any(test, feature = "test-hooks"))]
use koushi_protocol::failure::SyncFailureKind;
use koushi_protocol::failure::{CoreFailure, RoomFailureKind, TimelineFailureKind};
use koushi_protocol::ids::{RequestId, TimelineKey, TimelineKind};

use super::actor::{AccountActor, trace_restore};
use super::scheduled_send::admit_secure_backup_user_content;

const ROOM_EVENT_CACHE_TIMEOUT: Duration = Duration::from_secs(5);
#[cfg(test)]
const ROOM_EVENT_CACHE_TEST_TIMEOUT: Duration = Duration::from_millis(25);

fn composer_timeline_command_targets_active_session(
    active_session_key: Option<&SessionKeyId>,
    command: &TimelineCommand,
) -> bool {
    timeline_composer_account_fence(command)
        .is_none_or(|(_, expected_account)| active_session_key == Some(expected_account))
}

fn trace_room_route(stage: &'static str, command: &RoomCommand) {
    match command {
        RoomCommand::CreateRoom { request_id, .. } => {
            trace_room_route_event(stage, "create_room", *request_id);
        }
        RoomCommand::CreateSpace { request_id, .. } => {
            trace_room_route_event(stage, "create_space", *request_id);
        }
        RoomCommand::SetSpaceChild { request_id, .. } => {
            trace_room_route_event(stage, "set_space_child", *request_id);
        }
        RoomCommand::SetSpaceChildSuggested { request_id, .. } => {
            trace_room_route_event(stage, "set_space_child_suggested", *request_id);
        }
        RoomCommand::JoinSuggestedSpaceRooms { request_id, .. } => {
            trace_room_route_event(stage, "join_suggested_space_rooms", *request_id);
        }
        RoomCommand::InviteUser { request_id, .. } => {
            trace_room_route_event(stage, "invite_user", *request_id);
        }
        RoomCommand::AcceptInvite { request_id, .. } => {
            trace_room_route_event(stage, "accept_invite", *request_id);
        }
        _ => {}
    }
}

fn trace_room_route_event(stage: &'static str, kind: &'static str, request_id: RequestId) {
    record(
        DiagnosticEvent::new(DiagnosticLevel::Debug, "core.account", stage)
            .field(DiagnosticField::token("operation", kind))
            .field(DiagnosticField::request_id(
                "request_id",
                request_id.connection_id.0,
                request_id.sequence,
            )),
    );
}

fn trace_room_route_closed() {
    record(DiagnosticEvent::new(
        DiagnosticLevel::Debug,
        "core.account",
        "closed",
    ));
}

struct EncryptedUserContentTarget<'a> {
    request_id: RequestId,
    room_id: &'a str,
    submission: Option<(&'a TimelineKey, &'a koushi_state::SubmissionId)>,
}

fn encrypted_user_content_target(
    command: &TimelineCommand,
) -> Option<EncryptedUserContentTarget<'_>> {
    match command {
        TimelineCommand::SendText {
            request_id, key, ..
        }
        | TimelineCommand::SendReply {
            request_id, key, ..
        }
        | TimelineCommand::EditText {
            request_id, key, ..
        }
        | TimelineCommand::RetrySend {
            request_id, key, ..
        }
        | TimelineCommand::UploadAndSendMedia {
            request_id, key, ..
        }
        | TimelineCommand::SendSticker {
            request_id, key, ..
        } => Some(EncryptedUserContentTarget {
            request_id: *request_id,
            room_id: key.room_id(),
            submission: None,
        }),
        TimelineCommand::SubmitText {
            request_id,
            key,
            submission_id,
            ..
        }
        | TimelineCommand::SubmitReply {
            request_id,
            key,
            submission_id,
            ..
        } => Some(EncryptedUserContentTarget {
            request_id: *request_id,
            room_id: key.room_id(),
            submission: Some((key, submission_id)),
        }),
        TimelineCommand::ForwardMessage {
            request_id,
            destination_room_id,
            ..
        } => Some(EncryptedUserContentTarget {
            request_id: *request_id,
            room_id: destination_room_id,
            submission: None,
        }),
        _ => None,
    }
}

impl AccountActor {
    /// Route a RoomCommand to the RoomActor. The RoomActor handles the
    /// SessionRequired check internally (it holds the session ref after
    /// SyncStarted).
    pub(super) async fn route_room_command(&self, command: RoomCommand) {
        trace_room_route("send", &command);
        let forward_failure = space_member_forward_failure_action(&command);
        let history_request = match &command {
            RoomCommand::RequestHistoryKeys { request_id, .. } => Some(*request_id),
            _ => None,
        };
        let sent = self.room_actor.send(RoomMessage::Command(command)).await;
        if !sent {
            trace_room_route_closed();
            if let Some(request_id) = history_request {
                self.emit_failure(request_id, CoreFailure::StoreUnavailable);
            }
            if let Some((request_id, failure_action)) = forward_failure {
                let _ = self.send_actions(vec![failure_action]).await;
                self.emit_failure(
                    request_id,
                    CoreFailure::RoomOperationFailed {
                        kind: RoomFailureKind::Sdk,
                    },
                );
            }
        }
    }

    /// Route a TimelineCommand to the TimelineManagerActor.
    /// Composer-affecting sends are revalidated here as a second ordered
    /// account-owner barrier. AppActor's check alone cannot cover a switch
    /// already queued ahead of this message in the AccountActor mailbox.
    pub(super) async fn route_timeline_command(&mut self, command: TimelineCommand) {
        self.route_timeline_command_with_permit(command, None).await;
    }

    pub(super) async fn route_timeline_command_with_formatting_options(
        &mut self,
        command: TimelineCommand,
        formatting_options: koushi_state::ComposerFormattingOptions,
        catalog_locale: koushi_state::CatalogLocale,
    ) {
        self.route_timeline_command_with_permit_and_formatting_options(
            command,
            None,
            Some(formatting_options),
            catalog_locale,
        )
        .await;
    }

    pub(super) async fn route_leased_timeline_command_with_formatting_options(
        &mut self,
        command: TimelineCommand,
        composer_permit: ForwardedComposerDraftPermit,
        formatting_options: koushi_state::ComposerFormattingOptions,
        catalog_locale: koushi_state::CatalogLocale,
    ) {
        self.route_timeline_command_with_permit_and_formatting_options(
            command,
            Some(composer_permit),
            Some(formatting_options),
            catalog_locale,
        )
        .await;
    }

    async fn route_timeline_command_with_permit(
        &mut self,
        command: TimelineCommand,
        composer_permit: Option<ForwardedComposerDraftPermit>,
    ) {
        self.route_timeline_command_with_permit_and_formatting_options(
            command,
            composer_permit,
            None,
            koushi_state::CatalogLocale::En,
        )
        .await;
    }

    async fn route_timeline_command_with_permit_and_formatting_options(
        &mut self,
        command: TimelineCommand,
        composer_permit: Option<ForwardedComposerDraftPermit>,
        formatting_options: Option<koushi_state::ComposerFormattingOptions>,
        catalog_locale: koushi_state::CatalogLocale,
    ) {
        if !composer_timeline_command_targets_active_session(self.session_key_id.as_ref(), &command)
            && let Some((request_id, _)) = timeline_composer_account_fence(&command)
        {
            record(
                DiagnosticEvent::new(
                    DiagnosticLevel::Warn,
                    "core.timeline_send_admission",
                    "rejected",
                )
                .field(DiagnosticField::token("reason", "account_mismatch")),
            );
            self.emit_failure(request_id, CoreFailure::SessionRequired);
            return;
        }
        if let Some(target) = encrypted_user_content_target(&command) {
            let Some(session) = self.session.as_deref().filter(|_| self.session_promoted) else {
                record(
                    DiagnosticEvent::new(
                        DiagnosticLevel::Warn,
                        "core.timeline_send_admission",
                        "rejected",
                    )
                    .field(DiagnosticField::token("reason", "session_unpromoted")),
                );
                self.emit_failure(target.request_id, CoreFailure::SessionRequired);
                return;
            };
            if let Err(kind) = admit_secure_backup_user_content(session, target.room_id).await {
                if let Some((key, submission_id)) = target.submission {
                    let _ = self.event_tx.send(CoreEvent::Timeline(
                        TimelineEvent::SubmissionRejected {
                            request_id: target.request_id,
                            key: key.clone(),
                            submission_id: submission_id.clone(),
                            kind,
                        },
                    ));
                } else {
                    self.emit_failure(
                        target.request_id,
                        CoreFailure::TimelineOperationFailed { kind },
                    );
                }
                return;
            }
        }
        if let TimelineCommand::BroadcastLinkPreviewPolicy {
            unencrypted_global_enabled,
            encrypted_global_enabled,
            room_overrides,
            gif_picker,
        } = &command
        {
            self.link_preview_policy.unencrypted_global_enabled = *unencrypted_global_enabled;
            self.link_preview_policy.encrypted_global_enabled = *encrypted_global_enabled;
            self.link_preview_policy.room_overrides = room_overrides.clone();
            self.link_preview_policy.gif_picker = *gif_picker;
        }
        let message = match (composer_permit, formatting_options) {
            (Some(composer_permit), Some(formatting_options)) => {
                TimelineMessage::LeasedCommandWithComposerFormatting {
                    command,
                    composer_permit,
                    formatting_options,
                    catalog_locale,
                }
            }
            (Some(composer_permit), None) => TimelineMessage::LeasedCommand {
                command,
                composer_permit,
            },
            (None, Some(formatting_options)) => TimelineMessage::CommandWithComposerFormatting {
                command,
                formatting_options,
                catalog_locale,
            },
            (None, None) => TimelineMessage::Command(command),
        };
        let _ = self.timeline_manager.send(message).await;
    }

    pub(super) fn flush_pending_crawler_notification(&mut self) {
        let Some(handle) = &self.search_actor else {
            return;
        };
        let Some(notification) = self.pending_crawler_notification.take() else {
            return;
        };
        if let Err(notification) = handle.try_notify_rooms_available(notification) {
            self.pending_crawler_notification = Some(notification);
        }
    }

    /// Route a SearchCommand and settle an unavailable actor with the original
    /// query failure kind (or SessionRequired for the other commands).
    pub(super) async fn route_search_command(&self, command: SearchCommand) {
        self.route_search_command_with_policy(command, None).await;
    }

    pub(super) async fn route_search_command_with_policy(
        &self,
        command: SearchCommand,
        content_policy: Option<koushi_state::SearchCrawlerSettings>,
    ) {
        let request_id = match &command {
            SearchCommand::Query { request_id, .. }
            | SearchCommand::Attachments { request_id, .. }
            | SearchCommand::StartHistoryCrawl { request_id, .. }
            | SearchCommand::StopHistoryCrawl { request_id, .. } => *request_id,
        };
        let query_context = match &command {
            SearchCommand::Query {
                request_id,
                query,
                scope,
                ..
            } => Some((*request_id, query.clone(), scope.clone())),
            _ => None,
        };
        let failure = if query_context.is_some() {
            CoreFailure::SearchFailed {
                kind: koushi_protocol::failure::SearchFailureKind::IndexUnavailable,
            }
        } else {
            CoreFailure::SessionRequired
        };
        match &self.search_actor {
            Some(handle) => {
                if !handle.send_query_command(command, content_policy).await {
                    if let Some((request_id, query, scope)) = query_context.as_ref() {
                        self.emit_search_failed(
                            *request_id,
                            query,
                            scope,
                            SEARCH_UNAVAILABLE_MESSAGE,
                        )
                        .await;
                    }
                    self.emit_failure(request_id, failure);
                }
            }
            None => {
                if let Some((request_id, query, scope)) = query_context.as_ref() {
                    self.emit_search_failed(*request_id, query, scope, SEARCH_UNAVAILABLE_MESSAGE)
                        .await;
                }
                self.emit_failure(request_id, failure);
            }
        }
    }

    /// Route a ThreadsListCommand to the ThreadsListActor. Spawns the actor
    /// on `Open` when a session is present; drops it on `Close`.
    pub(super) async fn route_threads_list_command(&mut self, command: ThreadsListCommand) {
        match command {
            ThreadsListCommand::Open {
                request_id,
                scope,
                room_ids,
            } => {
                let Some(session) = self.session.clone() else {
                    self.emit_threads_list_failed(request_id, scope.scope_key())
                        .await;
                    self.emit_failure(request_id, CoreFailure::SessionRequired);
                    return;
                };
                if self.threads_list_actor.is_none() {
                    self.threads_list_actor = Some(crate::threads_list::ThreadsListActor::spawn(
                        session,
                        self.action_tx.clone(),
                        self.event_tx.clone(),
                        self.snapshot_rx.clone(),
                    ));
                }
                if let Some(handle) = &self.threads_list_actor {
                    let _ = handle.open(request_id, scope, room_ids).await;
                }
            }
            ThreadsListCommand::Close { request_id } => {
                if let Some(handle) = self.threads_list_actor.take() {
                    let _ = handle.close(request_id).await;
                }
            }
            ThreadsListCommand::Paginate {
                request_id,
                scope: _,
            } => {
                if let Some(handle) = &self.threads_list_actor {
                    let _ = handle.paginate(request_id).await;
                }
            }
        }
    }

    async fn emit_search_failed(
        &self,
        request_id: RequestId,
        query: &str,
        scope: &koushi_protocol::command::SearchScope,
        message: &str,
    ) {
        let _ = self
            .action_tx
            .send(vec![AppAction::SearchFailed {
                request_id: request_id.sequence,
                connection_id: request_id.connection_id.0,
                query: query.to_owned(),
                scope: search_scope_to_state(scope),
                message: message.to_owned(),
            }])
            .await;
    }

    async fn emit_threads_list_failed(&self, request_id: RequestId, room_id: String) {
        let _ = self
            .action_tx
            .send(vec![AppAction::ThreadsListFailed {
                request_id: request_id.sequence,
                room_id,
                failure_kind: OperationFailureKind::Network,
            }])
            .await;
    }

    fn record_event_cache_repair(
        request_id: RequestId,
        stage: &'static str,
        outcome: &'static str,
        reason: &'static str,
    ) {
        record(
            DiagnosticEvent::new(DiagnosticLevel::Debug, "core.event_cache_repair", stage)
                .field(DiagnosticField::request_id(
                    "request_id",
                    request_id.connection_id.0,
                    request_id.sequence,
                ))
                .field(DiagnosticField::token("outcome", outcome))
                .field(DiagnosticField::token("reason", reason)),
        );
    }

    pub(super) async fn handle_ensure_room_event_cached(
        &mut self,
        request_id: RequestId,
        room_id: String,
        event_id: String,
    ) -> crate::account::RoomEventLookupResult {
        #[cfg(test)]
        if let Some(fetch) = self.event_cache_fetch_override.take() {
            return match crate::executor::timeout(ROOM_EVENT_CACHE_TEST_TIMEOUT, fetch).await {
                Ok(Ok(result)) => {
                    Self::record_event_cache_repair(request_id, "done", "succeeded", "loaded");
                    result
                }
                Ok(Err(_)) => {
                    Self::record_event_cache_repair(request_id, "failed", "failed", "sdk");
                    crate::account::RoomEventLookupResult::Failed
                }
                Err(_) => {
                    Self::record_event_cache_repair(request_id, "failed", "failed", "timeout");
                    crate::account::RoomEventLookupResult::Failed
                }
            };
        }

        let Some(session) = &self.session else {
            Self::record_event_cache_repair(request_id, "failed", "failed", "no_session");
            return crate::account::RoomEventLookupResult::Failed;
        };
        let Ok(parsed_room_id) = matrix_sdk::ruma::RoomId::parse(room_id.as_str()) else {
            Self::record_event_cache_repair(request_id, "failed", "failed", "invalid_room");
            return crate::account::RoomEventLookupResult::Failed;
        };
        let Ok(parsed_event_id) = matrix_sdk::ruma::EventId::parse(event_id.as_str()) else {
            Self::record_event_cache_repair(request_id, "failed", "failed", "invalid_event");
            return crate::account::RoomEventLookupResult::Failed;
        };
        let Some(room) = session.client().get_room(&parsed_room_id) else {
            Self::record_event_cache_repair(request_id, "failed", "failed", "room_missing");
            return crate::account::RoomEventLookupResult::Failed;
        };

        match Box::pin(crate::executor::timeout(
            ROOM_EVENT_CACHE_TIMEOUT,
            room.load_or_fetch_event(&parsed_event_id, None),
        ))
        .await
        {
            Ok(Ok(event)) => {
                Self::record_event_cache_repair(request_id, "done", "succeeded", "loaded");
                if let Some(account_key) = self.active_account_key() {
                    self.route_timeline_command(TimelineCommand::RepairGaps {
                        request_id,
                        key: TimelineKey {
                            account_key,
                            kind: TimelineKind::Room { room_id },
                        },
                    })
                    .await;
                }
                crate::account::RoomEventLookupResult::Located {
                    thread_root_event_id: koushi_sdk::timeline_event_thread_root(&event),
                }
            }
            Ok(Err(error)) => {
                let result = classify_room_event_lookup_error(error.client_api_error_kind());
                match result {
                    crate::account::RoomEventLookupResult::Missing => {
                        Self::record_event_cache_repair(
                            request_id,
                            "failed",
                            "missing",
                            "not_found",
                        );
                    }
                    crate::account::RoomEventLookupResult::Failed => {
                        Self::record_event_cache_repair(request_id, "failed", "failed", "sdk");
                    }
                    crate::account::RoomEventLookupResult::Located { .. }
                    | crate::account::RoomEventLookupResult::NotCached => unreachable!(),
                }
                result
            }
            Err(_) => {
                Self::record_event_cache_repair(request_id, "failed", "failed", "timeout");
                crate::account::RoomEventLookupResult::Failed
            }
        }
    }

    /// #2039: the navigation pre-step. Reads the room event cache only; a
    /// target it does not hold is `NotCached`, never a network lookup. Gap
    /// repair stays here, off the critical path of the focused build.
    pub(super) async fn handle_find_cached_room_event(
        &mut self,
        request_id: RequestId,
        room_id: String,
        event_id: String,
    ) -> crate::account::RoomEventLookupResult {
        let Some(session) = &self.session else {
            Self::record_event_cache_repair(request_id, "failed", "failed", "no_session");
            return crate::account::RoomEventLookupResult::Failed;
        };
        let Ok(parsed_room_id) = matrix_sdk::ruma::RoomId::parse(room_id.as_str()) else {
            Self::record_event_cache_repair(request_id, "failed", "failed", "invalid_room");
            return crate::account::RoomEventLookupResult::Failed;
        };
        let Ok(parsed_event_id) = matrix_sdk::ruma::EventId::parse(event_id.as_str()) else {
            Self::record_event_cache_repair(request_id, "failed", "failed", "invalid_event");
            return crate::account::RoomEventLookupResult::Failed;
        };
        if session.client().get_room(&parsed_room_id).is_none() {
            Self::record_event_cache_repair(request_id, "failed", "failed", "room_missing");
            return crate::account::RoomEventLookupResult::Failed;
        }
        let cached = match session.client().event_cache() {
            Some(event_cache) => match event_cache.room(&parsed_room_id).await {
                Ok((room_event_cache, _drop_handles)) => room_event_cache
                    .find_event(&parsed_event_id)
                    .await
                    .ok()
                    .flatten(),
                Err(_) => None,
            },
            None => None,
        };
        if let Some(account_key) = self.active_account_key() {
            self.route_timeline_command(TimelineCommand::RepairGaps {
                request_id,
                key: TimelineKey {
                    account_key,
                    kind: TimelineKind::Room { room_id },
                },
            })
            .await;
        }
        match cached {
            Some(event) => {
                Self::record_event_cache_repair(request_id, "done", "succeeded", "cached");
                crate::account::RoomEventLookupResult::Located {
                    thread_root_event_id: koushi_sdk::timeline_event_thread_root(&event),
                }
            }
            None => {
                Self::record_event_cache_repair(request_id, "done", "succeeded", "not_cached");
                crate::account::RoomEventLookupResult::NotCached
            }
        }
    }

    /// Boxed here, so that the actor loop's own frame does not hold it.
    #[inline(never)]
    pub(super) fn box_open_timeline_at_timestamp(
        &mut self,
        request_id: RequestId,
        room_id: String,
        timestamp_ms: u64,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + '_>> {
        Box::pin(self.handle_open_timeline_at_timestamp(request_id, room_id, timestamp_ms))
    }

    async fn handle_open_timeline_at_timestamp(
        &mut self,
        request_id: RequestId,
        room_id: String,
        timestamp_ms: u64,
    ) {
        let Some(session) = &self.session else {
            self.emit_failure(request_id, CoreFailure::SessionRequired);
            return;
        };
        let parsed_room_id = match matrix_sdk::ruma::RoomId::parse(room_id.as_str()) {
            Ok(room_id) => room_id,
            Err(_) => {
                self.emit_failure(
                    request_id,
                    CoreFailure::TimelineOperationFailed {
                        kind: TimelineFailureKind::Sdk,
                    },
                );
                return;
            }
        };

        let found = crate::executor::timeout(
            DATE_JUMP_TIMEOUT,
            nearest_message(&session.client(), &parsed_room_id, timestamp_ms),
        )
        .await;
        let event_id = match found {
            Ok(Some(event_id)) => event_id.to_string(),
            _ => {
                self.emit_failure(
                    request_id,
                    CoreFailure::TimelineOperationFailed {
                        kind: TimelineFailureKind::Sdk,
                    },
                );
                return;
            }
        };
        // #161: jump-to-date renders the focused timeline in the MAIN pane
        // (marked by `main_timeline_anchor`), reusing the focused-context
        // subscription lifecycle; it must not open the right panel.
        // #1060: AppActor subscribes the focused timeline when it reduces this
        // pair, after admitting it as the desired focused foreground; a
        // subscription from here could be retired before that admission.
        let _ = self
            .action_tx
            .send(vec![
                AppAction::OpenFocusedContext {
                    room_id: room_id.clone(),
                    event_id: event_id.clone(),
                },
                AppAction::EnterAnchoredTimeline {
                    room_id: room_id.clone(),
                    event_id: event_id.clone(),
                },
            ])
            .await;
    }

    #[cfg(any(test, feature = "test-hooks"))]
    pub(super) async fn route_sync_once_for_qa(&mut self, request_id: RequestId) {
        if let Some(handle) = &self.sync_actor {
            if !handle.sync_once_for_qa(request_id).await {
                self.emit_failure(
                    request_id,
                    CoreFailure::SyncFailed {
                        kind: SyncFailureKind::Internal,
                    },
                );
            }
        } else {
            self.emit_failure(
                request_id,
                CoreFailure::SyncFailed {
                    kind: SyncFailureKind::Internal,
                },
            );
        }
    }

    /// Route a SyncCommand to the SyncActor, or emit SessionRequired if no
    /// store-backed session is active yet.
    pub(super) async fn route_sync_command(&mut self, command: SyncCommand) {
        let (command_kind, request_id) = match &command {
            SyncCommand::Start { request_id } => ("start", *request_id),
            SyncCommand::Stop { request_id } => ("stop", *request_id),
            SyncCommand::Restart { request_id } => ("restart", *request_id),
        };
        trace_restore!(
            "route_sync_command",
            [
                DiagnosticField::request_id(
                    "request_id",
                    request_id.connection_id.0,
                    request_id.sequence
                ),
                DiagnosticField::token("kind", command_kind),
                DiagnosticField::boolean("session", self.session.is_some()),
                DiagnosticField::boolean("sync_actor", self.sync_actor.is_some()),
                DiagnosticField::token("action", "begin"),
            ],
            "request_id={} kind={} session={} sync_actor={} action=begin",
            request_id_trace_label(request_id),
            command_kind,
            if self.session.is_some() { "yes" } else { "no" },
            if self.sync_actor.is_some() {
                "yes"
            } else {
                "no"
            }
        );

        if self.sync_actor.is_none()
            && !matches!(command, SyncCommand::Stop { .. })
            && let Some(session) = &self.session
        {
            trace_restore!(
                "route_sync_command",
                [
                    DiagnosticField::request_id(
                        "request_id",
                        request_id.connection_id.0,
                        request_id.sequence
                    ),
                    DiagnosticField::token("kind", command_kind),
                    DiagnosticField::token("action", "spawn_sync_actor"),
                ],
                "request_id={} kind={} action=spawn_sync_actor",
                request_id_trace_label(request_id),
                command_kind
            );
            self.spawn_sync_actor(session.clone()).await;
        }

        match &self.sync_actor {
            Some(handle) => {
                trace_restore!(
                    "route_sync_command",
                    [
                        DiagnosticField::request_id(
                            "request_id",
                            request_id.connection_id.0,
                            request_id.sequence
                        ),
                        DiagnosticField::token("kind", command_kind),
                        DiagnosticField::token("action", "send_to_sync_actor"),
                    ],
                    "request_id={} kind={} action=send_to_sync_actor",
                    request_id_trace_label(request_id),
                    command_kind
                );
                // The SyncActor notifies the RoomActor itself on start/stop/
                // restart: only it knows the selected backend and owns the
                // live RoomListService (canon, overview.md RoomActor bullet).
                let _ = handle.send(SyncMessage::Command(command)).await;
            }
            None if self.session.is_none() => {
                trace_restore!(
                    "route_sync_command",
                    [
                        DiagnosticField::request_id(
                            "request_id",
                            request_id.connection_id.0,
                            request_id.sequence
                        ),
                        DiagnosticField::token("kind", command_kind),
                        DiagnosticField::token("action", "session_required"),
                    ],
                    "request_id={} kind={} action=session_required",
                    request_id_trace_label(request_id),
                    command_kind
                );
                // Session not yet ready — gate is enforced in AppActor but be
                // defensive here too.
                self.emit_failure(request_id, CoreFailure::SessionRequired);
            }
            None => {
                trace_restore!(
                    "route_sync_command",
                    [
                        DiagnosticField::request_id(
                            "request_id",
                            request_id.connection_id.0,
                            request_id.sequence
                        ),
                        DiagnosticField::token("kind", command_kind),
                        DiagnosticField::token("action", "no_sync_actor"),
                    ],
                    "request_id={} kind={} action=no_sync_actor",
                    request_id_trace_label(request_id),
                    command_kind
                );
            }
        }
    }
}

/// How long a date jump may hold the account's commands.
const DATE_JUMP_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(20);
/// Events looked at around the server's answer: enough to pass over the state
/// events a room starts with.
const DATE_JUMP_CONTEXT: u32 = 60;

/// The message of a room nearest to a time. The server answers with any kind of
/// event, which may have no row in a timeline; its own answer is used only when
/// there is no message around it.
async fn nearest_message(
    client: &matrix_sdk::Client,
    room_id: &matrix_sdk::ruma::RoomId,
    timestamp_ms: u64,
) -> Option<matrix_sdk::ruma::OwnedEventId> {
    use matrix_sdk::ruma::{
        MilliSecondsSinceUnixEpoch, UInt, api::client::room::get_event_by_timestamp::v1::Request,
    };

    let at = MilliSecondsSinceUnixEpoch(UInt::new_saturating(timestamp_ms));
    let after = client.send(Request::since(room_id.to_owned(), at)).await;
    let before = client.send(Request::until(room_id.to_owned(), at)).await;
    // At an end of the room only one side has an event.
    let answer = nearest_event(
        timestamp_ms,
        [after, before]
            .into_iter()
            .flatten()
            .map(|r| (u64::from(r.origin_server_ts.get()), r.event_id)),
    )?;
    let Some(room) = client.get_room(room_id) else {
        return Some(answer);
    };
    let around = match room
        .event_with_context(&answer, true, UInt::from(DATE_JUMP_CONTEXT), None)
        .await
    {
        Ok(around) => around,
        Err(_) => return Some(answer),
    };
    let messages = around
        .event
        .iter()
        .chain(&around.events_before)
        .chain(&around.events_after)
        .filter(|event| is_message_row(event.raw()))
        .filter_map(|event| {
            let at = event.raw().get_field::<u64>("origin_server_ts").ok()??;
            Some((at, event.event_id()?.to_owned()))
        });
    nearest_event(timestamp_ms, messages).or(Some(answer))
}

/// Whether an event has a row of its own in a room's timeline as a message:
/// neither an edit, nor a reply inside a thread, nor removed.
fn is_message_row(
    event: &matrix_sdk::ruma::serde::Raw<matrix_sdk::ruma::events::AnySyncTimelineEvent>,
) -> bool {
    let kind = event.get_field::<String>("type").ok().flatten();
    let content = event
        .get_field::<serde_json::Value>("content")
        .ok()
        .flatten();
    let (Some(kind), Some(content)) = (kind, content) else {
        return false;
    };
    let relation = content
        .get("m.relates_to")
        .and_then(|relation| relation.get("rel_type"))
        .and_then(|kind| kind.as_str());
    matches!(
        kind.as_str(),
        "m.room.message"
            | "m.room.encrypted"
            | "m.sticker"
            | "m.poll.start"
            | "org.matrix.msc3381.poll.start"
    ) && !matches!(relation, Some("m.replace" | "m.thread" | "m.reference"))
        && content
            .as_object()
            .is_some_and(|content| !content.is_empty())
}

/// The event nearest to a time; the first one of two that are equally near.
fn nearest_event<T>(timestamp_ms: u64, events: impl Iterator<Item = (u64, T)>) -> Option<T> {
    events
        .min_by_key(|(at, _)| at.abs_diff(timestamp_ms))
        .map(|(_, event)| event)
}

fn classify_room_event_lookup_error(
    kind: Option<&matrix_sdk::ruma::api::error::ErrorKind>,
) -> crate::account::RoomEventLookupResult {
    if matches!(
        kind,
        Some(matrix_sdk::ruma::api::error::ErrorKind::NotFound)
    ) {
        crate::account::RoomEventLookupResult::Missing
    } else {
        crate::account::RoomEventLookupResult::Failed
    }
}

#[cfg(test)]
mod tests;
