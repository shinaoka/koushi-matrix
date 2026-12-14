//! `scheduled_send` ownership for AccountActor.

use koushi_protocol::SessionKeyId;
use koushi_sdk::MatrixClientSession;
use koushi_state::{
    AppAction, ComposerDocument, ComposerDraftRevision, ScheduledSendCapability,
    ScheduledSendHandle, ScheduledSendItem,
};
use tokio::sync::mpsc;

use crate::composer_draft_lifecycle::ForwardedComposerDraftPermit;
use crate::timeline::composer::build_room_message_content_from_composer_document_with_options;
use koushi_protocol::failure::{CoreFailure, TimelineFailureKind};
use koushi_protocol::ids::RequestId;

use super::actor::AccountActor;

fn scheduled_dispatch_targets_active_session(
    active_session_key: Option<&SessionKeyId>,
    origin_session_key: &SessionKeyId,
) -> bool {
    active_session_key == Some(origin_session_key)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum AuthoritativeRoomEncryption {
    Unknown,
    Unencrypted,
    Encrypted,
}

fn user_content_is_admitted(encryption: AuthoritativeRoomEncryption) -> bool {
    match encryption {
        AuthoritativeRoomEncryption::Unknown => false,
        AuthoritativeRoomEncryption::Unencrypted => true,
        AuthoritativeRoomEncryption::Encrypted => true,
    }
}

fn server_delayed_events_are_safe(encryption: AuthoritativeRoomEncryption) -> bool {
    encryption == AuthoritativeRoomEncryption::Unencrypted
}

pub(super) async fn admit_secure_backup_user_content(
    session: &MatrixClientSession,
    room_id: &str,
) -> Result<(matrix_sdk::Room, AuthoritativeRoomEncryption), TimelineFailureKind> {
    let room_id = matrix_sdk::ruma::RoomId::parse(room_id)
        .map_err(|_| TimelineFailureKind::SecureBackupRequired)?;
    let room = session
        .client()
        .get_room(&room_id)
        .ok_or(TimelineFailureKind::SecureBackupRequired)?;
    let encryption = match room.latest_encryption_state().await {
        Ok(state) if state.is_encrypted() => AuthoritativeRoomEncryption::Encrypted,
        Ok(_) => AuthoritativeRoomEncryption::Unencrypted,
        Err(_) => AuthoritativeRoomEncryption::Unknown,
    };
    user_content_is_admitted(encryption)
        .then_some((room, encryption))
        .ok_or(TimelineFailureKind::SecureBackupRequired)
}

fn build_scheduled_message_content(
    document: &ComposerDocument,
    thread_root_event_id: Option<&str>,
    formatting_options: koushi_state::ComposerFormattingOptions,
) -> Result<matrix_sdk::ruma::events::room::message::RoomMessageEventContent, TimelineFailureKind> {
    use matrix_sdk::ruma::events::{relation::Thread, room::message::Relation};

    // #1348/#2473: scheduled content is built from the typed composer document
    // under the composer's own formatting options, exactly like an immediate
    // send.
    let mut content = build_room_message_content_from_composer_document_with_options(
        document.clone(),
        formatting_options,
    )?;
    if let Some(root_event_id) = thread_root_event_id {
        let root_event_id = matrix_sdk::ruma::EventId::parse(root_event_id)
            .map_err(|_| TimelineFailureKind::Sdk)?;
        content.relates_to = Some(Relation::Thread(Thread::plain(
            root_event_id.clone(),
            root_event_id,
        )));
    }
    Ok(content)
}

async fn send_scheduled_acceptance_actions(
    action_tx: &mpsc::Sender<Vec<AppAction>>,
    actions: Vec<AppAction>,
    mut composer_permit: ForwardedComposerDraftPermit,
) {
    composer_permit.acceptance_projection_reached();
    if action_tx.send(actions).await.is_ok() {
        composer_permit.acceptance_enqueued();
    }
}

impl AccountActor {
    #[expect(
        clippy::too_many_arguments,
        reason = "actor message handler: parameters are the destructured message fields"
    )]
    pub(super) async fn handle_schedule_server_delayed_send(
        &self,
        request_id: RequestId,
        expected_account: SessionKeyId,
        scheduled_id: String,
        room_id: String,
        thread_root_event_id: Option<String>,
        document: ComposerDocument,
        send_at_ms: u64,
        draft_revision: ComposerDraftRevision,
        composer_permit: ForwardedComposerDraftPermit,
        formatting_options: koushi_state::ComposerFormattingOptions,
    ) {
        if self.session_key_id.as_ref() != Some(&expected_account) {
            self.emit_failure(request_id, CoreFailure::SessionRequired);
            return;
        }
        let Some(session) = &self.session else {
            self.emit_failure(request_id, CoreFailure::SessionRequired);
            return;
        };
        let (_, encryption) = match admit_secure_backup_user_content(session, &room_id).await {
            Ok(admitted) => admitted,
            Err(kind) => {
                self.emit_failure(request_id, CoreFailure::TimelineOperationFailed { kind });
                return;
            }
        };

        let capability = crate::scheduled_send::detect_capability(&session.client()).await;
        // The delayed-event endpoint accepts event content directly; a homeserver
        // cannot perform client-side room encryption. Encrypted rooms therefore
        // always use the local scheduler, whose eventual Room::send crosses the
        // exact-session secure-backup fence.
        if server_delayed_events_are_safe(encryption)
            && capability == ScheduledSendCapability::ServerDelayedEvents
            && let Ok(delay_id) = self
                .send_server_delayed_message(
                    session,
                    &room_id,
                    thread_root_event_id.as_deref(),
                    &document,
                    send_at_ms,
                    formatting_options,
                )
                .await
        {
            let body = document.plain_body();
            send_scheduled_acceptance_actions(
                &self.action_tx,
                vec![
                    AppAction::ScheduledSendCapabilityChanged {
                        capability: ScheduledSendCapability::ServerDelayedEvents,
                    },
                    AppAction::ScheduledSendCreatedAtRevision {
                        item: ScheduledSendItem {
                            scheduled_id,
                            room_id,
                            thread_root_event_id,
                            body,
                            document: Some(document),
                            send_at_ms,
                            handle: ScheduledSendHandle::Server { delay_id },
                            is_dispatching: false,
                        },
                        draft_revision,
                    },
                ],
                composer_permit,
            )
            .await;
            return;
        }

        let body = document.plain_body();
        send_scheduled_acceptance_actions(
            &self.action_tx,
            vec![
                AppAction::ScheduledSendCapabilityChanged {
                    capability: ScheduledSendCapability::LocalFallback,
                },
                AppAction::ScheduledSendCreatedAtRevision {
                    item: ScheduledSendItem {
                        scheduled_id,
                        room_id,
                        thread_root_event_id,
                        body,
                        document: Some(document),
                        send_at_ms,
                        handle: ScheduledSendHandle::Local,
                        is_dispatching: false,
                    },
                    draft_revision,
                },
            ],
            composer_permit,
        )
        .await;
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "actor message handler: parameters are the destructured message fields"
    )]
    pub(super) async fn handle_dispatch_local_scheduled_send(
        &self,
        request_id: RequestId,
        origin_session_key: SessionKeyId,
        scheduled_id: String,
        room_id: String,
        thread_root_event_id: Option<String>,
        document: ComposerDocument,
        formatting_options: koushi_state::ComposerFormattingOptions,
    ) {
        let retry_at_ms = crate::scheduled_send::local_scheduled_send_retry_at_ms();
        if !scheduled_dispatch_targets_active_session(
            self.session_key_id.as_ref(),
            &origin_session_key,
        ) {
            self.retry_local_scheduled_send(scheduled_id, retry_at_ms)
                .await;
            return;
        }
        let Some(session) = &self.session else {
            self.emit_failure(request_id, CoreFailure::SessionRequired);
            self.retry_local_scheduled_send(scheduled_id, retry_at_ms)
                .await;
            return;
        };
        let room = match admit_secure_backup_user_content(session, &room_id).await {
            Ok((room, _)) => room,
            Err(_) => {
                self.retry_local_scheduled_send(scheduled_id, retry_at_ms)
                    .await;
                return;
            }
        };
        let content = match build_scheduled_message_content(
            &document,
            thread_root_event_id.as_deref(),
            formatting_options,
        ) {
            Ok(content) => content,
            Err(kind) => {
                self.emit_failure(request_id, CoreFailure::TimelineOperationFailed { kind });
                self.retry_local_scheduled_send(scheduled_id, retry_at_ms)
                    .await;
                return;
            }
        };
        let transaction_id = matrix_sdk::ruma::OwnedTransactionId::from(
            crate::scheduled_send::scheduled_send_transaction_id(&scheduled_id),
        );
        match room.send(content).with_transaction_id(transaction_id).await {
            Ok(_) => {
                self.send_actions(vec![AppAction::ScheduledSendDispatched { scheduled_id }])
                    .await;
            }
            Err(_) => {
                self.emit_failure(
                    request_id,
                    CoreFailure::TimelineOperationFailed {
                        kind: TimelineFailureKind::Sdk,
                    },
                );
                self.retry_local_scheduled_send(scheduled_id, retry_at_ms)
                    .await;
            }
        }
    }

    async fn retry_local_scheduled_send(&self, scheduled_id: String, retry_at_ms: u64) {
        self.send_actions(vec![AppAction::ScheduledSendDispatchFailed {
            scheduled_id,
            retry_at_ms,
        }])
        .await;
    }

    /// #1973: the homeserver fires a server-handle item itself, so Core only
    /// confirms delivery. A sent item is retired only when the delayed-event listing
    /// shows its `delay_id` finalised without error with an `event_id` AND that id
    /// is visible in the room timeline; a cancel from another device retires into
    /// its own `ScheduledSendServerCancelledElsewhere`, never a delivery. Otherwise
    /// (absent, scheduled, errored, not yet visible, or unreadable) the check is
    /// deferred. Nothing is sent here.
    pub(super) async fn handle_check_server_scheduled_send(
        &self,
        origin_session_key: SessionKeyId,
        scheduled_id: String,
        delay_id: String,
    ) {
        use crate::scheduled_send::ServerSendOutcome;

        let outcome = match &self.session {
            Some(session)
                if scheduled_dispatch_targets_active_session(
                    self.session_key_id.as_ref(),
                    &origin_session_key,
                ) =>
            {
                self.server_delayed_event_outcome(session, &delay_id).await
            }
            _ => None,
        };
        let action = match outcome {
            Some(ServerSendOutcome::Delivered) => AppAction::ScheduledSendServerDelivered {
                scheduled_id,
                delay_id,
            },
            Some(ServerSendOutcome::CancelledElsewhere) => {
                AppAction::ScheduledSendServerCancelledElsewhere {
                    scheduled_id,
                    delay_id,
                }
            }
            Some(ServerSendOutcome::Defer) | None => AppAction::ScheduledSendServerCheckDeferred {
                scheduled_id,
                delay_id,
                recheck_at_ms: crate::scheduled_send::server_scheduled_send_recheck_at_ms(),
            },
        };
        self.send_actions(vec![action]).await;
    }

    /// `None` when the homeserver cannot be asked. A listing entry finalised as
    /// sent retires only when its event id is visible in the room timeline
    /// projection right now; otherwise the check defers.
    async fn server_delayed_event_outcome(
        &self,
        session: &MatrixClientSession,
        delay_id: &str,
    ) -> Option<crate::scheduled_send::ServerSendOutcome> {
        use crate::scheduled_send::{
            DelayedEventListing, GetSingleDelayedEventRequest, classify_delayed_event,
            classify_single_delayed_event,
        };
        use matrix_sdk::ruma::api::client::delayed_events::get_all_delayed_events;

        let bulk_response = session
            .client()
            .send(get_all_delayed_events::msc4140::Request::new())
            .await
            .ok();
        let listing = match bulk_response {
            Some(response)
                if response
                    .delayed_events
                    .iter()
                    .any(|event| event.delay_id == delay_id) =>
            {
                classify_delayed_event(&response.delayed_events, delay_id)
            }
            _ => {
                // Tuwunel 2.0.0 drops finalised records from the bulk listing and
                // retains them only on the per-delay endpoint. Fall back to the
                // per-delay lookup when absent or when the bulk listing fails;
                // 404 or unreadable responses still defer instead of retiring.
                let single = session
                    .client()
                    .send(GetSingleDelayedEventRequest::new(delay_id.to_owned()))
                    .await
                    .ok()?;
                classify_single_delayed_event(&single.delayed_event, delay_id)
            }
        };
        let event_visible = match &listing {
            DelayedEventListing::Sent { room_id, event_id } => {
                self.timeline_shows_event(room_id, event_id).await
            }
            _ => false,
        };
        Some(crate::scheduled_send::server_send_outcome(
            &listing,
            event_visible,
        ))
    }

    /// Whether the active account's room timeline projection shows `event_id`
    /// (the same lookup the reply-quote navigation uses, #1981). A timeline
    /// that is not retained, or that does not answer in time, reads as absent.
    /// Intended: a sent item in a room that was never opened stays pending on
    /// the 10 s recheck until its timeline is retained; this is not a bug.
    async fn timeline_shows_event(&self, room_id: &str, event_id: &str) -> bool {
        #[cfg(test)]
        if let Some(shown) = &self.timeline_shown_events_for_testing {
            return shown.contains(event_id);
        }
        let Some(account_key) = self.active_account_key() else {
            return false;
        };
        let (response_tx, response_rx) = tokio::sync::oneshot::channel();
        let sent = self
            .timeline_manager
            .send(crate::timeline::TimelineMessage::TimelineShowsEvent {
                key: koushi_protocol::ids::TimelineKey {
                    account_key,
                    kind: koushi_protocol::ids::TimelineKind::Room {
                        room_id: room_id.to_owned(),
                    },
                },
                event_id: event_id.to_owned(),
                response: response_tx,
            })
            .await;
        sent && crate::executor::timeout(std::time::Duration::from_secs(2), response_rx)
            .await
            .is_ok_and(|shown| shown.unwrap_or(false))
    }

    pub(super) async fn handle_cancel_server_delayed_send(
        &self,
        request_id: RequestId,
        scheduled_id: String,
        delay_id: String,
    ) {
        let Some(session) = &self.session else {
            self.emit_failure(request_id, CoreFailure::SessionRequired);
            return;
        };

        match self
            .update_server_delayed_event(
                session,
                delay_id,
                matrix_sdk::ruma::api::client::delayed_events::update_delayed_event::UpdateAction::Cancel,
            )
            .await
        {
            Ok(()) => {
                self.send_actions(vec![AppAction::ScheduledSendCancelled { scheduled_id }])
                    .await;
            }
            Err(()) => self.emit_failure(
                request_id,
                CoreFailure::TimelineOperationFailed {
                    kind: TimelineFailureKind::Sdk,
                },
            ),
        }
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "actor message handler: parameters are the destructured message fields"
    )]
    pub(super) async fn handle_reschedule_server_delayed_send(
        &self,
        request_id: RequestId,
        scheduled_id: String,
        room_id: String,
        thread_root_event_id: Option<String>,
        document: ComposerDocument,
        delay_id: String,
        send_at_ms: u64,
        formatting_options: koushi_state::ComposerFormattingOptions,
    ) {
        let Some(session) = &self.session else {
            self.emit_failure(request_id, CoreFailure::SessionRequired);
            return;
        };
        let (_, encryption) = match admit_secure_backup_user_content(session, &room_id).await {
            Ok(admitted) => admitted,
            Err(kind) => {
                self.emit_failure(request_id, CoreFailure::TimelineOperationFailed { kind });
                return;
            }
        };

        if self
            .update_server_delayed_event(
                session,
                delay_id,
                matrix_sdk::ruma::api::client::delayed_events::update_delayed_event::UpdateAction::Cancel,
            )
            .await
            .is_err()
        {
            self.emit_failure(
                request_id,
                CoreFailure::TimelineOperationFailed {
                    kind: TimelineFailureKind::Sdk,
                },
            );
            return;
        }

        if encryption == AuthoritativeRoomEncryption::Encrypted {
            let body = document.plain_body();
            self.send_actions(vec![
                AppAction::ScheduledSendCapabilityChanged {
                    capability: ScheduledSendCapability::LocalFallback,
                },
                AppAction::ScheduledSendRescheduled {
                    scheduled_id,
                    body,
                    document: Some(document),
                    send_at_ms,
                    handle: ScheduledSendHandle::Local,
                },
            ])
            .await;
            return;
        }

        let body = document.plain_body();
        match self
            .send_server_delayed_message(
                session,
                &room_id,
                thread_root_event_id.as_deref(),
                &document,
                send_at_ms,
                formatting_options,
            )
            .await
        {
            Ok(delay_id) => {
                self.send_actions(vec![AppAction::ScheduledSendRescheduled {
                    scheduled_id,
                    body,
                    document: Some(document),
                    send_at_ms,
                    handle: ScheduledSendHandle::Server { delay_id },
                }])
                .await;
            }
            Err(()) => {
                self.send_actions(vec![
                    AppAction::ScheduledSendCapabilityChanged {
                        capability: ScheduledSendCapability::LocalFallback,
                    },
                    AppAction::ScheduledSendRescheduled {
                        scheduled_id,
                        body,
                        document: Some(document),
                        send_at_ms,
                        handle: ScheduledSendHandle::Local,
                    },
                ])
                .await;
            }
        }
    }

    async fn send_server_delayed_message(
        &self,
        session: &MatrixClientSession,
        room_id: &str,
        thread_root_event_id: Option<&str>,
        document: &ComposerDocument,
        send_at_ms: u64,
        formatting_options: koushi_state::ComposerFormattingOptions,
    ) -> Result<String, ()> {
        use matrix_sdk::ruma::TransactionId;
        use matrix_sdk::ruma::api::client::delayed_events::{
            DelayParameters, delayed_message_event,
        };

        let room_id = matrix_sdk::ruma::RoomId::parse(room_id).map_err(|_| ())?;
        let content =
            build_scheduled_message_content(document, thread_root_event_id, formatting_options)
                .map_err(|_| ())?;
        let request = delayed_message_event::msc4140::Request::new(
            room_id,
            TransactionId::new(),
            DelayParameters::Timeout {
                timeout: crate::scheduled_send::server_delay_timeout(
                    send_at_ms,
                    crate::time::current_epoch_ms(),
                ),
            },
            &content,
        )
        .map_err(|_| ())?;

        session
            .client()
            .send(request)
            .await
            .map(|response| response.delay_id)
            .map_err(|_| ())
    }

    async fn update_server_delayed_event(
        &self,
        session: &MatrixClientSession,
        delay_id: String,
        action: matrix_sdk::ruma::api::client::delayed_events::update_delayed_event::UpdateAction,
    ) -> Result<(), ()> {
        let request =
            matrix_sdk::ruma::api::client::delayed_events::update_delayed_event::msc4140_v1::Request::new(
                delay_id, action,
            );
        session
            .client()
            .send(request)
            .await
            .map(|_| ())
            .map_err(|_| ())
    }
}

#[cfg(test)]
mod tests;
