use super::{
    super::{
        diagnostics::{trace_timeline_actor_operation, trace_timeline_actor_scan},
        item_projection::{
            classify_reaction_error, edit_target_msgtype, edited_document_content_for_edit_target,
            mention_counts_for_edit, mention_summary_for_message_type,
            msgtype_carries_editable_caption, sdk_item_to_timeline_item,
            trace_message_edit_lifecycle, trace_message_edit_target, validate_redact_reaction,
            validate_send_reaction,
        },
        navigation::TimelineActorGenerationGate,
    },
    Mutation,
};
use crate::{
    account_work::{AccountWorkKind, AccountWorkScheduler},
    event_projection::message_source_for_timeline_item,
};
use koushi_protocol::{
    event::TimelineEvent,
    failure::TimelineFailureKind,
    ids::{RequestId, TimelineKey},
};
use koushi_state::{
    CatalogLocale, PollKind, PollSelectionEvent, PollStartInput, PollVoteValidationError,
    TimelinePoll, poll_ended_fallback_text, validate_poll_start, validate_poll_vote,
};
use matrix_sdk::ruma::events::{
    AnyMessageLikeEventContent,
    poll::{
        start::PollKind as RumaPollKind,
        unstable_end::UnstablePollEndEventContent,
        unstable_response::UnstablePollResponseEventContent,
        unstable_start::{
            NewUnstablePollStartEventContent, UnstablePollAnswer, UnstablePollAnswers,
            UnstablePollStartContentBlock,
        },
    },
    room::message::RoomMessageEventContent,
};
use matrix_sdk_ui::timeline::{Timeline, TimelineEventItemId, TimelineItemKind};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Instant,
};

pub(in crate::timeline) type SentEventTransactions =
    Arc<Mutex<HashMap<String, matrix_sdk::ruma::OwnedTransactionId>>>;
/// #2519: poll event id -> last Rust-reduced poll projection carrying the
/// pending (dispatched, not yet confirmed) multi-select selection.
pub(in crate::timeline) type PollSelections = Arc<Mutex<HashMap<String, TimelinePoll>>>;
#[derive(Clone)]
pub(in crate::timeline) struct MutationContext {
    pub key: TimelineKey,
    pub generation: u64,
    pub gate: Arc<TimelineActorGenerationGate>,
    pub timeline: Arc<Timeline>,
    pub account_work: AccountWorkScheduler,
    pub sent_event_txns: SentEventTransactions,
    pub poll_selections: PollSelections,
}
impl MutationContext {
    pub fn is_current(&self) -> bool {
        self.gate.try_acquire(&self.key, self.generation).is_some()
    }
    pub async fn execute(
        &self,
        request_id: RequestId,
        mutation: Mutation,
    ) -> Result<Option<TimelineEvent>, TimelineFailureKind> {
        if !self.is_current() {
            return Err(TimelineFailureKind::NotSubscribed);
        }
        match mutation {
            Mutation::Edit {
                event_id,
                document,
                formatting,
            } => {
                let candidates = self.item_ids(&event_id);
                if candidates.is_empty() {
                    return Err(TimelineFailureKind::Sdk);
                }
                let items = self.timeline.items().await;
                for item_id in candidates {
                    let target = edit_target_msgtype(&items, &item_id);
                    let target_kind = if target.is_some_and(msgtype_carries_editable_caption) {
                        "media_caption"
                    } else {
                        "text"
                    };
                    let original = mention_summary_for_message_type(target);
                    let original_count = original.0.len() + usize::from(original.1);
                    trace_message_edit_lifecycle(
                        "opened",
                        target_kind,
                        original_count,
                        0,
                        None,
                        None,
                    );
                    let content =
                        edited_document_content_for_edit_target(target, &document, formatting);
                    trace_message_edit_target(target, &content);
                    let (final_count, revision_count) = mention_counts_for_edit(target, &content);
                    trace_message_edit_lifecycle(
                        "submitted",
                        target_kind,
                        original_count,
                        final_count,
                        Some(revision_count),
                        None,
                    );
                    let result = self.timeline.edit(&item_id, content).await;
                    if matches!(
                        result,
                        Err(matrix_sdk_ui::timeline::Error::EventNotInTimeline(_))
                    ) {
                        continue;
                    }
                    trace_message_edit_lifecycle(
                        "settled",
                        target_kind,
                        original_count,
                        final_count,
                        Some(revision_count),
                        Some(if result.is_ok() { "success" } else { "failed" }),
                    );
                    return result.map(|_| None).map_err(|_| TimelineFailureKind::Sdk);
                }
                Err(TimelineFailureKind::Sdk)
            }
            Mutation::Redact { event_id } => {
                let _interactive = self
                    .account_work
                    .begin_interactive(AccountWorkKind::MessageSend);
                for item_id in self.item_ids(&event_id) {
                    match self.timeline.redact(&item_id, None).await {
                        Err(matrix_sdk_ui::timeline::Error::EventNotInTimeline(_)) => continue,
                        result => {
                            return result.map(|_| None).map_err(|_| TimelineFailureKind::Sdk);
                        }
                    }
                }
                Err(TimelineFailureKind::Sdk)
            }
            Mutation::AddReaction {
                event_id,
                reaction_key,
            } => self
                .reaction(request_id, &event_id, &reaction_key, None)
                .await
                .map(|()| None),
            Mutation::RemoveReaction {
                event_id,
                reaction_key,
                reaction_event_id,
            } => self
                .reaction(
                    request_id,
                    &event_id,
                    &reaction_key,
                    Some(&reaction_event_id),
                )
                .await
                .map(|()| None),
            Mutation::StartPoll {
                question,
                options,
                kind,
                max_selections,
            } => Box::pin(self.start_poll(request_id, question, options, kind, max_selections))
                .await
                .map(Some),
            Mutation::CastVote {
                poll_event_id,
                option_ids,
            } => Box::pin(self.cast_vote(request_id, &poll_event_id, option_ids))
                .await
                .map(Some),
            Mutation::TogglePollOption {
                poll_event_id,
                option_id,
            } => Box::pin(self.toggle_poll_option(request_id, &poll_event_id, option_id)).await,
            Mutation::EndPoll {
                poll_event_id,
                locale,
            } => Box::pin(self.end_poll(request_id, &poll_event_id, locale))
                .await
                .map(Some),
            Mutation::Forward {
                source_event_id,
                destination_room_id,
                transaction_id,
            } => Box::pin(self.forward_message(
                request_id,
                &source_event_id,
                destination_room_id,
                transaction_id,
            ))
            .await
            .map(Some),
            #[cfg(test)]
            Mutation::Synthetic { future, .. } => future.await.map(|()| None),
        }
    }
    fn item_ids(&self, event_id: &str) -> Vec<TimelineEventItemId> {
        let mut ids = Vec::with_capacity(2);
        if let Ok(event) = matrix_sdk::ruma::EventId::parse(event_id) {
            ids.push(TimelineEventItemId::EventId(event));
        }
        if let Some(txn) = self
            .sent_event_txns
            .lock()
            .expect("sent event transactions")
            .get(event_id)
        {
            ids.push(TimelineEventItemId::TransactionId(txn.clone()));
        }
        ids
    }
    async fn reaction(
        &self,
        request_id: RequestId,
        event_id: &str,
        key: &str,
        removal: Option<&str>,
    ) -> Result<(), TimelineFailureKind> {
        let started = Instant::now();
        let kind = if removal.is_some() {
            "redact_reaction"
        } else {
            "send_reaction"
        };
        trace_timeline_actor_operation("actor_start", kind, request_id, &self.key, None, None);
        let result = Box::pin(self.reaction_inner(request_id, event_id, key, removal)).await;
        trace_timeline_actor_operation(
            "actor_finish",
            kind,
            request_id,
            &self.key,
            Some(started.elapsed().as_millis()),
            Some(if result.is_ok() { "success" } else { "failed" }),
        );
        result
    }
    async fn reaction_inner(
        &self,
        request_id: RequestId,
        event_id: &str,
        key: &str,
        removal: Option<&str>,
    ) -> Result<(), TimelineFailureKind> {
        let started = Instant::now();
        let kind = if removal.is_some() {
            "redact_reaction"
        } else {
            "send_reaction"
        };
        if key.trim().is_empty() || removal.is_some_and(|id| id.trim().is_empty()) {
            return Err(TimelineFailureKind::InvalidReactionTarget);
        }
        let event_id = matrix_sdk::ruma::EventId::parse(event_id)
            .map_err(|_| TimelineFailureKind::InvalidReactionTarget)?;
        let items = self.timeline.items().await;
        let target = items.iter().rev().find(|item| matches!(item.kind(), TimelineItemKind::Event(event) if event.event_id() == Some(event_id.as_ref())));
        trace_timeline_actor_scan(
            "target_scan",
            kind,
            request_id,
            &self.key,
            items.len(),
            started.elapsed().as_millis(),
            target.is_some(),
        );
        let target = target.ok_or(TimelineFailureKind::InvalidReactionTarget)?;
        let projected =
            sdk_item_to_timeline_item(&self.key, target, Some(self.timeline.room().own_user_id()));
        let reaction = projected
            .reactions
            .iter()
            .find(|reaction| reaction.key == key);
        let own_id = reaction.and_then(|reaction| reaction.my_reaction_event_id.as_deref());
        match removal {
            Some(removal) => validate_redact_reaction(projected.can_react, own_id, removal)?,
            None => {
                validate_send_reaction(projected.can_react, own_id)?;
                if reaction.is_some_and(|reaction| reaction.reacted_by_me) {
                    return Err(TimelineFailureKind::InvalidReactionState);
                }
            }
        }
        let sdk_started = Instant::now();
        let result = match self
            .timeline
            .toggle_reaction(&TimelineEventItemId::EventId(event_id), key)
            .await
        {
            Ok(added) if added == removal.is_none() => Ok(()),
            Ok(_) => Err(TimelineFailureKind::InvalidReactionState),
            Err(error) => Err(classify_reaction_error(&error)),
        };
        trace_timeline_actor_operation(
            "sdk_done",
            kind,
            request_id,
            &self.key,
            Some(sdk_started.elapsed().as_millis()),
            Some(if result.is_ok() { "success" } else { "failed" }),
        );
        result
    }

    async fn start_poll(
        &self,
        request_id: RequestId,
        question: String,
        options: Vec<String>,
        kind: PollKind,
        max_selections: u8,
    ) -> Result<TimelineEvent, TimelineFailureKind> {
        let validated = validate_poll_start(PollStartInput {
            question,
            options,
            kind,
            max_selections,
        })
        .map_err(|_| TimelineFailureKind::InvalidPollInput)?;

        let answers_vec: Vec<UnstablePollAnswer> = validated
            .options
            .iter()
            .enumerate()
            .map(|(index, text)| UnstablePollAnswer::new(random_poll_answer_id(index), text))
            .collect();
        let poll_answers = UnstablePollAnswers::try_from(answers_vec)
            .map_err(|_| TimelineFailureKind::InvalidPollInput)?;
        let mut block =
            UnstablePollStartContentBlock::new(validated.question.clone(), poll_answers);
        block.kind = match validated.kind {
            PollKind::Disclosed => RumaPollKind::Disclosed,
            PollKind::Undisclosed => RumaPollKind::Undisclosed,
        };
        block.max_selections = validated.max_selections.into();

        let content = AnyMessageLikeEventContent::UnstablePollStart(
            NewUnstablePollStartEventContent::plain_text(validated.fallback_text(), block).into(),
        );
        let _interactive = self
            .account_work
            .begin_interactive(AccountWorkKind::MessageSend);
        let response = self
            .timeline
            .room()
            .send(content)
            .await
            .map_err(classify_poll_send_error)?;
        Ok(TimelineEvent::PollStarted {
            request_id,
            key: self.key.clone(),
            event_id: response.response.event_id.to_string(),
        })
    }

    async fn project_poll(&self, poll_event_id: &str) -> Result<TimelinePoll, TimelineFailureKind> {
        let parsed_event_id = matrix_sdk::ruma::EventId::parse(poll_event_id)
            .map_err(|_| TimelineFailureKind::InvalidPollTarget)?;
        let items = self.timeline.items().await;
        let target = items
            .iter()
            .rev()
            .find(|item| {
                matches!(
                    item.kind(),
                    TimelineItemKind::Event(event) if event.event_id() == Some(parsed_event_id.as_ref())
                )
            })
            .ok_or(TimelineFailureKind::InvalidPollTarget)?;
        sdk_item_to_timeline_item(&self.key, target, Some(self.timeline.room().own_user_id()))
            .poll
            .ok_or(TimelineFailureKind::InvalidPollTarget)
    }

    /// #2519: derive the `CastVote` payload from the Rust-owned pending
    /// selection. The fresh projection inherits the stored pending selection
    /// unless the confirmed own vote changed; a failed or rejected vote
    /// (`VoteFailed`) drops it so the next toggle starts from the confirmed
    /// vote. A toggle the policy ignores (selection limit, empty selection)
    /// sends nothing.
    async fn toggle_poll_option(
        &self,
        request_id: RequestId,
        poll_event_id: &str,
        option_id: String,
    ) -> Result<Option<TimelineEvent>, TimelineFailureKind> {
        let mut poll = self.project_poll(poll_event_id).await?;
        let option_ids = {
            let mut selections = self
                .poll_selections
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(previous) = selections.get(poll_event_id) {
                poll.carry_pending_selection_from(previous);
            }
            let option_ids = poll.reduce_selection(PollSelectionEvent::Toggle { option_id });
            selections.insert(poll_event_id.to_owned(), poll);
            option_ids
        };
        let Some(option_ids) = option_ids else {
            return Ok(None);
        };
        let result = Box::pin(self.cast_vote(request_id, poll_event_id, option_ids)).await;
        if result.is_err()
            && let Some(stored) = self
                .poll_selections
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .get_mut(poll_event_id)
        {
            stored.reduce_selection(PollSelectionEvent::VoteFailed);
        }
        result.map(Some)
    }

    async fn cast_vote(
        &self,
        request_id: RequestId,
        poll_event_id: &str,
        option_ids: Vec<String>,
    ) -> Result<TimelineEvent, TimelineFailureKind> {
        let parsed_event_id = matrix_sdk::ruma::EventId::parse(poll_event_id)
            .map_err(|_| TimelineFailureKind::InvalidPollTarget)?;
        let poll = &self.project_poll(poll_event_id).await?;
        let validated_ids = validate_poll_vote(poll, &option_ids).map_err(|err| match err {
            PollVoteValidationError::PollEnded => TimelineFailureKind::PollAlreadyEnded,
            PollVoteValidationError::NotVotable => TimelineFailureKind::InvalidPollTarget,
            PollVoteValidationError::EmptySelection
            | PollVoteValidationError::UnknownOption
            | PollVoteValidationError::TooManySelections => TimelineFailureKind::InvalidPollInput,
        })?;

        let content = AnyMessageLikeEventContent::UnstablePollResponse(
            UnstablePollResponseEventContent::new(validated_ids, parsed_event_id),
        );
        let _interactive = self
            .account_work
            .begin_interactive(AccountWorkKind::MessageSend);
        let response = self
            .timeline
            .room()
            .send(content)
            .await
            .map_err(classify_poll_send_error)?;
        Ok(TimelineEvent::PollVoteCast {
            request_id,
            key: self.key.clone(),
            poll_event_id: poll_event_id.to_owned(),
            event_id: response.response.event_id.to_string(),
        })
    }

    async fn end_poll(
        &self,
        request_id: RequestId,
        poll_event_id: &str,
        locale: CatalogLocale,
    ) -> Result<TimelineEvent, TimelineFailureKind> {
        let parsed_event_id = matrix_sdk::ruma::EventId::parse(poll_event_id)
            .map_err(|_| TimelineFailureKind::InvalidPollTarget)?;
        let items = self.timeline.items().await;
        let target = items
            .iter()
            .rev()
            .find(|item| {
                matches!(
                    item.kind(),
                    TimelineItemKind::Event(event) if event.event_id() == Some(parsed_event_id.as_ref())
                )
            })
            .ok_or(TimelineFailureKind::InvalidPollTarget)?;
        let projected =
            sdk_item_to_timeline_item(&self.key, target, Some(self.timeline.room().own_user_id()));
        let poll = projected
            .poll
            .as_ref()
            .ok_or(TimelineFailureKind::InvalidPollTarget)?;
        if poll.is_ended {
            return Err(TimelineFailureKind::PollAlreadyEnded);
        }
        if !poll.can_end {
            return Err(TimelineFailureKind::Forbidden);
        }

        let content = AnyMessageLikeEventContent::UnstablePollEnd(
            UnstablePollEndEventContent::new(poll_ended_fallback_text(locale), parsed_event_id),
        );
        let _interactive = self
            .account_work
            .begin_interactive(AccountWorkKind::MessageSend);
        let response = self
            .timeline
            .room()
            .send(content)
            .await
            .map_err(classify_poll_send_error)?;
        Ok(TimelineEvent::PollEnded {
            request_id,
            key: self.key.clone(),
            poll_event_id: poll_event_id.to_owned(),
            event_id: response.response.event_id.to_string(),
        })
    }

    async fn forward_message(
        &self,
        request_id: RequestId,
        source_event_id: &str,
        destination_room_id: String,
        transaction_id: String,
    ) -> Result<TimelineEvent, TimelineFailureKind> {
        let parsed_event_id = matrix_sdk::ruma::EventId::parse(source_event_id)
            .map_err(|_| TimelineFailureKind::InvalidSendTarget)?;
        let items = self.timeline.items().await;
        let target = items
            .iter()
            .rev()
            .find(|item| {
                matches!(
                    item.kind(),
                    TimelineItemKind::Event(event)
                        if event.event_id() == Some(parsed_event_id.as_ref())
                )
            })
            .ok_or(TimelineFailureKind::InvalidSendTarget)?;
        let projected =
            sdk_item_to_timeline_item(&self.key, target, Some(self.timeline.room().own_user_id()));
        let source = message_source_for_timeline_item(&projected)
            .ok_or(TimelineFailureKind::InvalidSendTarget)?;
        let Some(body) = source
            .body
            .as_deref()
            .filter(|body| !body.trim().is_empty())
        else {
            return Err(TimelineFailureKind::InvalidSendState);
        };
        if source.is_redacted {
            return Err(TimelineFailureKind::InvalidSendState);
        }

        let destination_room_id_parsed = matrix_sdk::ruma::RoomId::parse(&destination_room_id)
            .map_err(|_| TimelineFailureKind::InvalidSendTarget)?;
        let destination_room = self
            .timeline
            .room()
            .client()
            .get_room(&destination_room_id_parsed)
            .ok_or(TimelineFailureKind::InvalidSendTarget)?;

        let txn_id = matrix_sdk::ruma::OwnedTransactionId::from(transaction_id.clone());
        let content = RoomMessageEventContent::text_plain(body);
        let _interactive = self
            .account_work
            .begin_interactive(AccountWorkKind::MessageSend);
        let result = destination_room
            .send(content)
            .with_transaction_id(txn_id)
            .await
            .map_err(|_| TimelineFailureKind::Sdk)?;
        Ok(TimelineEvent::MessageForwarded {
            request_id,
            key: self.key.clone(),
            destination_room_id,
            transaction_id,
            event_id: result.response.event_id.to_string(),
        })
    }
}

fn random_poll_answer_id(index: usize) -> String {
    let mut bytes = [0u8; 16];
    if getrandom::fill(&mut bytes).is_ok() {
        let mut out = String::with_capacity(32);
        for byte in bytes {
            use std::fmt::Write as _;
            let _ = write!(&mut out, "{byte:02x}");
        }
        out
    } else {
        format!("opt-{index}")
    }
}

fn classify_poll_send_error(error: matrix_sdk::Error) -> TimelineFailureKind {
    if matches!(
        error.client_api_error_kind(),
        Some(matrix_sdk::ruma::api::error::ErrorKind::Forbidden)
    ) {
        return TimelineFailureKind::Forbidden;
    }
    match error {
        matrix_sdk::Error::Http(_) => TimelineFailureKind::Network,
        _ => TimelineFailureKind::Sdk,
    }
}
