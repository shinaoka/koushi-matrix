//! `scheduled_send` ownership for AccountActor.
//!
//! Scheduled content reads the live `AppState` snapshot at build time, so a
//! pack change between scheduling and dispatch is reflected in the delivery.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use koushi_protocol::SessionKeyId;
use koushi_sdk::MatrixClientSession;
use koushi_state::{
    AppAction, ComposerDraftRevision, ScheduledSendCapability, ScheduledSendHandle,
    ScheduledSendItem,
};
use tokio::sync::mpsc;

use crate::composer_draft_lifecycle::ForwardedComposerDraftPermit;
use crate::timeline::composer::build_room_message_content_from_composer_document_with_packs;
use koushi_protocol::failure::{CoreFailure, TimelineFailureKind};
use koushi_protocol::ids::RequestId;

use super::actor::{AccountActor, AccountMessage};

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
    document: koushi_state::ComposerDocument,
    thread_root_event_id: Option<&str>,
    formatting_options: koushi_state::ComposerFormattingOptions,
    image_packs: &koushi_state::ImagePacksState,
    room_id: &str,
) -> Result<matrix_sdk::ruma::events::room::message::RoomMessageEventContent, TimelineFailureKind> {
    use matrix_sdk::ruma::events::{relation::Thread, room::message::Relation};

    // #1348 / #2473 / #2560: scheduled content is admitted from the composer's
    // own document and formatting options (math mode, formatted_body,
    // m.mentions, custom emoji shortcodes), identically to an immediate send.
    let mut content = build_room_message_content_from_composer_document_with_packs(
        document,
        formatting_options,
        Some(image_packs),
        Some(room_id),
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

/// #2491: the actor-owned snapshot a delivery check reads. The task never
/// borrows the AccountActor loop, so a slow HTTP request or a crowded timeline
/// manager mailbox cannot stall account-level messages.
struct ServerDeliveryCheck {
    session: Arc<MatrixClientSession>,
    timeline_manager: mpsc::Sender<crate::timeline::TimelineMessage>,
    account_key: koushi_protocol::ids::AccountKey,
    #[cfg(test)]
    timeline_shown_events_for_testing: Option<std::collections::HashSet<String>>,
    #[cfg(test)]
    timeline_shown_delayed_events_for_testing: Option<std::collections::HashSet<String>>,
}

/// #2491: an actor-owned delivery-check task and the item it checks. Aborting
/// the task drops its completion message, so the owner keeps the identifiers
/// needed to release the item's in-flight check marker itself.
pub(crate) struct ServerScheduledSendCheckTask {
    scheduled_id: String,
    delay_id: String,
    task: crate::executor::JoinHandle<()>,
}

/// #2524: the result of validating a server delayed-send handle against the
/// current async projection and the retired-handle fence.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ServerDelayValidation {
    /// The handle matches the projected item and has not been retired.
    Valid,
    /// A cancel for this handle already succeeded and awaits projection.
    DuplicateCancel,
    /// The item or handle is absent from the projection, or a reschedule has
    /// already retired this handle while its replacement is in flight.
    StaleOrUnknown,
}

/// #2524: a server delayed-event handle whose mutation the homeserver
/// acknowledged but whose result has not reached the async projection yet.
/// Keyed by `scheduled_id` in `AccountActor::retired_scheduled_send_delays`.
pub(super) struct RetiredScheduledSendDelay {
    pub(super) delay_id: String,
    pub(super) state: RetiredScheduledSendDelayState,
}

/// #2524: which mutation retired a server delayed-event handle.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum RetiredScheduledSendDelayState {
    /// Cancel succeeded; the item is awaiting removal from the projection.
    Cancelled,
    /// Reschedule cancelled this handle and is sending its replacement; the
    /// item is awaiting the handle update in the projection.
    ResendInFlight,
}

/// #2491: bound one delivery check by the total check timeout. A check that
/// does not finish in time reads as `None`, which defers like a check that
/// could not consult the homeserver.
async fn bounded_server_send_check<F>(check: F) -> Option<crate::scheduled_send::ServerSendOutcome>
where
    F: Future<Output = Option<crate::scheduled_send::ServerSendOutcome>>,
{
    crate::executor::timeout(
        crate::scheduled_send::SERVER_SCHEDULED_SEND_CHECK_TIMEOUT,
        check,
    )
    .await
    .ok()
    .flatten()
}

fn server_send_check_action(
    scheduled_id: String,
    delay_id: String,
    outcome: Option<crate::scheduled_send::ServerSendOutcome>,
) -> AppAction {
    use crate::scheduled_send::ServerSendOutcome;

    match outcome {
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
    }
}

impl ServerDeliveryCheck {
    /// Queries `GET /delayed_events` and falls back to
    /// `GET /delayed_events/{delay_id}` when the entry is absent or the bulk
    /// listing fails; returns `None` when neither endpoint can be read. An
    /// entry finalised as sent without error retires as `Delivered` only when
    /// its `event_id` is visible in the room/thread timeline projection; an
    /// entry absent from both endpoints after a readable bulk listing retires
    /// as `Delivered` only when the room/thread timeline projection shows a
    /// self-authored event tagged with
    /// `unsigned.org.matrix.msc4140.delay_id == delay_id`; an error-free
    /// finalised cancel returns `CancelledElsewhere`. Otherwise the check
    /// defers.
    async fn server_delayed_event_outcome(
        &self,
        room_id: &str,
        thread_root_event_id: Option<&str>,
        delay_id: &str,
    ) -> Option<crate::scheduled_send::ServerSendOutcome> {
        use crate::scheduled_send::{
            DelayedEventListing, GetSingleDelayedEventRequest, classify_delayed_event,
            classify_single_delayed_event,
        };
        use matrix_sdk::ruma::api::client::delayed_events::get_all_delayed_events;

        let bulk_response = self
            .session
            .client()
            .send(get_all_delayed_events::msc4140::Request::new())
            .await
            .ok();
        let bulk_answered = bulk_response.is_some();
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
                // per-delay lookup when absent or when the bulk listing fails.
                // If the per-delay lookup also has no record after a readable bulk
                // listing, classify as `Absent` so delivery can still retire when
                // the room/thread timeline shows a self-authored event tagged with
                // `unsigned.org.matrix.msc4140.delay_id`, and defer otherwise.
                match self
                    .session
                    .client()
                    .send(GetSingleDelayedEventRequest::new(delay_id.to_owned()))
                    .await
                {
                    Ok(single) => classify_single_delayed_event(&single.delayed_event, delay_id),
                    Err(_) if bulk_answered => DelayedEventListing::Absent,
                    Err(_) => return None,
                }
            }
        };
        let event_visible = match &listing {
            DelayedEventListing::Sent { room_id, event_id } => {
                self.timeline_shows_event(room_id, thread_root_event_id, event_id)
                    .await
            }
            DelayedEventListing::Absent => {
                self.timeline_shows_delayed_event(room_id, thread_root_event_id, delay_id)
                    .await
            }
            DelayedEventListing::NotRetirable | DelayedEventListing::CancelledElsewhere => false,
        };
        Some(crate::scheduled_send::server_send_outcome(
            &listing,
            event_visible,
        ))
    }

    /// Whether the active account's room (or matching thread) timeline
    /// projection shows `event_id` (the same lookup the reply-quote navigation
    /// uses, #1981). A timeline that is not retained, or that does not answer
    /// in time, reads as absent. Intended: a sent item in a room that was never
    /// opened stays pending on the 10 s recheck until its timeline is retained;
    /// this is not a bug.
    async fn timeline_shows_event(
        &self,
        room_id: &str,
        thread_root_event_id: Option<&str>,
        event_id: &str,
    ) -> bool {
        #[cfg(test)]
        if let Some(shown) = &self.timeline_shown_events_for_testing {
            return shown.contains(event_id);
        }
        let room_key = koushi_protocol::ids::TimelineKey {
            account_key: self.account_key.clone(),
            kind: koushi_protocol::ids::TimelineKind::Room {
                room_id: room_id.to_owned(),
            },
        };
        if self.timeline_key_shows_event(room_key, event_id).await {
            return true;
        }
        let Some(root_event_id) = thread_root_event_id else {
            return false;
        };
        let thread_key = koushi_protocol::ids::TimelineKey {
            account_key: self.account_key.clone(),
            kind: koushi_protocol::ids::TimelineKind::Thread {
                room_id: room_id.to_owned(),
                root_event_id: root_event_id.to_owned(),
            },
        };
        self.timeline_key_shows_event(thread_key, event_id).await
    }

    async fn timeline_key_shows_event(
        &self,
        key: koushi_protocol::ids::TimelineKey,
        event_id: &str,
    ) -> bool {
        let (response_tx, response_rx) = tokio::sync::oneshot::channel();
        let query = async {
            if self
                .timeline_manager
                .send(crate::timeline::TimelineMessage::TimelineShowsEvent {
                    key,
                    event_id: event_id.to_owned(),
                    response: response_tx,
                })
                .await
                .is_err()
            {
                return false;
            }
            response_rx.await.unwrap_or(false)
        };
        crate::executor::timeout(
            crate::scheduled_send::SERVER_SCHEDULED_SEND_TIMELINE_QUERY_TIMEOUT,
            query,
        )
        .await
        .unwrap_or(false)
    }

    /// #1634: whether the active account's room (or matching thread) timeline
    /// projection displays a self-authored event tagged with
    /// `unsigned.org.matrix.msc4140.delay_id == delay_id`.
    async fn timeline_shows_delayed_event(
        &self,
        room_id: &str,
        thread_root_event_id: Option<&str>,
        delay_id: &str,
    ) -> bool {
        #[cfg(test)]
        if let Some(shown) = &self.timeline_shown_delayed_events_for_testing {
            return shown.contains(delay_id);
        }
        let room_key = koushi_protocol::ids::TimelineKey {
            account_key: self.account_key.clone(),
            kind: koushi_protocol::ids::TimelineKind::Room {
                room_id: room_id.to_owned(),
            },
        };
        if self
            .timeline_key_shows_delayed_event(room_key, delay_id)
            .await
        {
            return true;
        }
        let Some(root_event_id) = thread_root_event_id else {
            return false;
        };
        let thread_key = koushi_protocol::ids::TimelineKey {
            account_key: self.account_key.clone(),
            kind: koushi_protocol::ids::TimelineKind::Thread {
                room_id: room_id.to_owned(),
                root_event_id: root_event_id.to_owned(),
            },
        };
        self.timeline_key_shows_delayed_event(thread_key, delay_id)
            .await
    }

    async fn timeline_key_shows_delayed_event(
        &self,
        key: koushi_protocol::ids::TimelineKey,
        delay_id: &str,
    ) -> bool {
        let (response_tx, response_rx) = tokio::sync::oneshot::channel();
        let query = async {
            if self
                .timeline_manager
                .send(
                    crate::timeline::TimelineMessage::TimelineShowsDelayedEvent {
                        key,
                        delay_id: delay_id.to_owned(),
                        response: response_tx,
                    },
                )
                .await
                .is_err()
            {
                return false;
            }
            response_rx.await.unwrap_or(false)
        };
        crate::executor::timeout(
            crate::scheduled_send::SERVER_SCHEDULED_SEND_TIMELINE_QUERY_TIMEOUT,
            query,
        )
        .await
        .unwrap_or(false)
    }
}

impl AccountActor {
    #[expect(
        clippy::too_many_arguments,
        reason = "actor message handler: parameters are the destructured message fields"
    )]
    pub(super) fn box_schedule_server_delayed_send(
        &self,
        request_id: RequestId,
        expected_account: SessionKeyId,
        scheduled_id: String,
        room_id: String,
        thread_root_event_id: Option<String>,
        document: koushi_state::ComposerDocument,
        send_at_ms: u64,
        draft_revision: ComposerDraftRevision,
        composer_permit: ForwardedComposerDraftPermit,
        formatting_options: koushi_state::ComposerFormattingOptions,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        Box::pin(self.handle_schedule_server_delayed_send(
            request_id,
            expected_account,
            scheduled_id,
            room_id,
            thread_root_event_id,
            document,
            send_at_ms,
            draft_revision,
            composer_permit,
            formatting_options,
        ))
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "actor message handler: parameters are the destructured message fields"
    )]
    async fn handle_schedule_server_delayed_send(
        &self,
        request_id: RequestId,
        expected_account: SessionKeyId,
        scheduled_id: String,
        room_id: String,
        thread_root_event_id: Option<String>,
        document: koushi_state::ComposerDocument,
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

        let body = document.plain_body();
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
                    document.clone(),
                    send_at_ms,
                    formatting_options,
                )
                .await
        {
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
    pub(super) fn box_dispatch_local_scheduled_send(
        &self,
        request_id: RequestId,
        origin_session_key: SessionKeyId,
        scheduled_id: String,
        room_id: String,
        thread_root_event_id: Option<String>,
        document: koushi_state::ComposerDocument,
        formatting_options: koushi_state::ComposerFormattingOptions,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        Box::pin(self.handle_dispatch_local_scheduled_send(
            request_id,
            origin_session_key,
            scheduled_id,
            room_id,
            thread_root_event_id,
            document,
            formatting_options,
        ))
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "actor message handler: parameters are the destructured message fields"
    )]
    async fn handle_dispatch_local_scheduled_send(
        &self,
        request_id: RequestId,
        origin_session_key: SessionKeyId,
        scheduled_id: String,
        room_id: String,
        thread_root_event_id: Option<String>,
        document: koushi_state::ComposerDocument,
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
        let content = {
            let snapshot = self.snapshot_rx.borrow();
            build_scheduled_message_content(
                document,
                thread_root_event_id.as_deref(),
                formatting_options,
                &snapshot.state.image_packs,
                room.room_id().as_str(),
            )
        };
        let content = match content {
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

    /// #1973 / #2337 / #2460: the homeserver fires a server-handle item itself,
    /// so Core only confirms delivery. It queries the bulk delayed-event
    /// listing (`GET /delayed_events`) and falls back to the per-delay endpoint
    /// (`GET /delayed_events/{delay_id}`) when the entry is absent or the bulk
    /// listing fails. A sent item retires as `ScheduledSendServerDelivered`
    /// only when delivery is confirmed in the room/thread timeline: either the
    /// bulk listing or per-delay lookup reports `delay_id` finalised without
    /// error with an `event_id` AND that id is visible in the timeline, or the
    /// entry is absent from both endpoints after a readable bulk listing AND
    /// the timeline shows a self-authored delivered event tagged with
    /// `unsigned.org.matrix.msc4140.delay_id == delay_id`. An error-free
    /// finalised cancel from another device retires into
    /// `ScheduledSendServerCancelledElsewhere`, never a delivery. Otherwise
    /// (still scheduled, finalised with an error, absent without timeline
    /// evidence, not yet visible, or neither endpoint readable) the check is
    /// deferred. Nothing is sent here.
    ///
    /// #2491: the HTTP and timeline work runs in an actor-owned task bounded by
    /// one total timeout (and each timeline query by its own send+response
    /// timeout), then reports back through the mailbox. The AccountActor loop
    /// stays free for unrelated account messages while the check is in flight.
    pub(super) fn handle_check_server_scheduled_send(
        &mut self,
        origin_session_key: SessionKeyId,
        scheduled_id: String,
        room_id: String,
        thread_root_event_id: Option<String>,
        delay_id: String,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        Box::pin(async move {
            let Some(session) = self.session.clone().filter(|_| {
                scheduled_dispatch_targets_active_session(
                    self.session_key_id.as_ref(),
                    &origin_session_key,
                )
            }) else {
                let action = server_send_check_action(scheduled_id, delay_id, None);
                self.send_actions(vec![action]).await;
                return;
            };
            let account_key = koushi_protocol::ids::AccountKey(session.info.user_id.clone());
            let timeline_manager = self.timeline_manager.sender();
            let completion_tx = self.self_tx.clone();
            #[cfg(test)]
            let timeline_shown_events_for_testing = self.timeline_shown_events_for_testing.clone();
            #[cfg(test)]
            let timeline_shown_delayed_events_for_testing =
                self.timeline_shown_delayed_events_for_testing.clone();
            self.server_scheduled_send_check_tasks
                .retain(|check| !check.task.is_finished());
            let task_scheduled_id = scheduled_id.clone();
            let task_delay_id = delay_id.clone();
            let task = crate::executor::spawn(async move {
                #[cfg(test)]
                if task_scheduled_id == "scheduled-panic" {
                    panic!("delivery check task panicked (test hook)");
                }
                let check = ServerDeliveryCheck {
                    session,
                    timeline_manager,
                    account_key,
                    #[cfg(test)]
                    timeline_shown_events_for_testing,
                    #[cfg(test)]
                    timeline_shown_delayed_events_for_testing,
                };
                // Box the delivery-check future so the spawned task's own
                // state stays small (Rust stack budget).
                let outcome = Box::pin(bounded_server_send_check(
                    check.server_delayed_event_outcome(
                        &room_id,
                        thread_root_event_id.as_deref(),
                        &task_delay_id,
                    ),
                ))
                .await;
                let _ = completion_tx
                    .send(AccountMessage::ServerScheduledSendCheckFinished {
                        origin_session_key,
                        scheduled_id: task_scheduled_id,
                        delay_id: task_delay_id,
                        outcome,
                    })
                    .await;
            });
            self.server_scheduled_send_check_tasks
                .push(ServerScheduledSendCheckTask {
                    scheduled_id,
                    delay_id,
                    task,
                });
        })
    }

    /// #2491: reduce a delivery-check outcome only when the task's originating
    /// session is still the active one; a retired session reads as deferred,
    /// exactly like a check that could not consult the homeserver.
    pub(super) async fn handle_server_scheduled_send_check_finished(
        &self,
        origin_session_key: SessionKeyId,
        scheduled_id: String,
        delay_id: String,
        outcome: Option<crate::scheduled_send::ServerSendOutcome>,
    ) {
        let outcome = if self.session.is_some()
            && scheduled_dispatch_targets_active_session(
                self.session_key_id.as_ref(),
                &origin_session_key,
            ) {
            outcome
        } else {
            None
        };
        let action = server_send_check_action(scheduled_id, delay_id, outcome);
        self.send_actions(vec![action]).await;
    }

    /// #2491: the actor owns every delivery-check task; session teardown and
    /// shutdown abort and settle them before child actors stop. A task that
    /// was cancelled before it reported never reaches
    /// `ServerScheduledSendCheckFinished`, so its item is released here with
    /// the same deferred outcome; otherwise the item would keep its in-flight
    /// check marker and never be checked again while the store is retained.
    /// A task that panicked never reports either, so any join error releases.
    /// A task that had already finished has queued its own completion, and its
    /// `Ok` join is left alone: releasing it would double-complete the item.
    pub(super) async fn abort_server_scheduled_send_checks(&mut self) {
        let checks: Vec<_> = self.server_scheduled_send_check_tasks.drain(..).collect();
        let mut released = Vec::new();
        for check in checks {
            check.task.abort();
            if Box::pin(check.task).await.is_err() {
                released.push(server_send_check_action(
                    check.scheduled_id,
                    check.delay_id,
                    None,
                ));
            }
        }
        if !released.is_empty() {
            self.send_actions(released).await;
        }
    }

    // #2524: the mailbox serializes server mutations, but their results are
    // projected asynchronously, so each retired handle stays fenced until the
    // snapshot catches up. Validation intentionally reads the async projection
    // (`snapshot_rx`) instead of an actor-owned in-flight record: AppActor owns
    // the reducer state, and a parallel pending-mutation model here would
    // duplicate it. This trade-off is accepted because a lagging projection
    // can only keep a retired handle fenced longer (failing closed as
    // InvalidSendState); it never lets a stale handle through. Entries are
    // pruned once the projection reflects the retired handle (item removed or
    // handle replaced).
    fn validate_server_delay(
        &mut self,
        scheduled_id: &str,
        delay_id: &str,
    ) -> ServerDelayValidation {
        let snapshot = self.snapshot_rx.borrow();
        let items = &snapshot.state.scheduled_sends.items;
        let matches_handle = |id: &str, expected: &str| {
            matches!(items.get(id).map(|item| &item.handle),
                Some(ScheduledSendHandle::Server { delay_id }) if delay_id == expected)
        };
        self.retired_scheduled_send_delays
            .retain(|id, retired| matches_handle(id, &retired.delay_id));
        if !items.contains_key(scheduled_id) {
            return ServerDelayValidation::StaleOrUnknown;
        }
        if !matches_handle(scheduled_id, delay_id) {
            return ServerDelayValidation::StaleOrUnknown;
        }
        match self.retired_scheduled_send_delays.get(scheduled_id) {
            Some(retired) if retired.state == RetiredScheduledSendDelayState::Cancelled => {
                ServerDelayValidation::DuplicateCancel
            }
            Some(_) => ServerDelayValidation::StaleOrUnknown,
            None => ServerDelayValidation::Valid,
        }
    }

    pub(super) fn handle_cancel_server_delayed_send(
        &mut self,
        request_id: RequestId,
        origin_session_key: SessionKeyId,
        scheduled_id: String,
        delay_id: String,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        Box::pin(async move {
            if !scheduled_dispatch_targets_active_session(
                self.session_key_id.as_ref(),
                &origin_session_key,
            ) {
                self.emit_failure(request_id, CoreFailure::SessionRequired);
                return;
            }
            let Some(session) = self.session.clone() else {
                self.emit_failure(request_id, CoreFailure::SessionRequired);
                return;
            };
            match self.validate_server_delay(&scheduled_id, &delay_id) {
                ServerDelayValidation::Valid => {}
                // #2524: a duplicate cancel before the projection removes the
                // item, an absent/stale handle, and a reschedule whose resend
                // is still in flight all resolve identically to
                // InvalidSendState on the cancel and reschedule paths; the
                // first mutation already answered, and operating on a retired
                // handle is not valid.
                ServerDelayValidation::DuplicateCancel | ServerDelayValidation::StaleOrUnknown => {
                    self.emit_failure(
                        request_id,
                        CoreFailure::TimelineOperationFailed {
                            kind: TimelineFailureKind::InvalidSendState,
                        },
                    );
                    return;
                }
            }

            match self
                .update_server_delayed_event(
                    &session,
                    delay_id.clone(),
                    matrix_sdk::ruma::api::client::delayed_events::update_delayed_event::UpdateAction::Cancel,
                )
                .await
            {
                Ok(()) => {
                    self.retired_scheduled_send_delays.insert(
                        scheduled_id.clone(),
                        RetiredScheduledSendDelay {
                            delay_id: delay_id.clone(),
                            state: RetiredScheduledSendDelayState::Cancelled,
                        },
                    );
                    self.send_actions(vec![AppAction::ScheduledSendCancelled {
                        scheduled_id,
                        delay_id: Some(delay_id),
                    }])
                    .await;
                }
                Err(()) => self.emit_failure(
                    request_id,
                    CoreFailure::TimelineOperationFailed {
                        kind: TimelineFailureKind::Sdk,
                    },
                ),
            }
        })
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "actor message handler: parameters are the destructured message fields"
    )]
    pub(super) fn box_reschedule_server_delayed_send(
        &mut self,
        request_id: RequestId,
        origin_session_key: SessionKeyId,
        scheduled_id: String,
        room_id: String,
        thread_root_event_id: Option<String>,
        document: koushi_state::ComposerDocument,
        delay_id: String,
        send_at_ms: u64,
        formatting_options: koushi_state::ComposerFormattingOptions,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        Box::pin(self.handle_reschedule_server_delayed_send(
            request_id,
            origin_session_key,
            scheduled_id,
            room_id,
            thread_root_event_id,
            document,
            delay_id,
            send_at_ms,
            formatting_options,
        ))
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "actor message handler: parameters are the destructured message fields"
    )]
    async fn handle_reschedule_server_delayed_send(
        &mut self,
        request_id: RequestId,
        origin_session_key: SessionKeyId,
        scheduled_id: String,
        room_id: String,
        thread_root_event_id: Option<String>,
        document: koushi_state::ComposerDocument,
        delay_id: String,
        send_at_ms: u64,
        formatting_options: koushi_state::ComposerFormattingOptions,
    ) {
        if !scheduled_dispatch_targets_active_session(
            self.session_key_id.as_ref(),
            &origin_session_key,
        ) {
            self.emit_failure(request_id, CoreFailure::SessionRequired);
            return;
        }
        let Some(session) = self.session.clone() else {
            self.emit_failure(request_id, CoreFailure::SessionRequired);
            return;
        };
        if self.validate_server_delay(&scheduled_id, &delay_id) != ServerDelayValidation::Valid {
            self.emit_failure(
                request_id,
                CoreFailure::TimelineOperationFailed {
                    kind: TimelineFailureKind::InvalidSendState,
                },
            );
            return;
        }
        let (_, encryption) = match admit_secure_backup_user_content(&session, &room_id).await {
            Ok(admitted) => admitted,
            Err(kind) => {
                self.emit_failure(request_id, CoreFailure::TimelineOperationFailed { kind });
                return;
            }
        };

        if self
            .update_server_delayed_event(
                &session,
                delay_id.clone(),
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

        self.retired_scheduled_send_delays.insert(
            scheduled_id.clone(),
            RetiredScheduledSendDelay {
                delay_id: delay_id.clone(),
                state: RetiredScheduledSendDelayState::ResendInFlight,
            },
        );
        let body = document.plain_body();
        if encryption == AuthoritativeRoomEncryption::Encrypted {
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

        match self
            .send_server_delayed_message(
                &session,
                &room_id,
                thread_root_event_id.as_deref(),
                document.clone(),
                send_at_ms,
                formatting_options,
            )
            .await
        {
            Ok(new_delay_id) => {
                if new_delay_id == delay_id {
                    self.retired_scheduled_send_delays.remove(&scheduled_id);
                }
                self.send_actions(vec![AppAction::ScheduledSendRescheduled {
                    scheduled_id,
                    body,
                    document: Some(document),
                    send_at_ms,
                    handle: ScheduledSendHandle::Server {
                        delay_id: new_delay_id,
                    },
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
        document: koushi_state::ComposerDocument,
        send_at_ms: u64,
        formatting_options: koushi_state::ComposerFormattingOptions,
    ) -> Result<String, ()> {
        use matrix_sdk::ruma::TransactionId;
        use matrix_sdk::ruma::api::client::delayed_events::{
            DelayParameters, delayed_message_event,
        };

        let room_id = matrix_sdk::ruma::RoomId::parse(room_id).map_err(|_| ())?;
        let content = {
            let snapshot = self.snapshot_rx.borrow();
            build_scheduled_message_content(
                document,
                thread_root_event_id,
                formatting_options,
                &snapshot.state.image_packs,
                room_id.as_str(),
            )
        }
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
