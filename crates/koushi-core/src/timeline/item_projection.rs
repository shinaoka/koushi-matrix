use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use koushi_diagnostics::{DiagnosticEvent, DiagnosticField, DiagnosticLevel, record};
use koushi_sdk::MatrixClientSession;
use koushi_sdk::MatrixUserProfile;
use koushi_search::{AttachmentDocument, SensitiveString};
use koushi_state::UserProfile;
use koushi_state::{
    AppAction, AttachmentKind, AvatarImage, AvatarThumbnailState, ComposerDocument,
    ComposerFormattingOptions, ComposerInline, LiveEventReceiptSummaryUpdate, LiveEventReceipts,
    LiveReadReceipt, MentionIntent, MentionTarget, PollKind, PollOptionSpec,
    ProfileResolutionInput, ReceiptScope, ReplyQuote, ReplyQuoteCodeBlock, ReplyQuoteFormattedBody,
    ReplyQuoteMedia, ReplyQuoteMediaKind, ReplyQuoteState, TimelinePoll, project_poll_from_votes,
    resolve_people_label,
};

use matrix_sdk::attachment::{
    AttachmentInfo, BaseAudioInfo, BaseFileInfo, BaseImageInfo, BaseVideoInfo, Thumbnail,
};
use matrix_sdk::media::{MediaFormat, MediaRequestParameters, MediaThumbnailSettings};
use matrix_sdk::room::edit::EditedContent;
use matrix_sdk::room::reply::{EnforceThread, Reply};
use matrix_sdk::ruma::OwnedEventId;
use matrix_sdk::ruma::events::room::message::FormattedBody;
use matrix_sdk::ruma::events::room::message::{
    AddMentions, MessageFormat, MessageType, ReplyWithinThread,
    RoomMessageEventContentWithoutRelation,
};
use matrix_sdk::ruma::events::room::{
    MediaSource, ThumbnailInfo,
    pinned_events::{PossiblyRedactedRoomPinnedEventsEventContent, RoomPinnedEventsEventContent},
};
use matrix_sdk::ruma::events::{StateEventContentChange, room::name::RoomNameEventContent};
use matrix_sdk::ruma::html::Html;
use matrix_sdk::send_queue::{LocalEcho, LocalEchoContent, SendHandle};
use matrix_sdk_ui::timeline::{
    AnyOtherStateEventContentChange, EmbeddedEvent, EncryptedMessage,
    EventSendState as SdkEventSendState, EventTimelineItem, InReplyToDetails, MembershipChange,
    Profile, ReactionsByKeyBySender, TimelineDetails, TimelineEventItemId,
    TimelineItem as SdkTimelineItem, TimelineItemContent, TimelineItemKind,
};
use tokio::sync::mpsc;

use crate::event_projection::{
    message_actions_for_timeline_item, message_source_for_timeline_item,
};
use crate::executor;
use crate::link_preview::{LinkPreviewContext, extract_formatted_link_ranges, extract_link_ranges};
use crate::search::SearchIndexMessage;
use koushi_protocol::command::{MediaDownloadSelection, UploadMediaKind, UploadMediaRequest};
use koushi_protocol::event::{
    CoreEvent, LinkPreview, LinkPreviewState, ReactionSender, RoomKeyRequestStage,
    RoomKeyRequestStateDto, RoomKeyRequestWithheldCode, ThreadSummaryDto, TimelineDiff,
    TimelineEvent, TimelineItem, TimelineItemId, TimelineMedia, TimelineMediaKind,
    TimelineMediaSource, TimelineMediaThumbnail, TimelineMegolmSessionReason,
    TimelineMessageActions, TimelineMessageKind, TimelineMessageSource, TimelineNoticeCategory,
    TimelineNoticeI18n, TimelineNoticeI18nKey, TimelineSendFailureReason, TimelineSendState,
    TimelineSpoilerSpan, TimelineUnableToDecrypt, TimelineUnableToDecryptReason,
};
use koushi_protocol::failure::TimelineFailureKind;
use koushi_protocol::ids::{RequestId, TimelineKey, TimelineKind};

// BEGIN GENERATED SIBLING IMPORTS
use super::activity_index::CanonicalActivityIndex;
use super::actor::{TimelineActor, TimelineActorMessage, reserve_canonical_activity_action};
use super::composer::ruma_mentions_from_intent;
use super::diagnostics::trace_timeline_link_preview;
use super::manager::TimelineManagerActor;
use super::media::PrivateMediaEntry;
use super::navigation::{TimelineActorGenerationGate, send_generation_fenced};
use super::room_key_recovery::{DecryptRetryReason, KeyRequestUiState};
// END GENERATED SIBLING IMPORTS

pub(super) const REPLY_QUOTE_PREVIEW_MAX_CHARS: usize = 160;

impl TimelineManagerActor {
    /// #2059: the session user's account avatar changed. Every timeline re-derives
    /// its rows, so a visible self-authored row picks it up without a reopen.
    pub(super) async fn handle_own_avatar_updated(&mut self, mxc_uri: Option<String>) {
        if self.own_avatar_mxc_uri == mxc_uri {
            return;
        }
        self.own_avatar_mxc_uri = mxc_uri.clone();
        for handle in self.timelines.values() {
            let _ = handle
                .send(TimelineActorMessage::OwnAvatarUpdated(mxc_uri.clone()))
                .await;
        }
    }

    pub(super) async fn handle_ignored_users_updated(
        &mut self,
        user_ids: std::collections::BTreeSet<String>,
    ) {
        self.ignored_user_ids = user_ids.clone();
        for handle in self.timelines.values() {
            let _ = handle
                .send(TimelineActorMessage::IgnoredUsersUpdated(user_ids.clone()))
                .await;
        }
    }
}

fn spawn_link_preview_fetch(
    session: Arc<MatrixClientSession>,
    msg_tx: mpsc::Sender<TimelineActorMessage>,
    request_id: RequestId,
    event_id: String,
    previews: Vec<LinkPreview>,
) -> executor::JoinHandle<()> {
    executor::spawn(async move {
        let started = std::time::Instant::now();
        let mut updated = Vec::with_capacity(previews.len());
        let mut pending_count = 0usize;
        let mut ready_count = 0usize;
        let mut failed_count = 0usize;

        for mut preview in previews {
            if preview.state != LinkPreviewState::Pending {
                updated.push(preview);
                continue;
            }

            pending_count += 1;
            match crate::link_preview::fetch_link_preview(&session, &preview.url).await {
                Ok(fetched) => {
                    updated.push(fetched);
                    ready_count += 1;
                }
                Err(crate::link_preview::LinkPreviewFetchError::TooLarge) => {
                    preview.state = LinkPreviewState::TooLarge;
                    updated.push(preview);
                    failed_count += 1;
                }
                Err(crate::link_preview::LinkPreviewFetchError::Network) => {
                    preview.state = LinkPreviewState::Failed;
                    updated.push(preview);
                    failed_count += 1;
                }
            }
        }

        let _ = msg_tx
            .send(TimelineActorMessage::LinkPreviewsFetched {
                request_id,
                event_id,
                previews: updated,
                pending_count,
                ready_count,
                failed_count,
                elapsed_ms: started.elapsed().as_millis(),
            })
            .await;
    })
}

impl TimelineActor {
    pub(super) async fn handle_load_message_source(
        &mut self,
        request_id: RequestId,
        event_id: String,
    ) {
        let Some(source) = self.project_message_source_for_event(&event_id).await else {
            self.emit_timeline_failure(request_id, TimelineFailureKind::InvalidSendTarget);
            return;
        };

        self.emit(CoreEvent::Timeline(TimelineEvent::MessageSourceLoaded {
            request_id,
            key: self.key.clone(),
            source: Box::new(source),
        }));
    }
    pub(super) async fn handle_ignored_users_updated(
        &mut self,
        user_ids: std::collections::BTreeSet<String>,
    ) {
        if self.ignored_user_ids == user_ids {
            return;
        }
        self.reapply_item_visibility(user_ids).await;
    }

    /// #1110: recompute the one authoritative row-visibility policy over the
    /// canonical window and publish the rows whose visibility changed.
    ///
    /// Ignore/unignore and the redaction display preference share this path, so
    /// neither reason can be lost while the other is recomputed, and both stay
    /// reversible. The supplied ignored set is committed only once the canonical
    /// activity lane has admitted the recomputation, so a refused admission can
    /// still be retried by the next delivery.
    pub(super) async fn reapply_item_visibility(
        &mut self,
        ignored_user_ids: std::collections::BTreeSet<String>,
    ) {
        let activity_permit = reserve_canonical_activity_action(&self.action_tx, &self.key).await;
        let activity_commit_lease = if activity_permit.is_some() {
            self.timeline_actor_generations
                .try_acquire(&self.key, self.actor_generation)
        } else {
            None
        };
        if matches!(self.key.kind, TimelineKind::Room { .. })
            && (activity_permit.is_none() || activity_commit_lease.is_none())
        {
            return;
        }
        // #2284: a changed ignore list changes whose receipts are drawn, even
        // when no row's own visibility moves.
        let ignore_list_changed = self.ignored_user_ids != ignored_user_ids;
        self.ignored_user_ids = ignored_user_ids;
        let hide_redacted = self.hide_redacted;
        let show_room_and_member_changes = self.show_room_and_member_changes;
        let ignored_user_ids = self.ignored_user_ids.clone();
        let mut core_diffs = Vec::new();
        for (index, item) in self.navigation_items.iter_mut().enumerate() {
            let was_hidden = item.is_hidden;
            apply_timeline_item_visibility(
                item,
                hide_redacted,
                &ignored_user_ids,
                show_room_and_member_changes,
            );
            if item.is_hidden != was_hidden {
                core_diffs.push(TimelineDiff::Set {
                    index,
                    item: item.clone(),
                });
            }
        }
        if core_diffs.is_empty() {
            drop(activity_commit_lease);
            drop(activity_permit);
            if ignore_list_changed {
                self.republish_row_receipts().await;
            }
            return;
        }

        // The policy can move any row, so the index is rebuilt with the rows.
        self.canonical_activity_index = CanonicalActivityIndex::from_items(
            &self.key,
            &self.navigation_items,
            &mut self.preview_cache,
        );

        self.emit_media_gallery_if_changed().await;

        let published = if matches!(self.key.kind, TimelineKind::Room { .. }) {
            let context = self.display_projection_context();
            let diffs = self
                .display_projection
                .rehydrate_bounded_visibility(&self.navigation_items, &context);
            self.emit_navigation_if_changed();
            diffs.is_empty() || self.emit_items_updated(diffs)
        } else {
            self.emit_non_sdk_item_sets(core_diffs)
        };
        if published {
            if let Some(activity_permit) = activity_permit
                && let Some(index) = &self.canonical_activity_index
            {
                activity_permit.send(vec![index.window_action()]);
            }
            self.publish_sender_device_window();
            self.emit_navigation_if_changed();
            // #2267: the pass re-keyed every hidden row's readers, so the row
            // they now belong to must publish them. Nothing else republishes on
            // a projection change: without this the readers stay under the row
            // that just stopped being drawn, and the row that started being
            // drawn shows them only until the next unrelated receipt change.
            if !self.republish_row_receipts().await {
                drop(activity_commit_lease);
                return;
            }
        }
        drop(activity_commit_lease);
    }

    /// #2267: republish every resident receipt under the row the committed
    /// display projection now draws. Returns false when the publication was
    /// refused by the generation gate.
    async fn republish_row_receipts(&self) -> bool {
        let Some(room_id) = timeline_room_id(&self.key) else {
            return true;
        };
        let resident_event_ids = self.receipt_endpoints.endpoint_event_ids_with_readers();
        if resident_event_ids.is_empty() {
            return true;
        }
        // The pass moves readers off the rows it hid, so the publication names
        // every row in the window and every resident endpoint: the reducer drops
        // those ids from the scope and takes the re-keyed set instead.
        let mut scoped_event_ids = self
            .display_projection
            .display_items()
            .iter()
            .filter_map(|item| item.display_metadata.as_ref()?.content_event_id.clone())
            .collect::<std::collections::BTreeSet<_>>();
        scoped_event_ids.extend(resident_event_ids.iter().cloned());
        let row_event_ids = resident_event_ids
            .iter()
            .map(|event_id| self.display_projection.receipt_row(event_id).to_owned())
            .collect::<Vec<_>>();
        let summaries = compact_receipt_summaries_by_row(
            &self.display_projection,
            &self.receipt_endpoints,
            row_event_ids,
            self.own_user_id.as_deref(),
            &self.ignored_user_ids,
        );
        emit_compact_receipt_summary_actions(
            &self.session,
            &self.action_tx,
            &self.timeline_actor_generations,
            &self.key,
            self.actor_generation,
            &room_id,
            &self.ignored_user_ids,
            summaries,
            ReceiptObservationTarget::Live {
                scope: receipt_scope_for_timeline_kind(&self.key.kind),
                scoped_event_ids: scoped_event_ids.into_iter().collect(),
            },
        )
        .await
    }

    /// #2267: republish the rows a live diff batch just hid or drew again.
    ///
    /// `row_sources` names the event ids that visibility change moved readers
    /// off or onto (see `relay::receipt_row_rekeys_for_visibility_change`).
    /// The endpoint batch alone can publish nothing here: a redaction, or a row
    /// that arrives already hidden, changes a row's visibility without changing
    /// any receipt endpoint, so without this the readers stay keyed to the row
    /// that stopped being drawn until an unrelated receipt moves them.
    /// Bounded to those rows, unlike [`Self::republish_row_receipts`]: the
    /// reducer drops the named ids from the scope and takes the re-keyed set
    /// the committed projection derives for them.
    pub(super) async fn republish_row_receipts_for(&self, row_sources: &[String]) -> bool {
        let Some(room_id) = timeline_room_id(&self.key) else {
            return true;
        };
        let mut row_event_ids = std::collections::BTreeSet::new();
        let mut scoped_event_ids = std::collections::BTreeSet::new();
        for event_id in row_sources {
            // The event's own key is retired too: while its row was drawn, its
            // readers were published under it.
            scoped_event_ids.insert(event_id.clone());
            row_event_ids.insert(self.display_projection.receipt_row(event_id).to_owned());
        }
        for row_event_id in &row_event_ids {
            scoped_event_ids.insert(row_event_id.clone());
            scoped_event_ids.extend(self.display_projection.receipt_row_sources(row_event_id));
        }
        let row_event_ids = row_event_ids.into_iter().collect::<Vec<_>>();
        let summaries = compact_receipt_summaries_by_row(
            &self.display_projection,
            &self.receipt_endpoints,
            row_event_ids,
            self.own_user_id.as_deref(),
            &self.ignored_user_ids,
        );
        emit_compact_receipt_summary_actions(
            &self.session,
            &self.action_tx,
            &self.timeline_actor_generations,
            &self.key,
            self.actor_generation,
            &room_id,
            &self.ignored_user_ids,
            summaries,
            ReceiptObservationTarget::Live {
                scope: receipt_scope_for_timeline_kind(&self.key.kind),
                scoped_event_ids: scoped_event_ids.into_iter().collect(),
            },
        )
        .await
    }

    /// #2286: republish the members whose `m.room.member` profile content
    /// changed in a live diff batch.
    ///
    /// The profile notice row is published from the batch, but a receipt reader
    /// label resolves the room profile row ahead of the label captured when the
    /// receipt was observed, and nothing refreshed those rows for a rename. A
    /// reader list opened afterwards therefore kept the old name until the next
    /// receipt or a timeline rebuild. Reading the changed members back from the
    /// local store publishes exactly the members this batch touched. A lookup
    /// failure publishes nothing: the next receipt observation reads the same
    /// store and retries the labels.
    pub(super) async fn republish_changed_member_profiles(&self, user_ids: Vec<String>) -> bool {
        if user_ids.is_empty() {
            return true;
        }
        let Ok(profiles) = self
            .session
            .room_member_profiles_no_sync(self.key.room_id(), &user_ids)
            .await
        else {
            return true;
        };
        for action in room_profile_republication_actions(self.key.room_id(), profiles) {
            if !self.emit_action_reliable(action).await {
                return false;
            }
        }
        true
    }
    fn emit_timeline_item_set(&mut self, index: usize) -> bool {
        let core_diffs = vec![TimelineDiff::Set {
            index,
            item: self.navigation_items[index].clone(),
        }];
        self.emit_non_sdk_item_sets(core_diffs)
    }
    pub(super) async fn handle_load_link_previews(
        &mut self,
        request_id: RequestId,
        event_id: String,
    ) {
        let trace_started = Some(std::time::Instant::now());
        let Some(index) = self.navigation_items.iter().position(
            |item| matches!(&item.id, TimelineItemId::Event { event_id: id } if id == &event_id),
        ) else {
            trace_timeline_link_preview(
                "lookup_miss",
                request_id,
                &self.key,
                0,
                0,
                0,
                trace_started.map(|started| started.elapsed().as_millis()),
                Some("lookup_miss"),
            );
            return;
        };

        let Some(previews) = self.navigation_items[index].link_previews.clone() else {
            trace_timeline_link_preview(
                "no_previews",
                request_id,
                &self.key,
                0,
                0,
                0,
                trace_started.map(|started| started.elapsed().as_millis()),
                Some("no_previews"),
            );
            return;
        };

        let pending_count = previews
            .iter()
            .filter(|preview| preview.state == LinkPreviewState::Pending)
            .count();
        trace_timeline_link_preview(
            "start",
            request_id,
            &self.key,
            pending_count,
            0,
            0,
            None,
            None,
        );

        if pending_count == 0 {
            trace_timeline_link_preview(
                "complete",
                request_id,
                &self.key,
                pending_count,
                0,
                0,
                trace_started.map(|started| started.elapsed().as_millis()),
                Some("unchanged"),
            );
            return;
        }

        let mut loading_previews = previews.clone();
        for preview in &mut loading_previews {
            if preview.state == LinkPreviewState::Pending {
                preview.state = LinkPreviewState::Loading;
            }
        }
        self.navigation_items[index].link_previews = Some(loading_previews);
        self.emit_timeline_item_set(index);

        let task = spawn_link_preview_fetch(
            self.session.clone(),
            self.msg_tx.clone(),
            request_id,
            event_id.clone(),
            previews,
        );
        if let Some(previous) = self.link_preview_fetches.insert(event_id, task) {
            previous.abort();
        }
    }
    #[expect(
        clippy::too_many_arguments,
        reason = "actor message handler: parameters are the destructured message fields"
    )]
    pub(super) async fn handle_link_previews_fetched(
        &mut self,
        request_id: RequestId,
        event_id: String,
        previews: Vec<LinkPreview>,
        pending_count: usize,
        ready_count: usize,
        failed_count: usize,
        elapsed_ms: u128,
    ) {
        if self.link_preview_fetches.remove(&event_id).is_none() {
            trace_timeline_link_preview(
                "complete",
                request_id,
                &self.key,
                pending_count,
                ready_count,
                failed_count,
                Some(elapsed_ms),
                Some("discarded"),
            );
            return;
        }
        let Some(index) = self.navigation_items.iter().position(
            |item| matches!(&item.id, TimelineItemId::Event { event_id: id } if id == &event_id),
        ) else {
            trace_timeline_link_preview(
                "lookup_miss",
                request_id,
                &self.key,
                pending_count,
                ready_count,
                failed_count,
                Some(elapsed_ms),
                Some("lookup_miss"),
            );
            return;
        };

        let Some(current_previews) = self.navigation_items[index].link_previews.as_mut() else {
            trace_timeline_link_preview(
                "complete",
                request_id,
                &self.key,
                pending_count,
                ready_count,
                failed_count,
                Some(elapsed_ms),
                Some("discarded"),
            );
            return;
        };

        let fetched_by_url: HashMap<String, LinkPreview> = previews
            .into_iter()
            .map(|preview| (preview.url.clone(), preview))
            .collect();
        let mut changed = false;
        for current in current_previews {
            if current.state != LinkPreviewState::Pending
                && current.state != LinkPreviewState::Loading
            {
                continue;
            }
            if let Some(fetched) = fetched_by_url.get(&current.url) {
                if fetched.state == LinkPreviewState::Ready {
                    self.link_preview_policy
                        .cache
                        .insert(fetched.url.clone(), fetched.clone());
                }
                if current != fetched {
                    *current = fetched.clone();
                    changed = true;
                }
            }
        }

        if changed {
            self.emit_timeline_item_set(index);
        }
        trace_timeline_link_preview(
            "complete",
            request_id,
            &self.key,
            pending_count,
            ready_count,
            failed_count,
            Some(elapsed_ms),
            Some(if changed { "updated" } else { "discarded" }),
        );
    }
    pub(super) fn handle_cancel_link_previews(&mut self, request_id: RequestId) {
        let fetch_count = self.link_preview_fetches.len();
        if fetch_count == 0 {
            return;
        }

        for (_, task) in self.link_preview_fetches.drain() {
            task.abort();
        }

        let mut core_diffs = Vec::new();
        for (index, item) in self.navigation_items.iter_mut().enumerate() {
            if reset_loading_link_previews_to_pending(item) {
                core_diffs.push(TimelineDiff::Set {
                    index,
                    item: item.clone(),
                });
            }
        }

        trace_timeline_link_preview(
            "cancelled",
            request_id,
            &self.key,
            fetch_count,
            0,
            0,
            None,
            Some("cancelled"),
        );

        if core_diffs.is_empty() {
            return;
        }

        let _ = self.emit_non_sdk_item_sets(core_diffs);
    }
    pub(super) async fn handle_hide_link_preview(
        &mut self,
        _request_id: RequestId,
        event_id: String,
    ) {
        let mut context = self.link_preview_policy.for_room(self.key.room_id());
        if !context.hidden_event_ids.insert(event_id.clone()) {
            return;
        }
        self.link_preview_policy.hidden_event_ids = context.hidden_event_ids.clone();

        let mut core_diffs = Vec::new();
        for (index, item) in self.navigation_items.iter_mut().enumerate() {
            if matches!(&item.id, TimelineItemId::Event { event_id: id } if id == &event_id) {
                apply_link_previews_to_item(item, self.key.room_id(), &context, &self.session)
                    .await;
                core_diffs.push(TimelineDiff::Set {
                    index,
                    item: item.clone(),
                });
            }
        }

        if core_diffs.is_empty() {
            return;
        }

        let _ = self.emit_non_sdk_item_sets(core_diffs);
    }
    pub(super) async fn handle_link_preview_policy_changed(
        &mut self,
        unencrypted_global_enabled: bool,
        encrypted_global_enabled: bool,
        room_enabled: Option<bool>,
        gif_picker: koushi_state::GifPickerSettings,
    ) {
        self.link_preview_policy.apply_policy_delta(
            unencrypted_global_enabled,
            encrypted_global_enabled,
            room_enabled,
            gif_picker,
        );
        let context = self.link_preview_policy.for_room(self.key.room_id());

        let mut core_diffs = Vec::new();
        for (index, item) in self.navigation_items.iter_mut().enumerate() {
            let old_previews = item.link_previews.clone();
            let old_remote_gifs = item.remote_gifs.clone();
            apply_link_previews_to_item(item, self.key.room_id(), &context, &self.session).await;
            if item.link_previews != old_previews || item.remote_gifs != old_remote_gifs {
                core_diffs.push(TimelineDiff::Set {
                    index,
                    item: item.clone(),
                });
            }
        }

        if core_diffs.is_empty() {
            return;
        }

        let _ = self.emit_non_sdk_item_sets(core_diffs);
    }
    /// Forward SDK diff mutations to the search index channel reliably.
    /// Redactions are privacy-sensitive removals and must not be silently
    /// dropped as freshness-only updates.
    async fn forward_diff_to_search(&self, diff: &eyeball_im::VectorDiff<Arc<SdkTimelineItem>>) {
        let _ = self
            .emit_search_messages_reliable(self.search_index_messages_for_diff(diff))
            .await;
    }
    pub(super) fn search_index_messages_for_diff(
        &self,
        diff: &eyeball_im::VectorDiff<Arc<SdkTimelineItem>>,
    ) -> Vec<SearchIndexMessage> {
        use eyeball_im::VectorDiff;

        let room_id = match &self.key.kind {
            TimelineKind::Room { room_id }
            | TimelineKind::Thread { room_id, .. }
            | TimelineKind::Focused { room_id, .. } => room_id.as_str(),
        };

        match diff {
            VectorDiff::PushFront { value }
            | VectorDiff::PushBack { value }
            | VectorDiff::Insert { value, .. }
            | VectorDiff::Set { value, .. } => Self::search_index_messages_for_item(room_id, value),
            VectorDiff::Append { values } | VectorDiff::Reset { values } => values
                .iter()
                .flat_map(|item| Self::search_index_messages_for_item(room_id, item))
                .collect(),
            VectorDiff::Remove { .. }
            | VectorDiff::Truncate { .. }
            | VectorDiff::Clear
            | VectorDiff::PopFront
            | VectorDiff::PopBack => {
                // Remove/truncate/clear: we don't know which event_ids are affected
                // without tracking the full timeline list; skip search forwarding.
                // Redactions arrive as Set-with-is_redacted=true before any Remove.
                Vec::new()
            }
        }
    }
    fn search_index_messages_for_item(
        room_id: &str,
        item: &Arc<SdkTimelineItem>,
    ) -> Vec<SearchIndexMessage> {
        use matrix_sdk_ui::timeline::TimelineItemKind;
        let event_item = match item.kind() {
            TimelineItemKind::Event(e) => e,
            TimelineItemKind::Virtual(_) => return Vec::new(),
        };

        // Only remote events have a stable event_id we can index.
        let event_id = match event_item.event_id() {
            Some(id) => id.to_string(),
            None => return Vec::new(), // local-echo without confirmed event_id: skip
        };

        let sender = event_item.sender().to_string();
        let timestamp_ms: u64 = event_item.timestamp().0.into();

        // Redacted items: forward Redact so the document is removed.
        if event_item.content().is_redacted() {
            return vec![SearchIndexMessage::Redact { event_id }];
        }

        let (body, attachment_filename, attachment, edit) =
            if let Some(sticker) = event_item.content().as_sticker() {
                (
                    None,
                    Some(sticker.content().body.clone()),
                    Some(Self::attachment_document_from_sticker(sticker)),
                    (None, None),
                )
            } else if let Some(message) = event_item.content().as_message() {
                let projection = message_projection_from_msgtype(message.msgtype(), message.body());

                // Detect edits: when is_edited() is true, the SDK ngram index will
                // index the edit event under the edit event_id (not the original).
                // We must register an alias so verify_candidate can resolve it back.
                // Extract the edit event_id (and its own timestamp) from
                // latest_edit_json if available. The edit's time orders it
                // against a history crawl's edits of the same message, which
                // report the edit event's time as well; the display timestamp
                // stays the message's own.
                let latest_edit = message
                    .is_edited()
                    .then(|| event_item.latest_edit_json())
                    .flatten();
                let edit_event_id = latest_edit
                    .as_ref()
                    .and_then(|raw| {
                        raw.get_field::<matrix_sdk::ruma::OwnedEventId>("event_id")
                            .ok()
                            .flatten()
                    })
                    .map(|id| id.to_string());
                let edit_timestamp_ms = latest_edit
                    .as_ref()
                    .and_then(|raw| raw.get_field::<u64>("origin_server_ts").ok().flatten());

                (
                    projection.body,
                    projection
                        .media
                        .as_ref()
                        .map(|media| media.filename.clone()),
                    projection.media.as_ref().and_then(|media| {
                        Self::attachment_document_from_timeline_media(media, event_item, message)
                    }),
                    (edit_event_id, edit_timestamp_ms),
                )
            } else {
                return Vec::new();
            };

        if body.is_none() && attachment_filename.is_none() {
            return Vec::new();
        }

        if let (Some(edit_event_id), edit_timestamp_ms) = edit {
            // Carry the visible attachment and its edit identity as one guarded pair.
            vec![
                SearchIndexMessage::Upsert {
                    room_id: room_id.to_owned(),
                    event_id: event_id.clone(),
                    sender: sender.clone(),
                    timestamp_ms,
                    body: body.clone(),
                    attachment_filename: attachment_filename.clone(),
                    attachment: attachment.clone(),
                    // The timeline projection carries the current visible state.
                    canonical: true,
                    edit: Some(koushi_search::SearchEditKey {
                        edit_event_id: edit_event_id.to_string(),
                        timestamp_ms: edit_timestamp_ms.unwrap_or(timestamp_ms),
                    }),
                },
                SearchIndexMessage::Edit {
                    room_id: room_id.to_owned(),
                    edit_event_id,
                    target_event_id: event_id,
                    sender,
                    // Both producers key an edit by the edit event's own time,
                    // so a history replay cannot outrank the current content.
                    timestamp_ms: edit_timestamp_ms.unwrap_or(timestamp_ms),
                    body,
                    attachment_filename,
                    attachment,
                    canonical: true,
                },
            ]
        } else {
            // New (unedited) message: Upsert into document store.
            vec![SearchIndexMessage::Upsert {
                room_id: room_id.to_owned(),
                event_id,
                sender,
                timestamp_ms,
                body,
                attachment_filename,
                attachment,
                canonical: true,
                edit: None,
            }]
        }
    }

    pub(super) async fn forward_initial_items_to_search(
        &self,
        items: impl IntoIterator<Item = Arc<SdkTimelineItem>>,
    ) {
        use eyeball_im::VectorDiff;

        for item in items {
            self.forward_diff_to_search(&VectorDiff::PushBack { value: item })
                .await;
        }
    }
    fn attachment_document_from_timeline_media(
        media: &TimelineMedia,
        event_item: &EventTimelineItem,
        message: &matrix_sdk_ui::timeline::Message,
    ) -> Option<AttachmentDocument> {
        let kind = match media.kind {
            koushi_protocol::event::TimelineMediaKind::Image => AttachmentKind::Image,
            koushi_protocol::event::TimelineMediaKind::Video => AttachmentKind::Video,
            koushi_protocol::event::TimelineMediaKind::Audio => AttachmentKind::Audio,
            koushi_protocol::event::TimelineMediaKind::File => AttachmentKind::File,
            koushi_protocol::event::TimelineMediaKind::Sticker => AttachmentKind::Sticker,
        };

        let msgtype = match media.kind {
            koushi_protocol::event::TimelineMediaKind::Image => "m.image",
            koushi_protocol::event::TimelineMediaKind::Video => "m.video",
            koushi_protocol::event::TimelineMediaKind::Audio => "m.audio",
            koushi_protocol::event::TimelineMediaKind::File => "m.file",
            koushi_protocol::event::TimelineMediaKind::Sticker => "m.sticker",
        };

        let thread_root = event_item.content().thread_root().map(|id| id.to_string());

        Some(AttachmentDocument {
            kind,
            msgtype: msgtype.to_owned(),
            mimetype: media.mimetype.clone(),
            size: media.size,
            source_mxc: media.source.mxc_uri.clone(),
            thumbnail_mxc: media
                .thumbnail
                .as_ref()
                .map(|thumbnail| thumbnail.source.mxc_uri.clone()),
            filename: SensitiveString::new(media.filename.clone()),
            thread_root,
            encrypted: media.source.encrypted,
            encryption_version: media.source.encryption_version.clone(),
            width: media.width.and_then(|w| u32::try_from(w).ok()),
            height: media.height.and_then(|h| u32::try_from(h).ok()),
            is_edited: message.is_edited(),
        })
    }
    fn attachment_document_from_sticker(
        sticker: &matrix_sdk_ui::timeline::Sticker,
    ) -> AttachmentDocument {
        use matrix_sdk::ruma::events::sticker::{StickerEventContent, StickerMediaSource};

        let content: &StickerEventContent = sticker.content();
        let info = &content.info;

        let source = match &content.source {
            StickerMediaSource::Plain(uri) => TimelineMediaSource {
                mxc_uri: uri.to_string(),
                encrypted: false,
                encryption_version: None,
            },
            StickerMediaSource::Encrypted(file) => TimelineMediaSource {
                mxc_uri: file.url.to_string(),
                encrypted: true,
                encryption_version: Some(file.info.version().to_owned()),
            },
            _ => TimelineMediaSource {
                mxc_uri: String::new(),
                encrypted: false,
                encryption_version: None,
            },
        };

        let thumbnail_mxc = info
            .thumbnail_source
            .as_ref()
            .map(|thumbnail_source| timeline_media_source_from_sdk(thumbnail_source).mxc_uri);

        AttachmentDocument {
            kind: AttachmentKind::Sticker,
            msgtype: "m.sticker".to_owned(),
            mimetype: info.mimetype.clone(),
            size: uint_to_u64(info.size.as_ref()),
            source_mxc: source.mxc_uri,
            thumbnail_mxc,
            filename: SensitiveString::new(content.body.clone()),
            thread_root: None,
            encrypted: source.encrypted,
            encryption_version: source.encryption_version,
            width: None,
            height: None,
            is_edited: false,
        }
    }
    pub(super) fn timeline_contains_event_id(&self, event_id: &str) -> bool {
        self.navigation_items.iter().any(
            |item| matches!(&item.id, TimelineItemId::Event { event_id: id } if id == event_id),
        )
    }

    pub(super) async fn shows_delayed_event(&self, delay_id: &str) -> bool {
        let Some(own_user_id) = self.own_user_id.as_deref() else {
            return false;
        };
        let items = self.timeline.items().await;
        let display_items = self.display_projection.display_items();
        items.iter().rev().any(|item| {
            let TimelineItemKind::Event(event_item) = item.kind() else {
                return false;
            };
            if event_item.sender() != own_user_id {
                return false;
            }
            let Some(event_id) = event_item.event_id() else {
                return false;
            };
            let Some(original_json) = original_json_for_event_item(event_item) else {
                return false;
            };
            crate::scheduled_send::delay_id_from_original_json(&original_json) == Some(delay_id)
                && super::display_projection::display_items_show_event(
                    display_items,
                    event_id.as_str(),
                )
        })
    }
    pub(super) async fn project_message_source_for_event(
        &self,
        event_id: &str,
    ) -> Option<TimelineMessageSource> {
        let parsed_event_id = matrix_sdk::ruma::EventId::parse(event_id).ok()?;
        let items = self.timeline.items().await;
        for item in items.iter().rev() {
            let TimelineItemKind::Event(event_item) = item.kind() else {
                continue;
            };
            if !event_item
                .event_id()
                .map(|candidate| candidate.as_str() == parsed_event_id.as_str())
                .unwrap_or(false)
            {
                continue;
            }

            let projected = sdk_item_to_timeline_item(&self.key, item, self.own_user_id.as_deref());
            let mut source = message_source_for_timeline_item(&projected)?;
            let encryption_info = event_item.encryption_info();
            let session_id = encryption_info
                .and_then(|info| info.session_id())
                .filter(|session_id| !session_id.is_empty())
                .map(str::to_owned);
            let sent_by_current_device = encryption_info
                .and_then(|info| info.sender_device.as_deref())
                .is_some_and(|device_id| device_id.as_str() == self.session.info.device_id);
            source.megolm_session_fingerprint =
                session_id.as_deref().map(megolm_session_fingerprint);
            if let Some(session_id) = session_id.as_deref() {
                let reason = if sent_by_current_device {
                    koushi_sdk::room_key_rotation_reason(
                        &self.session,
                        self.key.room_id(),
                        session_id,
                    )
                    .await
                } else {
                    None
                };
                source.megolm_session_rotation_reason =
                    project_local_megolm_rotation_reason(sent_by_current_device, reason);
            }
            source.original_json = original_json_for_event_item(event_item);
            source.megolm_message_index = source
                .original_json
                .as_ref()
                .and_then(megolm_message_index_from_original_json);
            return Some(source);
        }
        None
    }
}

pub(super) fn timeline_room_id(key: &TimelineKey) -> Option<String> {
    match &key.kind {
        TimelineKind::Room { room_id }
        | TimelineKind::Thread { room_id, .. }
        | TimelineKind::Focused { room_id, .. } => Some(room_id.clone()),
    }
}

/// The single authoritative timeline-row visibility policy (#1110).
///
/// Every reason is derived from the current content and viewer state, never
/// from a previously projected `is_hidden`. That keeps redaction toggles and
/// ignore/unignore reversible, and it keeps deliberate content suppression from
/// being lost when another reason is recomputed.
pub(crate) fn timeline_item_is_hidden(
    item: &TimelineItem,
    hide_redacted: bool,
    sender_ignored: bool,
    show_room_and_member_changes: bool,
) -> bool {
    // A redacted message keeps its redaction placeholder, so `hide_redacted`
    // alone decides it; any other event with no renderable content is
    // suppressed by the content policy itself.
    let content_suppressed = !item.is_redacted && !has_user_visible_content(item);
    // #2041: the preference hides profile and membership lines. `notice_category`
    // is set only by `membership_notice_category`, so that one field carries the
    // whole exception: every row this must never hide has none.
    let room_and_member_change_hidden =
        !show_room_and_member_changes && item.notice_category.is_some();
    content_suppressed
        || (hide_redacted && item.is_redacted)
        || sender_ignored
        || room_and_member_change_hidden
}

pub(super) fn apply_timeline_item_visibility(
    item: &mut TimelineItem,
    hide_redacted: bool,
    ignored_user_ids: &std::collections::BTreeSet<String>,
    show_room_and_member_changes: bool,
) {
    if !matches!(&item.id, TimelineItemId::Event { .. }) {
        return;
    }
    let sender_ignored = item
        .sender
        .as_deref()
        .is_some_and(|sender| ignored_user_ids.contains(sender));
    item.is_hidden = timeline_item_is_hidden(
        item,
        hide_redacted,
        sender_ignored,
        show_room_and_member_changes,
    );
}

pub(super) fn apply_timeline_item_visibility_to_diff(
    diff: &mut TimelineDiff,
    hide_redacted: bool,
    ignored_user_ids: &std::collections::BTreeSet<String>,
    show_room_and_member_changes: bool,
) {
    match diff {
        TimelineDiff::PushFront { item }
        | TimelineDiff::PushBack { item }
        | TimelineDiff::Insert { item, .. }
        | TimelineDiff::Set { item, .. } => {
            apply_timeline_item_visibility(
                item,
                hide_redacted,
                ignored_user_ids,
                show_room_and_member_changes,
            );
        }
        TimelineDiff::Reset { items } => {
            for item in items {
                apply_timeline_item_visibility(
                    item,
                    hide_redacted,
                    ignored_user_ids,
                    show_room_and_member_changes,
                );
            }
        }
        TimelineDiff::Remove { .. } | TimelineDiff::Truncate { .. } | TimelineDiff::Clear => {}
    }
}

pub(super) async fn apply_link_previews_to_item(
    item: &mut TimelineItem,
    room_id: &str,
    context: &LinkPreviewContext,
    session: &Arc<MatrixClientSession>,
) {
    // #2202: remote GIF projection is governed by the opt-in gif_picker setting
    // and the configured provider's domain allowlist, independent of link
    // previews, and applies to both settled events and local echoes.
    if !item.is_redacted && item.media.is_none() && item.poll.is_none() {
        if context.gif_picker.enabled {
            let provider = crate::gif_provider::shared_gif_provider(context.gif_picker.provider);
            item.remote_gifs = item
                .body
                .as_deref()
                .map(|body| {
                    crate::gif_provider::extract_allowed_remote_gifs(body, true, provider.as_ref())
                })
                .unwrap_or_default();
        } else {
            item.remote_gifs.clear();
        }
    } else {
        item.remote_gifs.clear();
    }

    let TimelineItemId::Event { event_id } = &item.id else {
        return;
    };

    // Projection must never fetch room state over HTTP. Unknown encryption
    // requires both global policies, unless the user supplied a room override.
    let encryption = matrix_sdk::ruma::RoomId::parse(room_id)
        .ok()
        .and_then(|room_id| session.client().get_room(&room_id))
        .map(|room| room.encryption_state());
    let known_encrypted = encryption
        .filter(|state| !state.is_unknown())
        .map(|state| state.is_encrypted());
    if known_encrypted.is_none()
        && !context
            .room_enabled
            .unwrap_or(context.unencrypted_global_enabled && context.encrypted_global_enabled)
    {
        item.link_previews = context.hidden_event_ids.contains(event_id).then(Vec::new);
        return;
    }
    let is_encrypted = known_encrypted.unwrap_or(false);

    item.link_previews = crate::link_preview::link_previews_for_message(
        item.body.as_deref(),
        item.formatted.as_ref(),
        event_id,
        is_encrypted,
        context,
    )
    .map(|previews| {
        if item.remote_gifs.is_empty() {
            previews
        } else {
            previews
                .into_iter()
                .filter(|preview| !item.remote_gifs.iter().any(|gif| gif.url == preview.url))
                .collect()
        }
    });
}

fn reset_loading_link_previews_to_pending(item: &mut TimelineItem) -> bool {
    let Some(previews) = item.link_previews.as_mut() else {
        return false;
    };
    let mut changed = false;
    for preview in previews {
        if preview.state == LinkPreviewState::Loading {
            preview.state = LinkPreviewState::Pending;
            changed = true;
        }
    }
    changed
}

#[cfg(test)]
pub(super) fn eligible_activity_preview(item: &TimelineItem) -> Option<String> {
    activity_preview_text(item)
}

/// The exact preview text, without the derived formula ranges. Kept separate so
/// the preview projection cache computes the expensive mention parse once.
pub(super) fn activity_preview_text(item: &TimelineItem) -> Option<String> {
    if let Some(source) = item
        .formatted
        .as_ref()
        .map(|body| body.plain_text.as_str())
        .or(item.body.as_deref())
        && let Some(masked) = mask_spoiler_spans(source, &item.spoiler_spans)
    {
        return collapsed_preview(&masked, REPLY_QUOTE_PREVIEW_MAX_CHARS);
    }
    if let Some(formatted) = item.formatted.as_ref()
        && !item.mentioned_user_ids.is_empty()
    {
        let marked = mention_marked_text(
            &formatted.plain_text,
            &formatted.html,
            &item.mentioned_user_ids,
        );
        return collapsed_preview(&marked, REPLY_QUOTE_PREVIEW_MAX_CHARS);
    }
    let source = item
        .formatted
        .as_ref()
        .map(|formatted| formatted.plain_text.as_str())
        .or(item.body.as_deref())
        .or_else(|| item.media.as_ref().map(|media| media.filename.as_str()))?;
    collapsed_preview(source, REPLY_QUOTE_PREVIEW_MAX_CHARS)
}

/// Exact eligibility without constructing a preview or parsing formatted
/// mentions for the common case. A non-whitespace plain body survives spoiler
/// masking and mention marking, so only an empty/whitespace source needs the
/// content work.
fn activity_preview_has_content(item: &TimelineItem) -> bool {
    let source = item
        .formatted
        .as_ref()
        .map(|body| body.plain_text.as_str())
        .or(item.body.as_deref());
    if source.is_some_and(|source| source.chars().any(|ch| !ch.is_whitespace())) {
        return true;
    }
    if item.spoiler_spans.is_empty() && item.mentioned_user_ids.is_empty() {
        let candidate = source.or_else(|| item.media.as_ref().map(|media| media.filename.as_str()));
        return candidate.is_some_and(|source| source.chars().any(|ch| !ch.is_whitespace()));
    }
    activity_preview_text(item).is_some()
}

/// Thread previews spell each `m.mentions` user pill as `@Label`, like the
/// rendered pill, even when the sender's plain fallback dropped the `@`
/// (Element sends `Label: ...`). Without mention metadata the body is kept.
pub(crate) fn mention_marked_message_preview(
    msgtype: &MessageType,
    body: &str,
    mentions: Option<&matrix_sdk::ruma::events::Mentions>,
) -> String {
    let projection = message_projection_from_msgtype(msgtype, body);
    if let Some(source) = projection
        .formatted
        .as_ref()
        .map(|body| body.plain_text.as_str())
        .or(projection.body.as_deref())
        && let Some(masked) = mask_spoiler_spans(source, &projection.spoiler_spans)
    {
        return masked;
    }
    let facts = koushi_sdk::MatrixFormattedMentions::from_message(msgtype, mentions);
    message_preview_from_mention_facts(body, facts.as_ref())
}

pub(crate) fn message_preview_from_mention_facts(
    body: &str,
    facts: Option<&koushi_sdk::MatrixFormattedMentions>,
) -> String {
    let Some(facts) = facts else {
        return body.to_owned();
    };
    let html = super::html_sanitize::sanitize_matrix_html(&facts.html, &[]);
    mention_marked_text(body, &html, &facts.user_ids)
}

#[cfg(test)]
thread_local! {
    static MENTION_MARKED_TEXT_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
pub(super) fn take_mention_marked_text_calls() -> usize {
    MENTION_MARKED_TEXT_CALLS.with(|calls| {
        let count = calls.get();
        calls.set(0);
        count
    })
}

fn mention_marked_text(body: &str, html: &str, user_ids: &[String]) -> String {
    #[cfg(test)]
    MENTION_MARKED_TEXT_CALLS.with(|calls| calls.set(calls.get().saturating_add(1)));
    let mentions = MentionIntent {
        targets: user_ids
            .iter()
            .map(|id| MentionTarget::User {
                user_id: id.clone(),
                display_label: String::new(),
            })
            .collect(),
    };
    composer_document_from_formatted_mentions(body, html, &mentions, false)
        .map_or_else(|| body.to_owned(), |document| document.plain_body())
}

pub(super) fn is_attention_eligible_event(item: &TimelineItem) -> bool {
    matches!(item.id, TimelineItemId::Event { .. })
        && !item.is_redacted
        && !item.is_hidden
        && activity_preview_has_content(item)
}

/// The allocation-free part of [`is_attention_eligible_event`] restricted to the
/// main conversation: the position index answers "is this the newest row a room
/// read boundary could name" on every projection (#2030 B2), so it cannot afford
/// to collapse a preview per row.
///
/// It is deliberately over-inclusive: `is_hidden` is a display decision (a hidden
/// notice, an ignored sender, `hide_redacted`) and the server counts those events
/// anyway, so treating one as unreadable could settle a badge under an unread
/// message. A row this keeps that the reader cannot see only delays a settlement.
pub(super) fn has_readable_activity(item: &TimelineItem) -> bool {
    matches!(item.id, TimelineItemId::Event { .. })
        && !item.is_redacted
        && item.thread_root.is_none()
        && (item.formatted.is_some() || item.body.is_some() || item.media.is_some())
}

/// The one Core answer to "does this row count as a *message* for an unread
/// or new-message count?". Membership, profile and state notices carry a body
/// and `TimelineMessageKind::Notice` but are activity, not messages; a bot's
/// `m.notice` message is a message and still counts.
///
/// Answered from the row alone: `actions.can_pin` is set exactly for remote
/// message-like content (message, sticker, poll, undecryptable), never for a
/// state, membership or profile row (see `message_actions_for_timeline_item`),
/// so a `Notice` row that cannot be pinned is a state notice. This also covers
/// kicks and bans, which have no `notice_category`. Non-`Notice` rows are
/// always messages.
///
/// The Jump bar's "{count} new messages" (`newer_event_count`) and
/// `unread_event_count` use this. The room-list badge is the SDK's unread
/// count, a server-side notion that can still differ (it follows push rules and
/// covers events Core has not loaded).
pub(super) fn counts_as_message(item: &TimelineItem) -> bool {
    item.message_kind != TimelineMessageKind::Notice || item.actions.can_pin
}

pub(super) fn is_unread_navigation_item(item: &TimelineItem, own_user_id: Option<&str>) -> bool {
    if !is_attention_eligible_event(item) {
        return false;
    }
    if own_user_id.is_some_and(|own| item.sender.as_deref() == Some(own)) {
        return false;
    }
    true
}

pub(super) fn has_user_visible_content(item: &TimelineItem) -> bool {
    timeline_content_is_renderable(
        item.body.as_deref(),
        item.media.as_ref(),
        item.formatted.as_ref(),
    ) || item.notice_i18n.is_some()
        || item.poll.is_some()
}

pub(super) fn timeline_content_is_renderable(
    body: Option<&str>,
    media: Option<&TimelineMedia>,
    formatted: Option<&koushi_protocol::event::TimelineFormattedBody>,
) -> bool {
    body.is_some_and(|body| !body.trim().is_empty())
        || media.is_some()
        || formatted.is_some_and(timeline_formatted_body_is_renderable)
}

pub(super) fn timeline_formatted_body_is_renderable(
    formatted: &koushi_protocol::event::TimelineFormattedBody,
) -> bool {
    !formatted.plain_text.trim().is_empty()
        || formatted
            .code_blocks
            .iter()
            .any(|block| !block.body.trim().is_empty())
}

pub(super) fn timeline_sender_label_from_profile(
    profile: &TimelineDetails<Profile>,
) -> Option<String> {
    match profile {
        TimelineDetails::Ready(profile) => profile.display_name.clone(),
        TimelineDetails::Unavailable | TimelineDetails::Pending | TimelineDetails::Error(_) => None,
    }
}

pub(super) fn timeline_sender_avatar_from_profile(
    profile: &TimelineDetails<Profile>,
) -> Option<AvatarImage> {
    let TimelineDetails::Ready(profile) = profile else {
        return None;
    };
    let avatar_url = profile.avatar_url.as_ref()?;
    Some(AvatarImage {
        mxc_uri: avatar_url.to_string(),
        thumbnail: AvatarThumbnailState::NotRequested,
    })
}

fn original_json_for_event_item(event_item: &EventTimelineItem) -> Option<serde_json::Value> {
    event_item
        .original_json()
        .and_then(|raw| serde_json::from_str(raw.json().get()).ok())
}

fn megolm_message_index_from_original_json(original_json: &serde_json::Value) -> Option<u32> {
    if original_json.get("type")?.as_str()? != "m.room.encrypted" {
        return None;
    }
    let content = original_json.get("content")?;
    if content.get("algorithm")?.as_str()? != "m.megolm.v1.aes-sha2" {
        return None;
    }
    let ciphertext = content.get("ciphertext")?.as_str()?;
    vodozemac::megolm::MegolmMessage::from_base64(ciphertext)
        .ok()
        .map(|message| message.message_index())
}

fn project_local_megolm_rotation_reason(
    sent_by_current_device: bool,
    reason: Option<koushi_sdk::MatrixRoomKeyRotationReason>,
) -> Option<TimelineMegolmSessionReason> {
    use koushi_sdk::MatrixRoomKeyRotationReason as Reason;
    if !sent_by_current_device {
        return None;
    }
    Some(match reason {
        Some(Reason::Initial) => TimelineMegolmSessionReason::Initial,
        Some(Reason::ExpiredTime) => TimelineMegolmSessionReason::ExpiredTime,
        Some(Reason::ExpiredMessageCount) => TimelineMegolmSessionReason::ExpiredMessageCount,
        Some(Reason::MembershipOrDeviceChange) => {
            TimelineMegolmSessionReason::MembershipOrDeviceChange
        }
        Some(Reason::EncryptionSettingsChanged) => {
            TimelineMegolmSessionReason::EncryptionSettingsChanged
        }
        Some(Reason::ExplicitDiscard) => TimelineMegolmSessionReason::ExplicitDiscard,
        Some(Reason::FullMemberListReload) => TimelineMegolmSessionReason::FullMemberListReload,
        Some(Reason::RoomSubscription) => TimelineMegolmSessionReason::RoomSubscription,
        Some(Reason::LimitedSyncResponse) => TimelineMegolmSessionReason::LimitedSyncResponse,
        Some(Reason::KeyShareFailure) => TimelineMegolmSessionReason::KeyShareFailure,
        Some(Reason::StoreMissing) => TimelineMegolmSessionReason::StoreMissing,
        Some(Reason::Invalidated) => TimelineMegolmSessionReason::Invalidated,
        Some(Reason::Unknown) => TimelineMegolmSessionReason::Unknown,
        None => TimelineMegolmSessionReason::NotRetained,
    })
}

pub(super) fn megolm_session_fingerprint(session_id: &str) -> String {
    // Matrix Megolm session IDs are random base64 strings. A 12-character
    // prefix is compact while providing enough entropy to distinguish session
    // rotation without exposing the complete identifier in the UI.
    session_id.chars().take(12).collect()
}

fn effective_message_content(raw: &serde_json::Value) -> Option<&serde_json::Value> {
    let content = raw.get("content")?;
    Some(
        content
            .get("m.relates_to")
            .and_then(|relation| {
                (relation.get("rel_type")?.as_str() == Some("m.replace"))
                    .then(|| content.get("m.new_content"))
            })
            .flatten()
            .unwrap_or(content),
    )
}

pub(super) fn mentioned_user_ids_from_event_json(raw: &serde_json::Value) -> Vec<String> {
    mention_intent_from_event_json(raw)
        .map(|intent| {
            intent
                .targets
                .into_iter()
                .filter_map(|target| match target {
                    MentionTarget::User { user_id, .. } => Some(user_id),
                    MentionTarget::Room { .. } | MentionTarget::RoomMention { .. } => None,
                })
                .collect()
        })
        .unwrap_or_default()
}

/// #1123: whether the effective content asked for a room-wide notification.
/// Shares `mention_intent_from_event_json` with the user-id reader, so the
/// room mention follows the same `m.mentions` and edit-effective-content rules.
pub(super) fn mentions_room_from_event_json(raw: &serde_json::Value) -> bool {
    mention_intent_from_event_json(raw).is_some_and(|intent| {
        intent
            .targets
            .iter()
            .any(|target| matches!(target, MentionTarget::RoomMention { .. }))
    })
}

fn mention_intent_from_event_json(raw: &serde_json::Value) -> Option<MentionIntent> {
    let effective_content = effective_message_content(raw)?;
    let mentions = effective_content.get("m.mentions")?;
    let mut targets = mentions
        .get("user_ids")
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(serde_json::Value::as_str)
        .filter(|user_id| !user_id.trim().is_empty())
        .map(|user_id| MentionTarget::User {
            user_id: user_id.to_owned(),
            // The renderer replaces this safe fallback with the current room
            // candidate's display label before opening the editor.
            display_label: user_id.trim_start_matches('@').to_owned(),
        })
        .collect::<Vec<_>>();
    if mentions
        .get("room")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false)
    {
        targets.push(MentionTarget::RoomMention {
            display_label: "room".to_owned(),
        });
    }
    (!targets.is_empty()).then_some(MentionIntent { targets })
}

fn composer_document_from_event_json(raw: &serde_json::Value) -> Option<ComposerDocument> {
    let content = effective_message_content(raw)?;
    let body = content.get("body")?.as_str()?;
    let mentions = mention_intent_from_event_json(raw).unwrap_or_default();
    let formatted_body = content.get("formatted_body")?.as_str()?;
    composer_document_from_formatted_mentions(body, formatted_body, &mentions, true)
}

fn composer_document_from_formatted_mentions(
    body: &str,
    formatted_body: &str,
    mentions: &MentionIntent,
    include_rooms: bool,
) -> Option<ComposerDocument> {
    let html = Html::parse(formatted_body);
    let mut parsed = Vec::new();
    collect_composer_inlines_from_nodes(html.children(), mentions, &mut parsed);
    let mut inlines = Vec::new();
    let mut copied = 0;
    let mut cursor = 0;
    let links = markdown_link_targets(body);
    for inline in parsed {
        let label = match &inline {
            ComposerInline::Text { text } => text,
            ComposerInline::Mention {
                target,
                display_label,
            } if include_rooms || matches!(target, MentionTarget::User { .. }) => {
                let range = mention_source_range(body, cursor, &links, target, display_label)?;
                inlines.push(ComposerInline::Text {
                    text: body[copied..range.start].to_owned(),
                });
                inlines.push(inline);
                copied = range.end;
                cursor = copied;
                continue;
            }
            ComposerInline::Mention { display_label, .. } => display_label,
        };
        // Advance over ordinary HTML text too. Identically spelled text before
        // the anchor must remain editable text, including any Markdown markup.
        if let Some(offset) = body[cursor..].find(label) {
            cursor += offset + label.len();
        }
    }
    if inlines.is_empty() {
        return None;
    }
    inlines.push(ComposerInline::Text {
        text: body[copied..].to_owned(),
    });
    Some(ComposerDocument::new(inlines))
}

type SourceLink = (std::ops::Range<usize>, Option<String>);

fn markdown_link_targets(body: &str) -> Vec<SourceLink> {
    use pulldown_cmark::{Event, Parser, Tag};
    if !body.contains("](") {
        return Vec::new();
    }
    Parser::new(body)
        .into_offset_iter()
        .filter_map(|(event, range)| match event {
            Event::Start(Tag::Link { dest_url, .. }) => {
                Some((range, matrix_mention_identifier(&dest_url)))
            }
            _ => None,
        })
        .collect()
}

fn mention_source_range(
    body: &str,
    mut start: usize,
    links: &[SourceLink],
    target: &MentionTarget,
    label: &str,
) -> Option<std::ops::Range<usize>> {
    let identifier = match target {
        MentionTarget::User { user_id, .. } => Some(user_id.as_str()),
        MentionTarget::Room { room_id, .. } => Some(room_id.as_str()),
        MentionTarget::RoomMention { .. } => None,
    };
    let plain_range = |start: usize, end: usize| {
        let text = &body[start..end];
        let offset = text.find(label)?;
        let marked_start = text[..offset].strip_suffix('@').map_or(offset, str::len);
        Some(start + marked_start..start + offset + label.len())
    };
    for (range, link) in &links[links.partition_point(|(range, _)| range.end <= start)..] {
        if start <= range.start {
            if let Some(plain) = plain_range(start, range.start) {
                return Some(plain);
            }
            if identifier.is_some() && identifier == link.as_deref() {
                return Some(range.clone());
            }
        }
        start = range.end;
    }
    plain_range(start, body.len())
}

fn collect_composer_inlines_from_nodes(
    nodes: impl Iterator<Item = matrix_sdk::ruma::html::NodeRef>,
    mentions: &MentionIntent,
    out: &mut Vec<ComposerInline>,
) {
    for node in nodes {
        if let Some(text) = node.as_text() {
            out.push(ComposerInline::Text {
                text: text.borrow().to_string(),
            });
            continue;
        }
        let Some(element) = node.as_element() else {
            continue;
        };
        let attrs = element.attrs.borrow();
        let href = attrs
            .iter()
            .find_map(|attr| (attr.name.local.as_ref() == "href").then(|| attr.value.to_string()));
        let room_mention = attrs
            .iter()
            .any(|attr| attr.name.local.as_ref() == "data-mx-mention");
        drop(attrs);

        let identifier = href.as_deref().and_then(matrix_mention_identifier);
        if identifier.is_none() && !room_mention {
            collect_composer_inlines_from_nodes(node.children(), mentions, out);
            continue;
        }
        let mut label = String::new();
        collect_plain_text_from_nodes(node.children(), &mut label);
        let display_label = label.strip_prefix('@').unwrap_or(&label).to_owned();
        if display_label.trim().is_empty() {
            continue;
        }
        if let Some(target) = identifier
            .and_then(|target| allowed_editable_mention_target(target, mentions, &display_label))
        {
            out.push(ComposerInline::Mention {
                target,
                display_label,
            });
        } else if room_mention && mentions.mentions_room() {
            out.push(ComposerInline::Mention {
                target: MentionTarget::RoomMention {
                    display_label: display_label.clone(),
                },
                display_label,
            });
        } else {
            collect_composer_inlines_from_nodes(node.children(), mentions, out);
        }
    }
}

fn matrix_mention_identifier(href: &str) -> Option<String> {
    use matrix_sdk::ruma::{MatrixToUri, matrix_uri::MatrixId};
    match MatrixToUri::parse(href).ok()?.id() {
        MatrixId::User(id) => Some(id.to_string()),
        MatrixId::Room(id) => Some(id.to_string()),
        MatrixId::RoomAlias(id) => Some(id.to_string()),
        _ => None,
    }
}

fn allowed_editable_mention_target(
    id: String,
    mentions: &MentionIntent,
    display_label: &str,
) -> Option<MentionTarget> {
    if id.starts_with('@') {
        mentions
            .targets
            .iter()
            .any(|target| matches!(target, MentionTarget::User { user_id, .. } if user_id == &id))
            .then(|| MentionTarget::User {
                user_id: id,
                display_label: display_label.to_owned(),
            })
    } else {
        Some(MentionTarget::Room {
            room_id: id,
            display_label: display_label.to_owned(),
        })
    }
}

fn timeline_item_should_be_hidden(has_renderable_content: bool, is_redacted: bool) -> bool {
    !has_renderable_content && !is_redacted
}

pub(super) fn timeline_item_should_be_hidden_for_key(
    _key: &TimelineKey,
    has_renderable_content: bool,
    is_redacted: bool,
    _thread_root: Option<&str>,
) -> bool {
    timeline_item_should_be_hidden(has_renderable_content, is_redacted)
}

pub(super) fn attachment_reply_for_key(key: &TimelineKey) -> Option<Reply> {
    let TimelineKind::Thread { root_event_id, .. } = &key.kind else {
        return None;
    };
    Some(Reply {
        event_id: matrix_sdk::ruma::EventId::parse(root_event_id).ok()?,
        enforce_thread: EnforceThread::Threaded(ReplyWithinThread::No),
        add_mentions: AddMentions::No,
    })
}

pub(super) fn thread_root_from_original_json(original_json: &serde_json::Value) -> Option<String> {
    let relates_to = original_json.get("content")?.get("m.relates_to")?;
    if relates_to.get("rel_type")?.as_str()? != "m.thread" {
        return None;
    }
    let event_id = relates_to.get("event_id")?.as_str()?.trim();
    (!event_id.is_empty()).then(|| event_id.to_owned())
}

pub(super) fn item_index_for_event_id(items: &[TimelineItem], event_id: &str) -> Option<usize> {
    items
        .iter()
        .position(|item| timeline_item_event_id(item) == Some(event_id))
}

pub(super) fn timeline_item_event_id(item: &TimelineItem) -> Option<&str> {
    match &item.id {
        TimelineItemId::Event { event_id } => Some(event_id.as_str()),
        TimelineItemId::Transaction { .. } | TimelineItemId::Synthetic { .. } => None,
    }
}

pub(super) fn live_event_receipts_from_sdk_items<'a>(
    items: impl IntoIterator<Item = &'a Arc<SdkTimelineItem>>,
) -> Vec<LiveEventReceipts> {
    items
        .into_iter()
        .filter_map(live_event_receipts_from_sdk_item)
        .collect()
}

/// Receipt observation target. Both arms carry the observing timeline's receipt
/// scope and the event IDs the observation replaces in that scope.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum ReceiptObservationTarget {
    /// Bounded compact summaries. A live diff passes an empty `scoped_event_ids`;
    /// an actor start names its initial window.
    Live {
        scope: ReceiptScope,
        scoped_event_ids: Vec<String>,
    },
    /// Authoritative window replacement.
    Authoritative {
        scope: ReceiptScope,
        scoped_event_ids: Vec<String>,
    },
}

/// The receipt scope owned by a timeline key. Room timelines publish the main
/// scope, a permalink/context timeline its own focused scope, and a thread
/// timeline its root's thread scope. The timeline key — not the SDK's resolved
/// receipt thread — is the authority, so a focused permalink whose target is a
/// thread reply still writes only its focused scope.
pub(super) fn receipt_scope_for_timeline_kind(kind: &TimelineKind) -> ReceiptScope {
    match kind {
        TimelineKind::Room { .. } => ReceiptScope::Main,
        TimelineKind::Focused { event_id, .. } => ReceiptScope::Focused {
            event_id: event_id.clone(),
        },
        TimelineKind::Thread { root_event_id, .. } => ReceiptScope::Thread {
            root_event_id: root_event_id.clone(),
        },
    }
}

/// Event IDs of an SDK timeline window, used as the reconcile scope of an
/// actor's initial receipt observation.
pub(super) fn live_event_window_ids_from_sdk_items<'a>(
    items: impl IntoIterator<Item = &'a Arc<SdkTimelineItem>>,
) -> Vec<String> {
    items
        .into_iter()
        .filter_map(|item| match item.kind() {
            TimelineItemKind::Event(event) => event.event_id().map(ToString::to_string),
            TimelineItemKind::Virtual(_) => None,
        })
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

fn profile_actions(profiles: Vec<MatrixUserProfile>) -> Vec<UserProfile> {
    profiles
        .into_iter()
        .map(|profile| {
            let display_label = resolve_people_label(ProfileResolutionInput {
                user_id: Some(profile.user_id.as_str()),
                local_alias: None,
                relevant_room_label: None,
                space_room_label: None,
                payload_label: profile.display_name.as_deref(),
                cached_label: None,
                local_homeserver_label: None,
            })
            .label;
            UserProfile {
                user_id: profile.user_id,
                display_name: profile.display_name,
                display_label: display_label.clone(),
                original_display_label: display_label,
                mention_search_terms: Vec::new(),
                avatar: profile.avatar_mxc_uri.map(|mxc_uri| AvatarImage {
                    mxc_uri,
                    thumbnail: AvatarThumbnailState::NotRequested,
                }),
            }
        })
        .collect()
}

fn profile_actions_to_actions(
    room_id: &str,
    profiles: Vec<MatrixUserProfile>,
) -> (Vec<AppAction>, bool) {
    let profile_actions = profile_actions(profiles);
    let has_profiles = !profile_actions.is_empty();
    let mut actions = Vec::with_capacity(usize::from(has_profiles) * 2);
    if has_profiles {
        actions.push(AppAction::LiveRoomProfilesObserved {
            room_id: room_id.to_owned(),
            profiles: profile_actions.clone(),
        });
        actions.push(AppAction::UserProfilesUpdated {
            profiles: profile_actions,
        });
    }
    (actions, has_profiles)
}

/// #2286: the action pair a receipt observation publishes for the members it
/// looked up, for callers that observed a member's `m.room.member` content
/// change instead of a receipt.
///
/// The room-scoped rows come first, because a receipt label resolves the room
/// profile ahead of the label captured when the receipt was observed.
pub(super) fn room_profile_republication_actions(
    room_id: &str,
    profiles: Vec<MatrixUserProfile>,
) -> Vec<AppAction> {
    profile_actions_to_actions(room_id, profiles).0
}

fn build_receipt_observation_actions(
    room_id: &str,
    scope: ReceiptScope,
    receipts_by_event: Vec<LiveEventReceipts>,
    profiles: Vec<MatrixUserProfile>,
    scoped_event_ids: Vec<String>,
) -> Vec<AppAction> {
    let (mut actions, has_profiles) = profile_actions_to_actions(room_id, profiles);
    actions.reserve(usize::from(has_profiles) + 1);
    actions.push(AppAction::LiveRoomReceiptsWindowReconciled {
        room_id: room_id.to_owned(),
        scope,
        scoped_event_ids,
        receipts_by_event,
    });
    actions
}

fn compact_live_receipt_summaries(
    receipts_by_event: Vec<LiveEventReceipts>,
    own_user_id: Option<&str>,
    ignored_user_ids: &BTreeSet<String>,
) -> Vec<LiveEventReceiptSummaryUpdate> {
    receipts_by_event
        .into_iter()
        .map(|entry| {
            let mut by_user = BTreeMap::new();
            for receipt in entry.receipts {
                if own_user_id.is_some_and(|own| own == receipt.user_id)
                    || ignored_user_ids.contains(&receipt.user_id)
                {
                    continue;
                }
                by_user
                    .entry(receipt.user_id.clone())
                    .and_modify(|existing: &mut LiveReadReceipt| {
                        if receipt.timestamp_ms.unwrap_or_default()
                            >= existing.timestamp_ms.unwrap_or_default()
                        {
                            *existing = receipt.clone();
                        }
                    })
                    .or_insert(receipt);
            }
            let mut readers = by_user.into_values().collect::<Vec<_>>();
            readers.sort_by(|left, right| {
                right
                    .timestamp_ms
                    .unwrap_or_default()
                    .cmp(&left.timestamp_ms.unwrap_or_default())
                    .then_with(|| left.user_id.cmp(&right.user_id))
            });
            let total_count = readers.len() as u64;
            readers.truncate(3);
            LiveEventReceiptSummaryUpdate {
                event_id: entry.event_id,
                readers,
                total_count,
            }
        })
        .collect()
}

fn build_live_receipt_summary_actions(
    room_id: &str,
    scope: ReceiptScope,
    scoped_event_ids: Vec<String>,
    receipts_by_event: Vec<LiveEventReceiptSummaryUpdate>,
    profiles: Vec<MatrixUserProfile>,
) -> Vec<AppAction> {
    let (mut actions, has_profiles) = profile_actions_to_actions(room_id, profiles);
    actions.reserve(usize::from(has_profiles) + 1);
    actions.push(AppAction::LiveRoomReceiptSummariesUpdated {
        room_id: room_id.to_owned(),
        scope,
        scoped_event_ids,
        receipts_by_event,
    });
    actions
}
/// #2795: compact summaries for the represented display rows of the given
/// event ids. Uses the maintained receipt indexes directly instead of
/// materializing every reader and merging/sorting full vectors.
pub(super) fn compact_receipt_summaries_by_row(
    display_projection: &super::display_projection::DisplayProjectionState,
    endpoints: &super::receipt_endpoints::ReceiptEndpointMirror,
    event_ids: impl IntoIterator<Item = String>,
    own_user_id: Option<&matrix_sdk::ruma::UserId>,
    ignored_user_ids: &BTreeSet<String>,
) -> Vec<LiveEventReceiptSummaryUpdate> {
    let mut rows = BTreeSet::new();
    for event_id in event_ids {
        rows.insert(display_projection.receipt_row(&event_id).to_owned());
    }
    rows.into_iter()
        .map(|row_event_id| {
            let mut sources = display_projection.receipt_row_sources(&row_event_id);
            if sources.is_empty() {
                sources.push(row_event_id.clone());
            }
            let (readers, total_count) =
                endpoints.compact_row_summary(&sources, own_user_id, ignored_user_ids, 3);
            LiveEventReceiptSummaryUpdate {
                event_id: row_event_id,
                readers,
                total_count,
            }
        })
        .collect()
}

#[cfg(test)]
pub(super) fn build_live_receipt_observation_actions(
    room_id: &str,
    receipts_by_event: Vec<LiveEventReceipts>,
    profiles: Vec<MatrixUserProfile>,
) -> Vec<AppAction> {
    build_live_receipt_summary_actions(
        room_id,
        ReceiptScope::Main,
        Vec::new(),
        compact_live_receipt_summaries(receipts_by_event, None, &BTreeSet::new()),
        profiles,
    )
}

#[cfg(test)]
pub(super) async fn live_receipt_observation_actions_from_sdk_receipts(
    session: &MatrixClientSession,
    room_id: &str,
    receipts_by_event: Vec<LiveEventReceipts>,
) -> Vec<AppAction> {
    receipt_observation_actions_from_sdk_receipts(
        session,
        room_id,
        receipts_by_event,
        ReceiptObservationTarget::Live {
            scope: ReceiptScope::Main,
            scoped_event_ids: Vec::new(),
        },
        &BTreeSet::new(),
    )
    .await
}

async fn receipt_observation_actions_from_sdk_receipts(
    session: &MatrixClientSession,
    room_id: &str,
    receipts_by_event: Vec<LiveEventReceipts>,
    target: ReceiptObservationTarget,
    ignored_user_ids: &BTreeSet<String>,
) -> Vec<AppAction> {
    match target {
        ReceiptObservationTarget::Live {
            scope,
            scoped_event_ids,
        } => {
            let own_user_id = session.client().user_id().map(|user_id| user_id.to_owned());
            let summaries = compact_live_receipt_summaries(
                receipts_by_event,
                own_user_id.as_ref().map(|user_id| user_id.as_str()),
                ignored_user_ids,
            );
            let lookup_user_ids = summaries
                .iter()
                .flat_map(|entry| entry.readers.iter())
                .map(|receipt| receipt.user_id.clone())
                .collect::<Vec<_>>();
            let receipt_count = summaries
                .iter()
                .map(|entry| entry.total_count as usize)
                .sum();
            let profiles =
                receipt_profiles_for_users(session, room_id, &lookup_user_ids, receipt_count).await;
            build_live_receipt_summary_actions(
                room_id,
                scope,
                scoped_event_ids,
                summaries,
                profiles,
            )
        }
        ReceiptObservationTarget::Authoritative {
            scope,
            scoped_event_ids,
        } => {
            // #2284: the authoritative reconcile never carries an ignored reader.
            let mut receipts_by_event = receipts_by_event;
            if !ignored_user_ids.is_empty() {
                for entry in &mut receipts_by_event {
                    entry
                        .receipts
                        .retain(|receipt| !ignored_user_ids.contains(&receipt.user_id));
                }
            }
            let user_ids = receipts_by_event
                .iter()
                .flat_map(|entry| entry.receipts.iter())
                .map(|receipt| receipt.user_id.clone())
                .collect::<Vec<_>>();
            let receipt_count = receipts_by_event
                .iter()
                .map(|entry| entry.receipts.len())
                .sum();
            let profiles =
                receipt_profiles_for_users(session, room_id, &user_ids, receipt_count).await;
            build_receipt_observation_actions(
                room_id,
                scope,
                receipts_by_event,
                profiles,
                scoped_event_ids,
            )
        }
    }
}

pub(super) async fn prepare_receipt_window_profiles(
    session: &MatrixClientSession,
    room_id: &str,
    window: &mut super::receipt_endpoints::RawReceiptWindow,
    reply: &mut tokio::sync::oneshot::Sender<
        Result<super::receipt_endpoints::RawReceiptWindow, crate::view_scope_lifecycle::ScopeError>,
    >,
) -> bool {
    let users: Vec<_> = window
        .receipts
        .iter()
        .map(|receipt| receipt.user_id.clone())
        .collect();
    window.profiles = tokio::select! {
        biased;
        _ = reply.closed() => return false,
        profiles = receipt_profiles_for_users(session, room_id, &users, window.total_count as usize) => profiles,
    };
    true
}

async fn receipt_profiles_for_users(
    session: &MatrixClientSession,
    room_id: &str,
    user_ids: &[String],
    receipt_count: usize,
) -> Vec<MatrixUserProfile> {
    let requested_user_count = user_ids.iter().collect::<BTreeSet<_>>().len();
    let (profiles, lookup_outcome) = match session
        .room_member_profiles_no_sync(room_id, user_ids)
        .await
    {
        Ok(profiles) if profiles.is_empty() => (profiles, "miss"),
        Ok(profiles) => (profiles, "observed"),
        Err(_) => (Vec::new(), "failed"),
    };
    record_live_receipt_profile_lookup(
        receipt_count,
        requested_user_count,
        profiles.len(),
        lookup_outcome,
    );
    profiles
}

#[expect(
    clippy::too_many_arguments,
    reason = "pre-existing internal signature; grouping its inputs is a separate refactor"
)]
pub(super) async fn emit_receipt_observation_actions(
    session: &MatrixClientSession,
    action_tx: &mpsc::Sender<Vec<AppAction>>,
    timeline_actor_generations: &Arc<TimelineActorGenerationGate>,
    key: &TimelineKey,
    actor_generation: u64,
    room_id: &str,
    ignored_user_ids: &BTreeSet<String>,
    receipts_by_event: Vec<LiveEventReceipts>,
    target: ReceiptObservationTarget,
) -> bool {
    let actions = receipt_observation_actions_from_sdk_receipts(
        session,
        room_id,
        receipts_by_event,
        target,
        ignored_user_ids,
    )
    .await;
    send_generation_fenced(
        action_tx,
        timeline_actor_generations,
        key,
        actor_generation,
        actions,
    )
    .await
}

#[expect(
    clippy::too_many_arguments,
    reason = "pre-existing internal signature; grouping its inputs is a separate refactor"
)]
pub(super) async fn emit_compact_receipt_summary_actions(
    session: &MatrixClientSession,
    action_tx: &mpsc::Sender<Vec<AppAction>>,
    timeline_actor_generations: &Arc<TimelineActorGenerationGate>,
    key: &TimelineKey,
    actor_generation: u64,
    room_id: &str,
    ignored_user_ids: &BTreeSet<String>,
    summaries: Vec<LiveEventReceiptSummaryUpdate>,
    target: ReceiptObservationTarget,
) -> bool {
    let scoped_event_ids = match &target {
        ReceiptObservationTarget::Live {
            scoped_event_ids, ..
        }
        | ReceiptObservationTarget::Authoritative {
            scoped_event_ids, ..
        } => scoped_event_ids,
    };
    if summaries.is_empty() && scoped_event_ids.is_empty() {
        return true;
    }
    let actions = match target {
        ReceiptObservationTarget::Live {
            scope,
            scoped_event_ids,
        } => {
            let lookup_user_ids = summaries
                .iter()
                .flat_map(|entry| entry.readers.iter())
                .map(|receipt| receipt.user_id.clone())
                .collect::<Vec<_>>();
            let receipt_count = summaries
                .iter()
                .map(|entry| entry.total_count as usize)
                .sum();
            let profiles =
                receipt_profiles_for_users(session, room_id, &lookup_user_ids, receipt_count).await;
            build_live_receipt_summary_actions(
                room_id,
                scope,
                scoped_event_ids,
                summaries,
                profiles,
            )
        }
        ReceiptObservationTarget::Authoritative {
            scope,
            scoped_event_ids,
        } => {
            let mut receipts_by_event = summaries
                .into_iter()
                .map(|summary| LiveEventReceipts {
                    event_id: summary.event_id,
                    receipts: summary.readers,
                })
                .collect::<Vec<_>>();
            if !ignored_user_ids.is_empty() {
                for entry in &mut receipts_by_event {
                    entry
                        .receipts
                        .retain(|receipt| !ignored_user_ids.contains(&receipt.user_id));
                }
            }
            let user_ids = receipts_by_event
                .iter()
                .flat_map(|entry| entry.receipts.iter())
                .map(|receipt| receipt.user_id.clone())
                .collect::<Vec<_>>();
            let receipt_count = receipts_by_event
                .iter()
                .map(|entry| entry.receipts.len())
                .sum();
            let profiles =
                receipt_profiles_for_users(session, room_id, &user_ids, receipt_count).await;
            build_receipt_observation_actions(
                room_id,
                scope,
                receipts_by_event,
                profiles,
                scoped_event_ids,
            )
        }
    };
    send_generation_fenced(
        action_tx,
        timeline_actor_generations,
        key,
        actor_generation,
        actions,
    )
    .await
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub(super) async fn emit_live_receipt_observation_actions(
    session: &MatrixClientSession,
    action_tx: &mpsc::Sender<Vec<AppAction>>,
    timeline_actor_generations: &Arc<TimelineActorGenerationGate>,
    key: &TimelineKey,
    actor_generation: u64,
    room_id: &str,
    ignored_user_ids: &BTreeSet<String>,
    receipts_by_event: Vec<LiveEventReceipts>,
) -> bool {
    emit_receipt_observation_actions(
        session,
        action_tx,
        timeline_actor_generations,
        key,
        actor_generation,
        room_id,
        ignored_user_ids,
        receipts_by_event,
        ReceiptObservationTarget::Live {
            scope: receipt_scope_for_timeline_kind(&key.kind),
            // An incremental live diff observed only changes, so it merges.
            scoped_event_ids: Vec::new(),
        },
    )
    .await
}

fn record_live_receipt_profile_lookup(
    receipt_count: usize,
    requested_user_count: usize,
    observed_profile_count: usize,
    lookup_outcome: &'static str,
) {
    record(
        DiagnosticEvent::new(
            DiagnosticLevel::Debug,
            "core.read_receipt_profile",
            "local_lookup",
        )
        .field(DiagnosticField::token("lookup_outcome", lookup_outcome))
        .field(DiagnosticField::count(
            "receipt_count",
            receipt_count as u64,
        ))
        .field(DiagnosticField::count(
            "requested_user_count",
            requested_user_count as u64,
        ))
        .field(DiagnosticField::count(
            "observed_profile_count",
            observed_profile_count as u64,
        ))
        .field(DiagnosticField::boolean("network_lookup_attempted", false)),
    );
}

#[cfg(test)]
pub(super) fn live_event_receipts_from_endpoint_changes(
    changes: std::collections::BTreeMap<String, super::receipt_endpoints::ReceiptEndpointChange>,
    endpoints: &super::receipt_endpoints::ReceiptEndpointMirror,
) -> Vec<LiveEventReceipts> {
    changes
        .into_iter()
        .filter_map(|(event_id, change)| {
            let index = endpoints.readers(&event_id)?;
            if change.before.is_none() && index.total(None) == 0 {
                return None;
            }
            Some(live_event_receipts_from_readers(
                event_id,
                index.window(0, usize::MAX, None),
            ))
        })
        .collect()
}

/// #1783: Publish each receipt entry under the row that represents it.
///
/// Rebuild the visible row's full reader set when one of its policy-hidden
/// endpoints changes. Apply after the display projection has committed.
pub(super) fn receipts_by_row(
    display_projection: &super::display_projection::DisplayProjectionState,
    endpoints: &super::receipt_endpoints::ReceiptEndpointMirror,
    receipts_by_event: Vec<LiveEventReceipts>,
) -> Vec<LiveEventReceipts> {
    let mut carried = receipts_by_event
        .iter()
        .map(|entry| entry.event_id.clone())
        .collect::<HashSet<_>>();
    let mut row_event_ids = receipts_by_event
        .iter()
        .map(|entry| display_projection.receipt_row(&entry.event_id).to_owned())
        .collect::<Vec<_>>();
    row_event_ids.sort();
    row_event_ids.dedup();
    let partners = row_event_ids
        .iter()
        .flat_map(|row_event_id| display_projection.receipt_row_sources(row_event_id))
        .filter(|event_id| carried.insert(event_id.clone()))
        .collect::<Vec<_>>();
    let mut receipts_by_event = receipts_by_event;
    for partner in partners {
        if let Some(readers) = endpoints.readers(&partner) {
            receipts_by_event.push(live_event_receipts_from_readers(
                partner,
                readers.window(0, usize::MAX, None),
            ));
        }
    }
    display_projection.receipts_by_representing_row(receipts_by_event)
}

fn live_event_receipts_from_sdk_item(item: &Arc<SdkTimelineItem>) -> Option<LiveEventReceipts> {
    use matrix_sdk_ui::timeline::TimelineItemKind;

    let event_item = match item.kind() {
        TimelineItemKind::Event(event_item) => event_item,
        TimelineItemKind::Virtual(_) => return None,
    };
    let event_id = event_item.event_id()?.to_string();
    let snapshot = event_item.read_receipt_snapshot();
    if snapshot.is_empty() {
        return None;
    }
    Some(live_event_receipts_from_readers(event_id, snapshot.iter()))
}

pub(super) fn live_event_receipts_from_readers<'a>(
    event_id: String,
    readers: impl Iterator<
        Item = (
            &'a matrix_sdk::ruma::OwnedUserId,
            &'a matrix_sdk::ruma::events::receipt::Receipt,
        ),
    >,
) -> LiveEventReceipts {
    let receipts = readers
        .map(|(user_id, receipt)| LiveReadReceipt {
            user_id: user_id.to_string(),
            display_name: None,
            original_display_label: String::new(),
            avatar: None,
            timestamp_ms: receipt.ts.map(|timestamp| timestamp.0.into()),
        })
        .collect::<Vec<_>>();

    LiveEventReceipts { event_id, receipts }
}

/// Convert a single SDK `TimelineItem` to our `TimelineItem` DTO.
pub fn sdk_item_to_timeline_item(
    key: &TimelineKey,
    item: &Arc<SdkTimelineItem>,
    own_user_id: Option<&matrix_sdk::ruma::UserId>,
) -> TimelineItem {
    sdk_item_to_timeline_item_with_send_states(key, item, own_user_id, None, None, None)
}

/// Build the closed room-key request presentation state for an event
/// (issue #460). Only closed tokens cross the wire.
fn request_state_for_item(
    key_request_states: Option<&std::collections::BTreeMap<String, KeyRequestUiState>>,
    withheld_codes: Option<&std::collections::BTreeMap<(String, String), &'static str>>,
    key: &TimelineKey,
    event_item: &matrix_sdk_ui::timeline::EventTimelineItem,
) -> Option<RoomKeyRequestStateDto> {
    let event_id = event_item.event_id()?.to_string();
    let state = key_request_states?.get(&event_id)?;
    let withheld_code = state
        .withheld_code
        .and_then(key_request_withheld_code_token)
        .or_else(|| {
            let session = event_item
                .content()
                .as_unable_to_decrypt()
                .and_then(|utd| {
                    let matrix_sdk_ui::timeline::EncryptedMessage::MegolmV1AesSha2 {
                        session_id,
                        ..
                    } = utd
                    else {
                        return None;
                    };
                    Some(session_id.as_str())
                })?;
            withheld_codes?
                .get(&(key.room_id().to_owned(), session.to_owned()))
                .copied()
                .and_then(key_request_withheld_code_token)
        });
    Some(RoomKeyRequestStateDto {
        stage: key_request_stage_token(state.stage),
        withheld_code,
    })
}

/// Map an internal stage literal to the closed wire token. Internal stages
/// are compile-time literals only; the fallback keeps the wire contract closed
/// even if a future literal is added before the mapping is extended.
pub(super) fn key_request_stage_token(stage: &str) -> RoomKeyRequestStage {
    match stage {
        "sent" => RoomKeyRequestStage::Sent,
        "automatic" => RoomKeyRequestStage::Automatic,
        "still_waiting" => RoomKeyRequestStage::StillWaiting,
        "withheld" => RoomKeyRequestStage::Withheld,
        "decryption_recovered" => RoomKeyRequestStage::DecryptionRecovered,
        "send_failed" => RoomKeyRequestStage::SendFailed,
        _ => RoomKeyRequestStage::StillWaiting,
    }
}

/// Map an internal withheld-code literal to the closed wire token.
pub(super) fn key_request_withheld_code_token(code: &str) -> Option<RoomKeyRequestWithheldCode> {
    match code {
        "blacklisted" => Some(RoomKeyRequestWithheldCode::Blacklisted),
        "unverified" => Some(RoomKeyRequestWithheldCode::Unverified),
        "unauthorised" => Some(RoomKeyRequestWithheldCode::Unauthorised),
        "unavailable" => Some(RoomKeyRequestWithheldCode::Unavailable),
        _ => None,
    }
}

/// #1704: the event kinds a user may pin: messages, media, stickers, polls and
/// undecryptable messages. State events, room notices, calls, redactions and
/// unknown or malformed message-like events are not pinnable.
pub(super) fn is_pinnable_content(content: &TimelineItemContent) -> bool {
    use matrix_sdk_ui::timeline::MsgLikeKind;
    let TimelineItemContent::MsgLike(msg_like) = content else {
        return false;
    };
    matches!(
        msg_like.kind,
        MsgLikeKind::Message(_)
            | MsgLikeKind::Sticker(_)
            | MsgLikeKind::Poll(_)
            | MsgLikeKind::UnableToDecrypt(_)
    )
}

pub(super) fn poll_from_sdk(
    poll_state: &matrix_sdk_ui::timeline::PollState,
    creator: &matrix_sdk::ruma::UserId,
    own_user_id: Option<&matrix_sdk::ruma::UserId>,
    has_event_id: bool,
    is_redacted: bool,
) -> TimelinePoll {
    let result = poll_state.results();
    let kind = match result.kind {
        matrix_sdk::ruma::events::poll::start::PollKind::Undisclosed => PollKind::Undisclosed,
        _ => PollKind::Disclosed,
    };
    let options = result
        .answers
        .into_iter()
        .map(|answer| PollOptionSpec {
            id: answer.id,
            text: answer.text,
        })
        .collect();
    let votes: BTreeMap<String, Vec<String>> = result
        .votes
        .into_iter()
        .map(|(answer_id, voters)| {
            (
                answer_id,
                voters.into_iter().map(|user| user.to_string()).collect(),
            )
        })
        .collect();
    let max_selections = u8::try_from(result.max_selections).unwrap_or(u8::MAX);
    let ended_at_ms = result.end_time.map(|ts| ts.0.into());
    project_poll_from_votes(
        result.question,
        kind,
        max_selections,
        options,
        &votes,
        Some(creator.as_str()),
        own_user_id.map(matrix_sdk::ruma::UserId::as_str),
        ended_at_ms,
        result.has_been_edited,
        has_event_id,
        is_redacted,
    )
}

pub(super) fn sdk_item_to_timeline_item_with_send_states(
    key: &TimelineKey,
    item: &Arc<SdkTimelineItem>,
    own_user_id: Option<&matrix_sdk::ruma::UserId>,
    recovery: Option<&std::collections::BTreeMap<String, super::recovery_model::RecoveryOperation>>,
    key_request_states: Option<&std::collections::BTreeMap<String, KeyRequestUiState>>,
    withheld_codes: Option<&std::collections::BTreeMap<(String, String), &'static str>>,
) -> TimelineItem {
    use matrix_sdk_ui::timeline::{TimelineItemKind, VirtualTimelineItem};

    match &item.kind() {
        TimelineItemKind::Event(event_item) => {
            // Stable identity: remote event_id when known, otherwise transaction_id.
            let transaction_id = event_item.transaction_id().map(|txn_id| txn_id.to_string());
            let id = if let Some(event_id) = event_item.event_id() {
                TimelineItemId::Event {
                    event_id: event_id.to_string(),
                }
            } else if let Some(txn_id) = transaction_id.as_ref() {
                TimelineItemId::Transaction {
                    transaction_id: txn_id.clone(),
                }
            } else {
                // Fallback: use the internal unique_id as a synthetic id.
                TimelineItemId::Synthetic {
                    synthetic_id: item.unique_id().0.clone(),
                }
            };

            let sender = Some(event_item.sender().to_string());
            let sender_profile = event_item.sender_profile();
            let sender_label = timeline_sender_label_from_profile(sender_profile);
            let sender_avatar = timeline_sender_avatar_from_profile(sender_profile);
            let timestamp_ms = Some(event_item.timestamp().0.into());

            let content = event_item.content();
            let message_projection = Some(message_projection_from_timeline_content(content));
            let body = message_projection
                .as_ref()
                .and_then(|projection| projection.body.clone());
            let notice_i18n = message_projection
                .as_ref()
                .and_then(|projection| projection.notice_i18n.clone());
            let notice_category = notice_category(content);
            let actionable_body = message_projection
                .as_ref()
                .filter(|projection| projection.body_is_user_content)
                .and_then(|projection| projection.body.as_deref());
            let has_editable_media_caption = content
                .as_message()
                .is_some_and(|message| msgtype_carries_editable_caption(message.msgtype()));
            let message_kind = message_projection
                .as_ref()
                .map(|projection| projection.message_kind)
                .unwrap_or_default();
            let spoiler_spans = message_projection
                .as_ref()
                .map(|projection| projection.spoiler_spans.clone())
                .unwrap_or_default();
            let media = message_projection
                .as_ref()
                .and_then(|projection| projection.media.clone());
            let formatted = message_projection
                .as_ref()
                .and_then(|projection| projection.formatted.clone());
            let is_redacted = content.is_redacted();
            let poll = content.as_poll().map(|poll_state| {
                poll_from_sdk(
                    poll_state,
                    event_item.sender(),
                    own_user_id,
                    event_item.event_id().is_some(),
                    is_redacted,
                )
            });
            let has_renderable_content =
                timeline_content_is_renderable(body.as_deref(), media.as_ref(), formatted.as_ref())
                    || notice_i18n.is_some()
                    || poll.is_some();
            let can_hold_reactions = content.as_msglike().is_some();
            let can_react = timeline_item_can_react(
                event_item.event_id().is_some(),
                can_hold_reactions,
                is_redacted,
                has_renderable_content,
            );
            let can_redact = timeline_item_can_redact(
                event_item.event_id().is_some(),
                own_user_id
                    .map(|user_id| event_item.sender().as_str() == user_id.as_str())
                    .unwrap_or(false),
                is_redacted,
                has_renderable_content,
            );
            let can_edit = timeline_item_can_edit(
                event_item.event_id().is_some(),
                own_user_id
                    .map(|user_id| event_item.sender().as_str() == user_id.as_str())
                    .unwrap_or(false),
                is_redacted,
                actionable_body.is_some() || has_editable_media_caption,
            );
            let in_reply_to = content.in_reply_to();
            let in_reply_to_event_id = in_reply_to
                .as_ref()
                .map(|details| details.event_id.to_string());
            let reply_quote = in_reply_to
                .as_ref()
                .map(|details| reply_quote_from_details(key.room_id(), details));
            let thread_root = event_item
                .content()
                .thread_root()
                .map(|event_id| event_id.to_string())
                .or_else(|| {
                    content
                        .is_unable_to_decrypt()
                        .then(|| original_json_for_event_item(event_item))
                        .flatten()
                        .and_then(|original_json| thread_root_from_original_json(&original_json))
                });
            let thread_summary = event_item
                .content()
                .thread_summary()
                .map(thread_summary_from_sdk);
            let reactions = content
                .as_msglike()
                .map(|_| reaction_groups_from_sdk(event_item.reactions(), own_user_id))
                .unwrap_or_default();
            let is_edited = content
                .as_message()
                .map(|message| message.is_edited())
                .unwrap_or(false)
                || content
                    .as_poll()
                    .is_some_and(|poll_state| poll_state.is_edit());
            // #1846: a row stores only the SDK's own report. What the user sees
            // is derived from it and the actor's send table at projection time
            // (`SendStateAuthority`), never stored here.
            let send_state = timeline_send_state_from_sdk(event_item.send_state());
            let mut unable_to_decrypt = unable_to_decrypt_from_content(content);
            if let Some(utd) = unable_to_decrypt.as_mut() {
                utd.can_request_keys = event_item.original_json().is_some();
                if let Some(session_id) = utd.session_id.as_deref()
                    && let Some(op) = recovery.and_then(|map| map.get(session_id))
                {
                    utd.recovery_stage =
                        Some(super::recovery_model::stage_token(op.stage()).to_owned());
                    utd.recovery_guidance = op
                        .guidance()
                        .map(super::recovery_model::guidance_token)
                        .map(ToOwned::to_owned);
                }
            }
            let mut actions = message_actions_for_timeline_item(
                key.room_id(),
                &id,
                actionable_body,
                media.is_some(),
                is_redacted,
                is_pinnable_content(content),
            );
            let mut mentioned_user_ids = Vec::new();
            let mut mentions_room = false;
            // Editing uses the effective revision; source/crypto projections
            // deliberately continue to use original_json_for_event_item.
            if let Some(raw) = event_item
                .latest_json()
                .and_then(|raw| serde_json::from_str(raw.json().get()).ok())
            {
                actions.editable_document = composer_document_from_event_json(&raw);
                mentioned_user_ids = mentioned_user_ids_from_event_json(&raw);
                mentions_room = mentions_room_from_event_json(&raw);
            }
            let is_hidden = timeline_item_should_be_hidden_for_key(
                key,
                has_renderable_content,
                is_redacted,
                thread_root.as_deref(),
            );
            let link_ranges =
                link_ranges_for_message_projection(body.as_deref(), formatted.as_ref());

            TimelineItem {
                request_state: request_state_for_item(
                    key_request_states,
                    withheld_codes,
                    key,
                    event_item,
                ),
                id,
                sender,
                sender_label,
                sender_avatar,
                body,
                notice_i18n,
                notice_category,
                message_kind,
                spoiler_spans,
                timestamp_ms,
                in_reply_to_event_id,
                formatted,
                reply_quote,
                thread_root,
                thread_summary,
                media,
                poll,
                link_previews: None,
                remote_gifs: Vec::new(),
                link_ranges,
                mentioned_user_ids,
                mentions_room,
                reactions,
                can_react,
                is_redacted,
                is_hidden,
                can_redact,
                is_edited,
                can_edit,
                unable_to_decrypt,
                actions,
                send_state,
                display_metadata: None,
            }
        }
        TimelineItemKind::Virtual(virtual_item) => {
            let (synthetic_id, timestamp_ms, is_hidden) = match virtual_item {
                VirtualTimelineItem::DateDivider(ts) => {
                    (format!("date-divider-{}", ts.0), Some(ts.0.into()), false)
                }
                VirtualTimelineItem::ReadMarker => ("read-marker".to_owned(), None, true),
                VirtualTimelineItem::TimelineStart => ("timeline-start".to_owned(), None, true),
            };
            TimelineItem {
                request_state: None,
                id: TimelineItemId::Synthetic { synthetic_id },
                sender: None,
                sender_label: None,
                sender_avatar: None,
                body: None,
                notice_i18n: None,
                notice_category: None,
                message_kind: TimelineMessageKind::default(),
                spoiler_spans: Vec::new(),
                timestamp_ms,
                in_reply_to_event_id: None,
                formatted: None,
                reply_quote: None,
                thread_root: None,
                thread_summary: None,
                media: None,
                poll: None,
                link_previews: None,
                remote_gifs: Vec::new(),
                link_ranges: Vec::new(),
                mentioned_user_ids: Vec::new(),
                mentions_room: false,
                reactions: Vec::new(),
                can_react: false,
                is_redacted: false,
                is_hidden,
                can_redact: false,
                is_edited: false,
                can_edit: false,
                unable_to_decrypt: None,
                actions: TimelineMessageActions::default(),
                send_state: None,
                display_metadata: None,
            }
        }
    }
}

/// Event id of a requestable UTD event for automatic key requests (issue
/// #460): decryptable-retry eligible (session known) and the original JSON is
/// available to re-request from.
pub(super) fn thread_auto_requestable_event_id(item: &Arc<SdkTimelineItem>) -> Option<String> {
    let event_item = item.as_event()?;
    let event_id = event_item.event_id()?.to_string();
    let requestable = event_item.content().is_unable_to_decrypt()
        && event_item.original_json().is_some()
        && unable_to_decrypt_from_content(event_item.content())
            .and_then(|utd| utd.session_id)
            .is_some();
    requestable.then_some(event_id)
}

/// Whether a late withheld observation should update/publish a presentation
/// state (issue #460): terminal stages are never regressed, and a stage
/// already settled `withheld` by a diff still gains the typed code when the
/// independent observation arrives later with a different code.
pub(super) fn withheld_update_should_publish(
    stage: &str,
    current_code: Option<&str>,
    new_code: &str,
) -> bool {
    !matches!(stage, "decryption_recovered" | "send_failed")
        && (stage != "withheld" || current_code != Some(new_code))
}

pub(super) fn unable_to_decrypt_from_content(
    content: &TimelineItemContent,
) -> Option<TimelineUnableToDecrypt> {
    let encrypted = content.as_unable_to_decrypt()?;
    let session_id = match encrypted {
        EncryptedMessage::MegolmV1AesSha2 { session_id, .. } => Some(session_id.clone()),
        EncryptedMessage::OlmV1Curve25519AesSha2 { .. } | EncryptedMessage::Unknown => None,
    };
    Some(TimelineUnableToDecrypt {
        reason: if session_id.is_some() {
            TimelineUnableToDecryptReason::MissingRoomKey
        } else {
            TimelineUnableToDecryptReason::Unknown
        },
        session_id,
        can_request_keys: false,
        recovery_stage: None,
        recovery_guidance: None,
    })
}

pub(super) fn decrypt_retry_reason_from_content(
    content: &TimelineItemContent,
) -> DecryptRetryReason {
    unable_to_decrypt_from_content(content)
        .map(|unable_to_decrypt| match unable_to_decrypt.reason {
            TimelineUnableToDecryptReason::MissingRoomKey => DecryptRetryReason::MissingRoomKey,
            TimelineUnableToDecryptReason::Withheld => DecryptRetryReason::Withheld,
            TimelineUnableToDecryptReason::Malformed => DecryptRetryReason::Malformed,
            TimelineUnableToDecryptReason::Unknown => DecryptRetryReason::Unknown,
        })
        .unwrap_or(DecryptRetryReason::Unknown)
}

pub(super) fn thread_summary_from_sdk(
    summary: matrix_sdk_ui::timeline::ThreadSummary,
) -> ThreadSummaryDto {
    let mut dto = ThreadSummaryDto {
        latest_preview_formulas: Vec::new(),
        reply_count: summary.num_replies,
        unread_count: 0,
        latest_event_id: None,
        latest_sender: None,
        latest_sender_label: None,
        latest_body_preview: None,
        latest_timestamp_ms: None,
    };

    if let matrix_sdk_ui::timeline::TimelineDetails::Ready(latest_event) = summary.latest_event {
        dto.latest_event_id = match &latest_event.identifier {
            TimelineEventItemId::EventId(event_id) => Some(event_id.to_string()),
            TimelineEventItemId::TransactionId(_) => None,
        };
        dto.latest_sender = Some(latest_event.sender.to_string());
        dto.latest_sender_label = None;
        dto.latest_body_preview = latest_event.content.as_message().map(|message| {
            mention_marked_message_preview(message.msgtype(), message.body(), message.mentions())
        });
        dto.latest_preview_formulas = latest_event
            .content
            .as_message()
            .map(|message| {
                super::preview_formulas(
                    dto.latest_body_preview.as_deref().unwrap_or_default(),
                    koushi_sdk::formatted_message_html(message.msgtype()),
                )
            })
            .unwrap_or_default();
        dto.latest_timestamp_ms = Some(latest_event.timestamp.0.into());
    }

    dto
}

pub(super) struct MessageProjection {
    pub(super) body: Option<String>,
    pub(super) notice_i18n: Option<TimelineNoticeI18n>,
    pub(super) body_is_user_content: bool,
    pub(super) message_kind: TimelineMessageKind,
    pub(super) spoiler_spans: Vec<TimelineSpoilerSpan>,
    pub(super) media: Option<TimelineMedia>,
    pub(super) formatted: Option<koushi_protocol::event::TimelineFormattedBody>,
}

pub(super) fn link_ranges_for_message_projection(
    body: Option<&str>,
    formatted: Option<&koushi_protocol::event::TimelineFormattedBody>,
) -> Vec<koushi_protocol::event::TimelineLinkRange> {
    match formatted {
        // The stored plain text concatenates block elements, so detection runs
        // on the sanitized HTML with its block boundaries preserved and the
        // offsets are mapped back onto that text (#1596).
        Some(formatted_body) => extract_formatted_link_ranges(&formatted_body.html),
        None => extract_link_ranges(body.unwrap_or("")),
    }
}

fn reply_quote_openability(
    room_id: &str,
    event_id: &str,
    state: ReplyQuoteState,
) -> (Option<String>, bool) {
    let permalink = crate::event_projection::matrix_to_event_permalink(room_id, event_id);
    let can_open =
        permalink.is_some() && matches!(state, ReplyQuoteState::Ready | ReplyQuoteState::Redacted);
    (permalink, can_open)
}

fn reply_quote_from_details(room_id: &str, details: &InReplyToDetails) -> ReplyQuote {
    match &details.event {
        TimelineDetails::Ready(event) => reply_quote_from_embedded_event(room_id, details, event),
        // SDK details are an input, not the authority: the owning actor's
        // reply quote hydration settles unresolved originals (#1120).
        TimelineDetails::Unavailable | TimelineDetails::Pending | TimelineDetails::Error(_) => {
            super::reply_quote_hydration::placeholder_quote(
                details.event_id.as_str(),
                ReplyQuoteState::Loading,
            )
        }
    }
}

/// Project a reply quote from an original this actor already holds as a
/// `TimelineItem`. Returns `None` while the original cannot be rendered yet
/// (undecryptable), so the caller keeps the quote unresolved.
#[cfg(test)]
pub(super) fn reply_quote_from_timeline_item(
    room_id: &str,
    event_id: &str,
    item: &TimelineItem,
) -> Option<ReplyQuote> {
    reply_quote_from_timeline_item_with_media(room_id, event_id, item, None)
}

/// #1769: a lookup can know the original's media kind (a sticker) that the
/// public `TimelineItem` does not carry, so the hydration ledger supplies it.
pub(super) fn reply_quote_from_timeline_item_with_media(
    room_id: &str,
    event_id: &str,
    item: &TimelineItem,
    media: Option<ReplyQuoteMedia>,
) -> Option<ReplyQuote> {
    let media = media.or_else(|| {
        item.media
            .as_ref()
            .map(reply_quote_media_from_timeline_media)
    });
    let sender = item.sender.clone();
    if item.is_redacted {
        let (permalink, can_open) =
            reply_quote_openability(room_id, event_id, ReplyQuoteState::Redacted);
        return Some(ReplyQuote {
            event_id: event_id.to_owned(),
            sender,
            sender_label: item.sender_label.clone(),
            body_preview: None,
            formatted: None,
            mentioned_user_ids: Vec::new(),
            media: None,
            permalink,
            can_open,
            state: ReplyQuoteState::Redacted,
        });
    }
    if item.unable_to_decrypt.is_some() {
        return None;
    }
    let (body_preview, formatted) = if item.notice_i18n.is_some() {
        (None, None)
    } else {
        let source = match media.as_ref().map(|media| media.kind) {
            // A captionless image or video keeps no preview; React renders the
            // localized kind label from the descriptor (#1769).
            Some(
                ReplyQuoteMediaKind::Image
                | ReplyQuoteMediaKind::Sticker
                | ReplyQuoteMediaKind::Video,
            ) => item.body.as_deref(),
            _ => item
                .body
                .as_deref()
                .or_else(|| item.media.as_ref().map(|media| media.filename.as_str())),
        };
        (
            reply_quote_body_preview(source, item.formatted.as_ref(), &item.spoiler_spans),
            item.formatted
                .as_ref()
                .map(reply_quote_formatted_body_from_timeline),
        )
    };
    let state = if media.is_some() || body_preview.is_some() || formatted.is_some() {
        ReplyQuoteState::Ready
    } else {
        ReplyQuoteState::Unsupported
    };
    let (permalink, can_open) = reply_quote_openability(room_id, event_id, state);
    Some(ReplyQuote {
        event_id: event_id.to_owned(),
        sender,
        sender_label: item.sender_label.clone(),
        body_preview,
        formatted,
        mentioned_user_ids: item.mentioned_user_ids.clone(),
        media,
        permalink,
        can_open,
        state,
    })
}

fn reply_quote_from_embedded_event(
    room_id: &str,
    details: &InReplyToDetails,
    event: &EmbeddedEvent,
) -> ReplyQuote {
    let sender = Some(event.sender.to_string());
    let sender_label = timeline_sender_label_from_profile(&event.sender_profile);
    if event.content.is_redacted() {
        let event_id = details.event_id.as_str();
        let (permalink, can_open) =
            reply_quote_openability(room_id, event_id, ReplyQuoteState::Redacted);
        return ReplyQuote {
            event_id: event_id.to_owned(),
            sender,
            sender_label,
            body_preview: None,
            formatted: None,
            mentioned_user_ids: Vec::new(),
            media: None,
            permalink,
            can_open,
            state: ReplyQuoteState::Redacted,
        };
    }

    let projection = if let Some(sticker) = event.content.as_sticker() {
        Some(sticker_projection_from_body(&sticker.content().body))
    } else {
        event
            .content
            .as_message()
            .map(|msg| message_projection_from_msgtype(msg.msgtype(), msg.body()))
    };
    let media = reply_quote_media_from_content(&event.content);
    // #1328: the SDK already resolved the quoted message's `m.mentions`; the
    // quote preview needs them to mark the same anchors the quoted row pills.
    let mentioned_user_ids = event
        .content
        .as_message()
        .and_then(|msg| msg.mentions())
        .map(|mentions| {
            mentions
                .user_ids
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let quote = match media {
        Some(media) => reply_quote_from_message_projection_with_media(
            room_id,
            details.event_id.as_ref(),
            sender,
            projection,
            mentioned_user_ids,
            Some(media),
        ),
        None => reply_quote_from_message_projection(
            room_id,
            details.event_id.as_ref(),
            sender,
            projection,
            mentioned_user_ids,
        ),
    };
    ReplyQuote {
        sender_label,
        ..quote
    }
}

fn reply_quote_from_message_projection(
    room_id: &str,
    event_id: &str,
    sender: Option<String>,
    projection: Option<MessageProjection>,
    mentioned_user_ids: Vec<String>,
) -> ReplyQuote {
    let media = projection
        .as_ref()
        .and_then(|projection| projection.media.as_ref())
        .map(reply_quote_media_from_timeline_media);
    reply_quote_from_message_projection_with_media(
        room_id,
        event_id,
        sender,
        projection,
        mentioned_user_ids,
        media,
    )
}

fn reply_quote_from_message_projection_with_media(
    room_id: &str,
    event_id: &str,
    sender: Option<String>,
    projection: Option<MessageProjection>,
    mentioned_user_ids: Vec<String>,
    media: Option<ReplyQuoteMedia>,
) -> ReplyQuote {
    let body_preview = projection.as_ref().and_then(|projection| {
        reply_quote_preview_from_message_projection(projection, media.as_ref())
    });
    let formatted = projection
        .as_ref()
        .and_then(|projection| projection.formatted.as_ref())
        .map(reply_quote_formatted_body_from_timeline);
    let state = if media.is_some() || body_preview.is_some() || formatted.is_some() {
        ReplyQuoteState::Ready
    } else {
        ReplyQuoteState::Unsupported
    };

    let (permalink, can_open) = reply_quote_openability(room_id, event_id, state);
    ReplyQuote {
        event_id: event_id.to_owned(),
        sender,
        sender_label: None,
        body_preview,
        formatted,
        mentioned_user_ids,
        media,
        permalink,
        can_open,
        state,
    }
}

fn reply_quote_media_from_timeline_media(media: &TimelineMedia) -> ReplyQuoteMedia {
    let kind = match media.kind {
        TimelineMediaKind::Image => ReplyQuoteMediaKind::Image,
        TimelineMediaKind::Video => ReplyQuoteMediaKind::Video,
        TimelineMediaKind::File => ReplyQuoteMediaKind::File,
        TimelineMediaKind::Audio => ReplyQuoteMediaKind::Audio,
        TimelineMediaKind::Sticker => ReplyQuoteMediaKind::Sticker,
    };
    ReplyQuoteMedia {
        kind,
        animated: is_animated_media(media.mimetype.as_deref(), &media.filename),
        width: media.width,
        height: media.height,
        has_thumbnail_source: media.thumbnail.is_some(),
        source_revision: crate::display_demand::display_source_revision(&media.source.mxc_uri),
    }
}

fn reply_quote_media_from_sticker(
    info: &matrix_sdk::ruma::events::room::ImageInfo,
    body: &str,
    source: &matrix_sdk::ruma::events::sticker::StickerMediaSource,
) -> ReplyQuoteMedia {
    let identity = match source {
        matrix_sdk::ruma::events::sticker::StickerMediaSource::Plain(uri) => uri.as_str(),
        matrix_sdk::ruma::events::sticker::StickerMediaSource::Encrypted(file) => file.url.as_str(),
        _ => "",
    };
    ReplyQuoteMedia {
        kind: ReplyQuoteMediaKind::Sticker,
        animated: is_animated_media(info.mimetype.as_deref(), body),
        width: uint_to_u64(info.width.as_ref()),
        height: uint_to_u64(info.height.as_ref()),
        has_thumbnail_source: info.thumbnail_source.is_some(),
        source_revision: crate::display_demand::display_source_revision(identity),
    }
}

/// GIF and WebP are the animated image types Element renders as a static
/// thumbnail in a quote (#1769); the renderer must not inspect the filename.
fn is_animated_media(mimetype: Option<&str>, filename: &str) -> bool {
    if matches!(mimetype, Some("image/gif" | "image/webp")) {
        return true;
    }
    let filename = filename.to_ascii_lowercase();
    filename.ends_with(".gif") || filename.ends_with(".webp")
}

fn reply_quote_formatted_body_from_timeline(
    formatted: &koushi_protocol::event::TimelineFormattedBody,
) -> ReplyQuoteFormattedBody {
    ReplyQuoteFormattedBody {
        html: formatted.html.clone(),
        plain_text: formatted.plain_text.clone(),
        code_blocks: formatted
            .code_blocks
            .iter()
            .map(|block| ReplyQuoteCodeBlock {
                language: block.language.clone(),
                body: block.body.clone(),
            })
            .collect(),
    }
}

fn reply_quote_preview_from_message_projection(
    projection: &MessageProjection,
    media: Option<&ReplyQuoteMedia>,
) -> Option<String> {
    let source = match media.map(|media| media.kind) {
        Some(
            ReplyQuoteMediaKind::Image | ReplyQuoteMediaKind::Sticker | ReplyQuoteMediaKind::Video,
        ) => projection.body.as_deref(),
        _ => projection.body.as_deref().or_else(|| {
            projection
                .media
                .as_ref()
                .map(|media| media.filename.as_str())
        }),
    };
    reply_quote_body_preview(
        source,
        projection.formatted.as_ref(),
        &projection.spoiler_spans,
    )
}

fn reply_quote_body_preview(
    source: Option<&str>,
    formatted: Option<&koushi_protocol::event::TimelineFormattedBody>,
    spoiler_spans: &[TimelineSpoilerSpan],
) -> Option<String> {
    let masked = formatted
        .map(|body| body.plain_text.as_str())
        .or(source)
        .and_then(|text| mask_spoiler_spans(text, spoiler_spans));
    collapsed_preview(masked.as_deref().or(source)?, REPLY_QUOTE_PREVIEW_MAX_CHARS)
}

/// #2041: which class of state change a notice row reports, when the
/// "show room and member changes" preference governs it.
///
/// A ban or a kick is a moderation action, so it is deliberately not a class:
/// hiding it would make a ban look permanent. Encryption and a room upgrade are
/// neither a membership nor a profile change, so they never reach this
/// decision.
fn notice_category(content: &TimelineItemContent) -> Option<TimelineNoticeCategory> {
    match content {
        TimelineItemContent::ProfileChange(_) => Some(TimelineNoticeCategory::Profile),
        TimelineItemContent::MembershipChange(change) => {
            membership_notice_category(change.change())
        }
        _ => None,
    }
}

fn membership_notice_category(change: Option<MembershipChange>) -> Option<TimelineNoticeCategory> {
    // An explicit hideable set, not a catch-all: `None` means no membership
    // change happened (a member event that restates the same membership), and
    // `Error`/`NotImplemented` are rows this build does not understand. None of
    // the three may be hidden.
    match change {
        Some(
            MembershipChange::Joined
            | MembershipChange::Left
            | MembershipChange::Invited
            | MembershipChange::InvitationAccepted
            | MembershipChange::InvitationRejected
            | MembershipChange::InvitationRevoked
            | MembershipChange::Knocked
            | MembershipChange::KnockAccepted
            | MembershipChange::KnockRetracted
            | MembershipChange::KnockDenied,
        ) => Some(TimelineNoticeCategory::Membership),
        _ => None,
    }
}

fn message_projection_from_timeline_content(content: &TimelineItemContent) -> MessageProjection {
    if let Some(message) = content.as_message() {
        return message_projection_from_msgtype(message.msgtype(), message.body());
    }

    match content {
        TimelineItemContent::MembershipChange(change) => membership_change_projection(
            &change
                .display_name()
                .unwrap_or_else(|| change.user_id().to_string()),
            change.change(),
        ),
        TimelineItemContent::ProfileChange(change) => profile_change_projection(change),
        TimelineItemContent::OtherState(state) => other_state_projection(state.content()),
        TimelineItemContent::FailedToParseState { .. }
        | TimelineItemContent::FailedToParseMessageLike { .. } => localized_notice_projection(
            TimelineNoticeI18nKey::MalformedEvent,
            "This event could not be read.",
        ),
        TimelineItemContent::CallInvite | TimelineItemContent::RtcNotification { .. } => {
            localized_notice_projection(
                TimelineNoticeI18nKey::Call,
                "Call (not available in Koushi)",
            )
        }
        TimelineItemContent::MsgLike(_) => {
            if let Some(sticker) = content.as_sticker() {
                sticker_projection_from_content(sticker.content())
            } else if content.is_unable_to_decrypt() {
                localized_notice_projection(
                    TimelineNoticeI18nKey::UnableToDecrypt,
                    "Unable to decrypt message",
                )
            } else if let Some(poll_state) = content.as_poll() {
                let mut projection = non_user_content_projection(&poll_state.results().question);
                projection.message_kind = TimelineMessageKind::Text;
                projection
            } else if content.as_live_location_state().is_some() {
                localized_notice_projection(
                    TimelineNoticeI18nKey::LiveLocation,
                    "Live location (not available yet)",
                )
            } else if content.is_redacted() {
                hidden_content_projection()
            } else {
                localized_notice_projection(
                    TimelineNoticeI18nKey::UnsupportedMessage,
                    "This message cannot be displayed yet.",
                )
            }
        }
    }
}

fn hidden_content_projection() -> MessageProjection {
    let mut projection = non_user_content_projection("");
    projection.body = None;
    projection
}

pub(super) fn localized_notice_projection(
    key: TimelineNoticeI18nKey,
    body: &str,
) -> MessageProjection {
    let mut projection = non_user_content_projection(body);
    projection.message_kind = TimelineMessageKind::Notice;
    projection.notice_i18n = Some(TimelineNoticeI18n {
        key,
        old_name: None,
        new_name: None,
        value: None,
        replacement_room_id: None,
    });
    projection
}

fn other_state_projection(state: &AnyOtherStateEventContentChange) -> MessageProjection {
    use AnyOtherStateEventContentChange as S;
    match state {
        S::RoomName(change) => room_name_notice_projection(change),
        S::RoomTopic(StateEventContentChange::Original {
            content,
            prev_content,
        }) => {
            let (key, body) = if content.topic.trim().is_empty() {
                (
                    TimelineNoticeI18nKey::RoomTopicRemoved,
                    "removed the room topic".to_owned(),
                )
            } else if prev_content.as_ref().is_some_and(|old| {
                old.topic
                    .as_deref()
                    .is_some_and(|topic| !topic.trim().is_empty())
            }) {
                (
                    TimelineNoticeI18nKey::RoomTopicChanged,
                    format!("changed the room topic to {}", content.topic),
                )
            } else {
                (
                    TimelineNoticeI18nKey::RoomTopicSet,
                    format!("set the room topic to {}", content.topic),
                )
            };
            let mut projection = localized_notice_projection(key, &body);
            projection.notice_i18n.as_mut().unwrap().value = Some(content.topic.clone());
            projection
        }
        S::RoomAvatar(StateEventContentChange::Original { content, .. }) => {
            if content.url.is_some() {
                localized_notice_projection(
                    TimelineNoticeI18nKey::RoomAvatarChanged,
                    "changed the room avatar",
                )
            } else {
                localized_notice_projection(
                    TimelineNoticeI18nKey::RoomAvatarRemoved,
                    "removed the room avatar",
                )
            }
        }
        S::RoomThirdPartyInvite(StateEventContentChange::Original { content, .. })
            if !content.display_name.trim().is_empty() =>
        {
            let mut projection = localized_notice_projection(
                TimelineNoticeI18nKey::RoomThirdPartyInvite,
                &format!("invited {}", content.display_name),
            );
            projection.notice_i18n.as_mut().unwrap().value = Some(content.display_name.clone());
            projection
        }
        S::RoomTombstone(StateEventContentChange::Original { content, .. }) => {
            let mut projection = localized_notice_projection(
                TimelineNoticeI18nKey::RoomUpgraded,
                "replaced this room",
            );
            projection.notice_i18n.as_mut().unwrap().replacement_room_id =
                Some(content.replacement_room.to_string());
            projection
        }
        S::RoomPinnedEvents(StateEventContentChange::Original {
            content,
            prev_content,
        }) => pinned_events_notice_projection(content, prev_content.as_ref()),
        S::RoomPinnedEvents(_) => state_event_notice_projection("m.room.pinned_events"),
        S::RoomCreate(_)
        | S::RoomEncryption(_)
        | S::RoomGuestAccess(_)
        | S::RoomHistoryVisibility(_)
        | S::RoomJoinRules(_)
        | S::RoomPowerLevels(_)
        | S::SpaceParent(_) => state_event_notice_projection(&state.event_type().to_string()),
        // Element X also filters alias, hierarchy, moderation and custom state.
        // No row is removed from the SDK cache: only its conversation body is empty.
        S::PolicyRuleRoom(_)
        | S::PolicyRuleServer(_)
        | S::PolicyRuleUser(_)
        | S::RoomCanonicalAlias(_)
        | S::RoomServerAcl(_)
        | S::SpaceChild(_)
        | S::_Custom { .. }
        | S::RoomTopic(_)
        | S::RoomAvatar(_)
        | S::RoomThirdPartyInvite(_)
        | S::RoomTombstone(_) => hidden_content_projection(),
    }
}

pub(super) fn sticker_projection_from_body(body: &str) -> MessageProjection {
    let body = body.trim();
    MessageProjection {
        body: (!body.is_empty()).then(|| body.to_owned()),
        notice_i18n: None,
        body_is_user_content: true,
        message_kind: TimelineMessageKind::Text,
        spoiler_spans: Vec::new(),
        media: None,
        formatted: None,
    }
}

pub(super) fn sticker_projection_from_content(
    content: &matrix_sdk::ruma::events::sticker::StickerEventContent,
) -> MessageProjection {
    use matrix_sdk::ruma::events::sticker::StickerMediaSource;

    let body = content.body.trim();
    let source = match &content.source {
        StickerMediaSource::Plain(uri) => Some(TimelineMediaSource {
            mxc_uri: uri.to_string(),
            encrypted: false,
            encryption_version: None,
        }),
        StickerMediaSource::Encrypted(file) => Some(TimelineMediaSource {
            mxc_uri: file.url.to_string(),
            encrypted: true,
            encryption_version: Some(file.info.version().to_owned()),
        }),
        _ => None,
    };
    let info = &content.info;
    let media = source.map(|source| TimelineMedia {
        source_revision: crate::display_demand::display_source_revision(&source.mxc_uri),
        kind: TimelineMediaKind::Sticker,
        filename: if body.is_empty() {
            "sticker".to_owned()
        } else {
            body.to_owned()
        },
        source,
        mimetype: info.mimetype.clone(),
        size: uint_to_u64(info.size.as_ref()),
        width: uint_to_u64(info.width.as_ref()),
        height: uint_to_u64(info.height.as_ref()),
        thumbnail: timeline_media_thumbnail_from_sdk(
            info.thumbnail_source.as_ref(),
            info.thumbnail_info.as_deref(),
        ),
        document_version: None,
    });
    MessageProjection {
        body: (!body.is_empty()).then(|| body.to_owned()),
        notice_i18n: None,
        body_is_user_content: true,
        message_kind: TimelineMessageKind::Text,
        spoiler_spans: Vec::new(),
        media,
        formatted: None,
    }
}

/// #1591: Element Web diffs the two pinned lists, so a single pin and a single
/// unpin read as such. Bulk, mixed, and unreadable changes keep the generic
/// notice, and a missing previous state is an empty list so the first pin in a
/// room still reads as a pin.
fn pinned_events_notice_projection(
    content: &RoomPinnedEventsEventContent,
    prev_content: Option<&PossiblyRedactedRoomPinnedEventsEventContent>,
) -> MessageProjection {
    let previous: BTreeSet<&OwnedEventId> = match prev_content {
        None => BTreeSet::new(),
        Some(previous) => match previous.pinned.as_deref() {
            Some(previous) => previous.iter().collect(),
            // A redacted previous list cannot be diffed.
            None => return state_event_notice_projection("m.room.pinned_events"),
        },
    };
    let current: BTreeSet<&OwnedEventId> = content.pinned.iter().collect();
    let added = current.difference(&previous).count();
    let removed = previous.difference(&current).count();
    match (added, removed) {
        (1, 0) => localized_notice_projection(
            TimelineNoticeI18nKey::RoomPinnedEventPinned,
            "pinned a message",
        ),
        (0, 1) => localized_notice_projection(
            TimelineNoticeI18nKey::RoomPinnedEventUnpinned,
            "unpinned a message",
        ),
        _ => state_event_notice_projection("m.room.pinned_events"),
    }
}

fn state_event_notice_projection(event_type: &str) -> MessageProjection {
    MessageProjection {
        body: {
            let body = state_event_notice_body(event_type);
            (!body.is_empty()).then(|| body.into_owned())
        },
        notice_i18n: state_event_notice_i18n(event_type).map(|key| TimelineNoticeI18n {
            value: None,
            replacement_room_id: None,
            key,
            old_name: None,
            new_name: None,
        }),
        body_is_user_content: false,
        message_kind: TimelineMessageKind::Notice,
        spoiler_spans: Vec::new(),
        media: None,
        formatted: None,
    }
}

fn state_event_notice_body(event_type: &str) -> Cow<'_, str> {
    match event_type {
        "m.room.create" => Cow::Borrowed("created the room"),
        "m.room.power_levels" => Cow::Borrowed("updated room permissions"),
        "m.room.guest_access" => Cow::Borrowed("updated guest access"),
        "m.room.encryption" => Cow::Borrowed("enabled room encryption"),
        "m.space.parent" => Cow::Borrowed("updated the parent space"),
        "m.room.join_rules" => Cow::Borrowed("updated join rules"),
        "m.room.history_visibility" => Cow::Borrowed("updated history visibility"),
        "m.room.pinned_events" => Cow::Borrowed("updated pinned messages"),
        _ => Cow::Borrowed(""),
    }
}

fn state_event_notice_i18n(event_type: &str) -> Option<TimelineNoticeI18nKey> {
    match event_type {
        "m.room.create" => Some(TimelineNoticeI18nKey::RoomCreate),
        "m.room.power_levels" => Some(TimelineNoticeI18nKey::RoomPowerLevels),
        "m.room.guest_access" => Some(TimelineNoticeI18nKey::RoomGuestAccess),
        "m.room.encryption" => Some(TimelineNoticeI18nKey::RoomEncryption),
        "m.space.parent" => Some(TimelineNoticeI18nKey::SpaceParent),
        "m.room.join_rules" => Some(TimelineNoticeI18nKey::RoomJoinRules),
        "m.room.history_visibility" => Some(TimelineNoticeI18nKey::RoomHistoryVisibility),
        "m.room.pinned_events" => Some(TimelineNoticeI18nKey::RoomPinnedEvents),
        _ => None,
    }
}

fn room_name_notice_projection(
    change: &StateEventContentChange<RoomNameEventContent>,
) -> MessageProjection {
    let (body, notice_i18n) = match change {
        StateEventContentChange::Original {
            content,
            prev_content,
        } => {
            let current_name = content.name.as_str();
            let previous_name = prev_content
                .as_ref()
                .and_then(|content| content.name.as_deref())
                .filter(|name| !name.trim().is_empty());

            if current_name.trim().is_empty() {
                (
                    "removed the room name".to_owned(),
                    TimelineNoticeI18n {
                        value: None,
                        replacement_room_id: None,
                        key: TimelineNoticeI18nKey::RoomNameRemoved,
                        old_name: None,
                        new_name: None,
                    },
                )
            } else if previous_name.is_some_and(|previous| previous != current_name) {
                let previous_name = previous_name.expect("previous name was checked");
                (
                    format!("changed the room name from {previous_name} to {current_name}"),
                    TimelineNoticeI18n {
                        value: None,
                        replacement_room_id: None,
                        key: TimelineNoticeI18nKey::RoomNameChanged,
                        old_name: Some(previous_name.to_owned()),
                        new_name: Some(current_name.to_owned()),
                    },
                )
            } else {
                (
                    format!("set the room name to {current_name}"),
                    TimelineNoticeI18n {
                        value: None,
                        replacement_room_id: None,
                        key: TimelineNoticeI18nKey::RoomNameSet,
                        old_name: None,
                        new_name: Some(current_name.to_owned()),
                    },
                )
            }
        }
        StateEventContentChange::Redacted(_) => (
            "changed the room name".to_owned(),
            TimelineNoticeI18n {
                value: None,
                replacement_room_id: None,
                key: TimelineNoticeI18nKey::RoomNameChangedGeneric,
                old_name: None,
                new_name: None,
            },
        ),
    };

    MessageProjection {
        body: Some(body),
        notice_i18n: Some(notice_i18n),
        body_is_user_content: false,
        message_kind: TimelineMessageKind::Notice,
        spoiler_spans: Vec::new(),
        media: None,
        formatted: None,
    }
}

fn membership_change_projection(
    display_name: &str,
    change: Option<MembershipChange>,
) -> MessageProjection {
    let (key, names_target) = match change {
        Some(MembershipChange::Joined) | Some(MembershipChange::InvitationAccepted) => {
            (TimelineNoticeI18nKey::MemberJoined, false)
        }
        Some(MembershipChange::Left) => (TimelineNoticeI18nKey::MemberLeft, false),
        Some(MembershipChange::InvitationRejected) => {
            (TimelineNoticeI18nKey::MemberInvitationRejected, false)
        }
        Some(MembershipChange::Knocked) => (TimelineNoticeI18nKey::MemberKnocked, false),
        Some(MembershipChange::KnockRetracted) => {
            (TimelineNoticeI18nKey::MemberKnockRetracted, false)
        }
        Some(MembershipChange::None) => (TimelineNoticeI18nKey::MemberUpdated, true),
        Some(MembershipChange::Error) | Some(MembershipChange::NotImplemented) | None => {
            (TimelineNoticeI18nKey::MemberChanged, true)
        }
        Some(MembershipChange::Invited) => (TimelineNoticeI18nKey::MemberInvited, true),
        Some(MembershipChange::InvitationRevoked) => {
            (TimelineNoticeI18nKey::MemberInvitationRevoked, true)
        }
        Some(MembershipChange::KnockAccepted) => (TimelineNoticeI18nKey::MemberKnockAccepted, true),
        Some(MembershipChange::KnockDenied) => (TimelineNoticeI18nKey::MemberKnockDenied, true),
        Some(MembershipChange::Kicked) => (TimelineNoticeI18nKey::MemberKicked, true),
        Some(MembershipChange::KickedAndBanned) => {
            (TimelineNoticeI18nKey::MemberKickedAndBanned, true)
        }
        Some(MembershipChange::Banned) => (TimelineNoticeI18nKey::MemberBanned, true),
        Some(MembershipChange::Unbanned) => (TimelineNoticeI18nKey::MemberUnbanned, true),
    };
    MessageProjection {
        body: None,
        notice_i18n: Some(TimelineNoticeI18n {
            key,
            value: names_target.then(|| display_name.to_owned()),
            old_name: None,
            new_name: None,
            replacement_room_id: None,
        }),
        body_is_user_content: false,
        message_kind: TimelineMessageKind::Notice,
        spoiler_spans: Vec::new(),
        media: None,
        formatted: None,
    }
}

fn profile_change_projection(
    change: &matrix_sdk_ui::timeline::MemberProfileChange,
) -> MessageProjection {
    let (key, body) = match (
        change.displayname_change().is_some(),
        change.avatar_url_change().is_some(),
    ) {
        (false, true) => (
            TimelineNoticeI18nKey::ProfileAvatarChanged,
            "changed their profile picture",
        ),
        (true, false) => (
            TimelineNoticeI18nKey::ProfileDisplayNameChanged,
            "changed their display name",
        ),
        (true, true) => (
            TimelineNoticeI18nKey::ProfileDisplayNameAndAvatarChanged,
            "changed their display name and profile picture",
        ),
        (false, false) => (
            TimelineNoticeI18nKey::ProfileUpdated,
            "updated their room profile",
        ),
    };
    localized_notice_projection(key, body)
}

pub(super) fn non_user_content_projection(body: &str) -> MessageProjection {
    MessageProjection {
        body: Some(body.to_owned()),
        notice_i18n: None,
        body_is_user_content: false,
        message_kind: TimelineMessageKind::Notice,
        spoiler_spans: Vec::new(),
        media: None,
        formatted: None,
    }
}

pub(super) fn collapsed_preview(value: &str, max_chars: usize) -> Option<String> {
    let collapsed = value.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        return None;
    }

    if collapsed.chars().count() <= max_chars {
        return Some(collapsed);
    }

    let mut preview = collapsed.chars().take(max_chars).collect::<String>();
    preview.push_str("...");
    Some(preview)
}

pub(super) fn message_projection_from_msgtype(
    msgtype: &MessageType,
    fallback_body: &str,
) -> MessageProjection {
    match msgtype {
        MessageType::Audio(content) => message_projection_from_body_and_formatted(
            content.caption(),
            content.formatted_caption(),
            TimelineMessageKind::Text,
            Some(timeline_media_from_audio(content)),
        ),
        MessageType::Emote(content) => message_projection_from_body_and_formatted(
            Some(fallback_body),
            content.formatted.as_ref(),
            TimelineMessageKind::Emote,
            None,
        ),
        MessageType::File(content) => message_projection_from_body_and_formatted(
            content.caption(),
            content.formatted_caption(),
            TimelineMessageKind::Text,
            Some(timeline_media_from_file(content)),
        ),
        MessageType::Image(content) => message_projection_from_body_and_formatted(
            content.caption(),
            content.formatted_caption(),
            TimelineMessageKind::Text,
            Some(timeline_media_from_image(content)),
        ),
        MessageType::Notice(content) => message_projection_from_body_and_formatted(
            Some(fallback_body),
            content.formatted.as_ref(),
            TimelineMessageKind::Notice,
            None,
        ),
        MessageType::Text(content) => message_projection_from_body_and_formatted(
            Some(fallback_body),
            content.formatted.as_ref(),
            TimelineMessageKind::Text,
            None,
        ),
        MessageType::Video(content) => message_projection_from_body_and_formatted(
            content.caption(),
            content.formatted_caption(),
            TimelineMessageKind::Text,
            Some(timeline_media_from_video(content)),
        ),
        _ => MessageProjection {
            body: Some(fallback_body.to_owned()),
            notice_i18n: None,
            body_is_user_content: true,
            message_kind: TimelineMessageKind::Text,
            spoiler_spans: Vec::new(),
            media: None,
            formatted: None,
        },
    }
}

fn message_projection_from_body_and_formatted(
    body: Option<&str>,
    formatted_body: Option<&FormattedBody>,
    message_kind: TimelineMessageKind,
    media: Option<TimelineMedia>,
) -> MessageProjection {
    let formatted = formatted_body.and_then(project_formatted_body);
    let spoiler_spans = formatted
        .as_ref()
        .map(|projection| projection.spoiler_spans.clone())
        .unwrap_or_default();
    let formatted = formatted.map(|projection| projection.formatted);
    let (body, spoiler_spans) = match (body, formatted.is_some()) {
        (Some(body), false) => {
            let projection = project_plain_body_with_spoilers(body);
            (Some(projection.body), projection.spoiler_spans)
        }
        (Some(body), true) => (Some(body.to_owned()), spoiler_spans),
        (None, _) => (None, spoiler_spans),
    };

    MessageProjection {
        body,
        notice_i18n: None,
        body_is_user_content: true,
        message_kind,
        spoiler_spans,
        media,
        formatted,
    }
}

struct PlainBodyProjection {
    body: String,
    spoiler_spans: Vec<TimelineSpoilerSpan>,
}

fn project_plain_body_with_spoilers(body: &str) -> PlainBodyProjection {
    let mut rendered = String::with_capacity(body.len());
    let mut spoiler_spans = Vec::new();
    let mut index = 0;

    while index < body.len() {
        let rest = &body[index..];
        if let Some(after) = rest.strip_prefix("||")
            && let Some(end) = after.find("||")
        {
            let start_utf16 = rendered.encode_utf16().count();
            rendered.push_str(&after[..end]);
            let end_utf16 = rendered.encode_utf16().count();
            if start_utf16 < end_utf16 {
                spoiler_spans.push(TimelineSpoilerSpan {
                    start_utf16,
                    end_utf16,
                    reason: None,
                });
            }
            index += 2 + end + 2;
            continue;
        }

        let ch = rest
            .chars()
            .next()
            .expect("rest is non-empty while projecting plain body");
        rendered.push(ch);
        index += ch.len_utf8();
    }

    PlainBodyProjection {
        body: rendered,
        spoiler_spans,
    }
}

struct FormattedBodyProjection {
    formatted: koushi_protocol::event::TimelineFormattedBody,
    spoiler_spans: Vec<TimelineSpoilerSpan>,
}

fn project_formatted_body(formatted_body: &FormattedBody) -> Option<FormattedBodyProjection> {
    if !matches!(&formatted_body.format, MessageFormat::Html) {
        return None;
    }

    let sanitized_body = super::html_sanitize::sanitize_matrix_html(&formatted_body.body, &[]);

    if sanitized_body.trim().is_empty() {
        return None;
    }

    let html = Html::parse(&sanitized_body);
    let plain_text = plain_text_from_html(&html);
    let code_blocks = code_blocks_from_html(&html);
    if plain_text.trim().is_empty() && code_blocks.iter().all(|block| block.body.trim().is_empty())
    {
        return None;
    }
    let spoiler_spans = spoiler_spans_from_html(&html);

    Some(FormattedBodyProjection {
        formatted: koushi_protocol::event::TimelineFormattedBody {
            html: sanitized_body,
            plain_text,
            code_blocks,
        },
        spoiler_spans,
    })
}

pub(super) fn plain_text_from_html(html: &Html) -> String {
    let mut text = String::new();
    collect_plain_text_from_nodes(html.children(), &mut text);
    text
}

fn collect_plain_text_from_nodes(
    nodes: impl Iterator<Item = matrix_sdk::ruma::html::NodeRef>,
    out: &mut String,
) {
    for node in nodes {
        if let Some(text) = node.as_text() {
            out.push_str(&text.borrow());
            continue;
        }

        if node.as_element().is_some() {
            collect_plain_text_from_nodes(node.children(), out);
        }
    }
}

/// What a one-line preview shows in place of a spoiler span (#2515).
///
/// Previews are plain strings rendered on several surfaces (Pinned, Threads,
/// search, Activity, room list), so the mask is a language-neutral fixed-width
/// block, the text form of the room's black box: it needs no catalog entry and
/// does not reveal the hidden text's length.
pub(crate) const SPOILER_PREVIEW_MASK: &str = "\u{2588}\u{2588}\u{2588}\u{2588}\u{2588}";

/// One-line preview of a message body, with every spoiler span masked.
///
/// `body` is the sender's plain body and `formatted_body` is its optional HTML
/// rendering. Both go through the timeline's own message projection so a plain
/// `||spoiler||` message is masked exactly like an HTML one; `None` means the
/// message has no spoiler and the caller should keep its normal preview path.
pub(crate) fn spoiler_masked_preview(body: &str, formatted_body: Option<&str>) -> Option<String> {
    let formatted = formatted_body.map(FormattedBody::html);
    let projection = message_projection_from_body_and_formatted(
        Some(body),
        formatted.as_ref(),
        TimelineMessageKind::Text,
        None,
    );
    let source = projection
        .formatted
        .as_ref()
        .map(|formatted| formatted.plain_text.as_str())
        .or(projection.body.as_deref())?;
    mask_spoiler_spans(source, &projection.spoiler_spans)
}

/// One-line preview of a raw event `content` object, with spoiler spans masked.
///
/// Used by JSON-only projections that never build a full timeline item (pinned
/// rows and hydrated thread roots). `None` when the content carries no body.
pub(crate) fn raw_content_spoiler_preview(content: &serde_json::Value) -> Option<String> {
    let body = content.get("body").and_then(serde_json::Value::as_str)?;
    spoiler_masked_preview(body, raw_content_formatted_body(content))
        .or_else(|| Some(body.to_owned()))
}

/// The formatted body of a raw event `content` object, when it is Matrix HTML.
pub(crate) fn raw_content_formatted_body(content: &serde_json::Value) -> Option<&str> {
    (content.get("format").and_then(serde_json::Value::as_str) == Some("org.matrix.custom.html"))
        .then(|| {
            content
                .get("formatted_body")
                .and_then(serde_json::Value::as_str)
        })
        .flatten()
}

fn mask_spoiler_spans(text: &str, spans: &[TimelineSpoilerSpan]) -> Option<String> {
    let mut spans = spans.iter().peekable();
    spans.peek()?;
    let mut preview = String::new();
    let mut offset = 0;
    let mut hidden = false;
    for ch in text.chars() {
        while spans.peek().is_some_and(|span| span.end_utf16 <= offset) {
            spans.next();
        }
        let conceal = spans.peek().is_some_and(|span| span.start_utf16 <= offset);
        if conceal {
            if !hidden {
                preview.push_str(SPOILER_PREVIEW_MASK);
            }
        } else {
            preview.push(ch);
        }
        hidden = conceal;
        offset += ch.len_utf16();
    }
    Some(preview)
}

pub(super) fn spoiler_spans_from_html(html: &Html) -> Vec<TimelineSpoilerSpan> {
    let mut spans = Vec::new();
    let mut offset_utf16 = 0;
    collect_spoiler_spans_from_nodes(html.children(), &mut offset_utf16, &mut spans);
    spans.sort_by_key(|span| (span.start_utf16, span.end_utf16));
    spans
}

fn collect_spoiler_spans_from_nodes(
    nodes: impl Iterator<Item = matrix_sdk::ruma::html::NodeRef>,
    offset_utf16: &mut usize,
    spans: &mut Vec<TimelineSpoilerSpan>,
) {
    for node in nodes {
        if let Some(text) = node.as_text() {
            *offset_utf16 += text.borrow().encode_utf16().count();
            continue;
        }

        let spoiler_reason = node.as_element().and_then(|element| {
            element.attrs.borrow().iter().find_map(|attr| {
                if attr.name.local.as_ref() != "data-mx-spoiler" {
                    return None;
                }
                let reason = attr.value.trim();
                Some((!reason.is_empty()).then(|| reason.to_owned()))
            })
        });

        let start_utf16 = *offset_utf16;
        collect_spoiler_spans_from_nodes(node.children(), offset_utf16, spans);
        if let Some(reason) = spoiler_reason {
            let end_utf16 = *offset_utf16;
            if start_utf16 < end_utf16 {
                spans.push(TimelineSpoilerSpan {
                    start_utf16,
                    end_utf16,
                    reason,
                });
            }
        }
    }
}

pub(super) fn code_blocks_from_html(html: &Html) -> Vec<koushi_protocol::event::TimelineCodeBlock> {
    let mut blocks = Vec::new();
    collect_code_blocks_from_nodes(html.children(), &mut blocks);
    blocks
}

fn collect_code_blocks_from_nodes(
    nodes: impl Iterator<Item = matrix_sdk::ruma::html::NodeRef>,
    out: &mut Vec<koushi_protocol::event::TimelineCodeBlock>,
) {
    for node in nodes {
        let Some(element) = node.as_element() else {
            continue;
        };
        if element.name.local.as_ref() != "pre" {
            collect_code_blocks_from_nodes(node.children(), out);
            continue;
        }

        for child in node.children() {
            let Some(code_element) = child.as_element() else {
                continue;
            };
            if code_element.name.local.as_ref() != "code" {
                continue;
            }

            let language = code_element.attrs.borrow().iter().find_map(|attr| {
                if attr.name.local.as_ref() != "class" {
                    return None;
                }

                attr.value
                    .split_ascii_whitespace()
                    .find_map(|class_name| class_name.strip_prefix("language-"))
                    .map(|language| language.to_owned())
            });
            let mut body = String::new();
            collect_plain_text_from_nodes(child.children(), &mut body);

            out.push(koushi_protocol::event::TimelineCodeBlock { language, body });
            break;
        }

        collect_code_blocks_from_nodes(node.children(), out);
    }
}

fn timeline_media_from_audio(
    content: &matrix_sdk::ruma::events::room::message::AudioMessageEventContent,
) -> TimelineMedia {
    let info = content.info.as_deref();
    let source = timeline_media_source_from_sdk(&content.source);
    TimelineMedia {
        kind: TimelineMediaKind::Audio,
        filename: content.filename().to_owned(),
        source_revision: crate::display_demand::display_source_revision(&source.mxc_uri),
        source,
        mimetype: info.and_then(|info| info.mimetype.clone()),
        size: info.and_then(|info| uint_to_u64(info.size.as_ref())),
        width: None,
        height: None,
        thumbnail: None,
        document_version: None,
    }
}

fn timeline_media_from_image(
    content: &matrix_sdk::ruma::events::room::message::ImageMessageEventContent,
) -> TimelineMedia {
    let info = content.info.as_deref();
    let source = timeline_media_source_from_sdk(&content.source);
    TimelineMedia {
        kind: TimelineMediaKind::Image,
        filename: content.filename().to_owned(),
        source_revision: crate::display_demand::display_source_revision(&source.mxc_uri),
        source,
        mimetype: info.and_then(|info| info.mimetype.clone()),
        size: info.and_then(|info| uint_to_u64(info.size.as_ref())),
        width: info.and_then(|info| uint_to_u64(info.width.as_ref())),
        height: info.and_then(|info| uint_to_u64(info.height.as_ref())),
        thumbnail: info.and_then(|info| {
            timeline_media_thumbnail_from_sdk(
                info.thumbnail_source.as_ref(),
                info.thumbnail_info.as_deref(),
            )
        }),
        document_version: None,
    }
}

fn timeline_media_from_file(
    content: &matrix_sdk::ruma::events::room::message::FileMessageEventContent,
) -> TimelineMedia {
    let info = content.info.as_deref();
    let source = timeline_media_source_from_sdk(&content.source);
    TimelineMedia {
        kind: TimelineMediaKind::File,
        filename: content.filename().to_owned(),
        source_revision: crate::display_demand::display_source_revision(&source.mxc_uri),
        source,
        mimetype: info.and_then(|info| info.mimetype.clone()),
        size: info.and_then(|info| uint_to_u64(info.size.as_ref())),
        width: None,
        height: None,
        thumbnail: info.and_then(|info| {
            timeline_media_thumbnail_from_sdk(
                info.thumbnail_source.as_ref(),
                info.thumbnail_info.as_deref(),
            )
        }),
        document_version: None,
    }
}

fn timeline_media_from_video(
    content: &matrix_sdk::ruma::events::room::message::VideoMessageEventContent,
) -> TimelineMedia {
    let info = content.info.as_deref();
    let source = timeline_media_source_from_sdk(&content.source);
    TimelineMedia {
        kind: TimelineMediaKind::Video,
        filename: content.filename().to_owned(),
        source_revision: crate::display_demand::display_source_revision(&source.mxc_uri),
        source,
        mimetype: info.and_then(|info| info.mimetype.clone()),
        size: info.and_then(|info| uint_to_u64(info.size.as_ref())),
        width: info.and_then(|info| uint_to_u64(info.width.as_ref())),
        height: info.and_then(|info| uint_to_u64(info.height.as_ref())),
        thumbnail: info.and_then(|info| {
            timeline_media_thumbnail_from_sdk(
                info.thumbnail_source.as_ref(),
                info.thumbnail_info.as_deref(),
            )
        }),
        document_version: None,
    }
}

pub(super) fn timeline_media_source_from_sdk(source: &MediaSource) -> TimelineMediaSource {
    match source {
        MediaSource::Plain(uri) => TimelineMediaSource {
            mxc_uri: uri.to_string(),
            encrypted: false,
            encryption_version: None,
        },
        MediaSource::Encrypted(file) => TimelineMediaSource {
            mxc_uri: file.url.to_string(),
            encrypted: true,
            encryption_version: Some(file.info.version().to_owned()),
        },
    }
}

fn timeline_media_thumbnail_from_sdk(
    source: Option<&MediaSource>,
    info: Option<&ThumbnailInfo>,
) -> Option<TimelineMediaThumbnail> {
    source.map(|source| TimelineMediaThumbnail {
        source: timeline_media_source_from_sdk(source),
        mimetype: info.and_then(|info| info.mimetype.clone()),
        size: info.and_then(|info| uint_to_u64(info.size.as_ref())),
        width: info.and_then(|info| uint_to_u64(info.width.as_ref())),
        height: info.and_then(|info| uint_to_u64(info.height.as_ref())),
    })
}

pub(super) fn timeline_send_state_from_sdk(
    state: Option<&SdkEventSendState>,
) -> Option<TimelineSendState> {
    match state {
        Some(SdkEventSendState::NotSentYet { .. }) => Some(TimelineSendState::Sending),
        Some(SdkEventSendState::SendingFailed { is_recoverable, .. }) => {
            Some(TimelineSendState::NotSent {
                reason: send_failure_reason(*is_recoverable),
            })
        }
        Some(SdkEventSendState::Sent { .. }) => Some(TimelineSendState::Sent),
        None => None,
    }
}

/// #1846: the room's outbound authority at projection time. It is rebuilt from
/// the actor's send table for every projection and never stored in a row, so a
/// copied, replayed or stale row cannot roll a resolved send state back.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(super) struct SendStateAuthority {
    statuses: HashMap<String, TimelineSendState>,
}

impl SendStateAuthority {
    pub(super) fn new(statuses: &HashMap<String, TimelineSendState>) -> Self {
        Self {
            statuses: statuses.clone(),
        }
    }

    /// The one place a rendered send state is decided.
    ///
    /// The SDK's own report for the row wins: a sent echo, or one it reports as
    /// failed, is what the queue itself will act on. While the SDK has not
    /// attempted the request (`NotSentYet`) the actor's record answers, because
    /// the SDK reports a failure that stops the room per room, not per request.
    /// An unattempted request in a room stopped by a recoverable failure is not
    /// `Sending`: the SDK keeps FIFO order, so it is waiting behind that failure.
    ///
    /// Only the room-wide table decides whether the room is stopped. A row is not
    /// blocking evidence here: rows arrive in a display window, so a window that
    /// drops the failed request would otherwise change what a surviving row means.
    pub(super) fn derive(
        &self,
        observed: Option<&TimelineSendState>,
        transaction_id: Option<&str>,
    ) -> Option<TimelineSendState> {
        let state = match observed {
            // The SDK has not attempted this request yet, so its own report says
            // nothing about why the room stopped; the actor's record does.
            Some(TimelineSendState::Sending) => self
                .recorded(transaction_id)
                .or(Some(TimelineSendState::Sending)),
            Some(state) => return Some(state.clone()),
            None => self.recorded(transaction_id),
        }?;
        if matches!(state, TimelineSendState::Sending) && self.room_blocked() {
            return Some(TimelineSendState::NotSent {
                reason: TimelineSendFailureReason::Recoverable,
            });
        }
        Some(state)
    }

    /// Derives one row from the report the row itself carries. Rendering and retry
    /// admission both go through here, with the same row and the same authority.
    pub(super) fn derive_for_item(&self, item: &TimelineItem) -> Option<TimelineSendState> {
        let transaction_id = match &item.id {
            TimelineItemId::Transaction { transaction_id } => Some(transaction_id.as_str()),
            TimelineItemId::Event { .. } | TimelineItemId::Synthetic { .. } => None,
        };
        self.derive(item.send_state.as_ref(), transaction_id)
    }

    fn recorded(&self, transaction_id: Option<&str>) -> Option<TimelineSendState> {
        transaction_id
            .and_then(|transaction_id| self.statuses.get(transaction_id))
            .cloned()
    }

    /// Whether this room is stopped by an unresolved recoverable failure. The
    /// actor's table is the room-wide record and the only blocking evidence, so
    /// the answer cannot change when a display window is rebuilt.
    fn room_blocked(&self) -> bool {
        self.statuses.values().any(is_recoverable_failure)
    }

    /// Derives every row in place, as a projection derives its rendered rows.
    #[cfg(test)]
    pub(super) fn apply_all(&self, rows: &mut [TimelineItem]) {
        for item in rows {
            item.send_state = self.derive_for_item(item);
        }
    }
}

fn is_recoverable_failure(state: &TimelineSendState) -> bool {
    matches!(
        state,
        TimelineSendState::NotSent {
            reason: TimelineSendFailureReason::Recoverable
        }
    )
}

pub(super) fn send_failure_reason(is_recoverable: bool) -> TimelineSendFailureReason {
    if is_recoverable {
        TimelineSendFailureReason::Recoverable
    } else {
        TimelineSendFailureReason::Unrecoverable
    }
}

pub(super) fn remember_local_echo(
    statuses: &mut HashMap<String, TimelineSendState>,
    handles: &mut HashMap<String, SendHandle>,
    echo: &LocalEcho,
) {
    let transaction_id = echo.transaction_id.to_string();
    if let LocalEchoContent::Event {
        send_handle,
        send_error,
        ..
    } = &echo.content
    {
        let state = if send_error.is_some() {
            TimelineSendState::NotSent {
                reason: TimelineSendFailureReason::Unrecoverable,
            }
        } else {
            TimelineSendState::Sending
        };
        statuses.insert(transaction_id.clone(), state);
        handles.insert(transaction_id, send_handle.clone());
    }
}

/// #1851: keep a resolved recoverable failure across a send-table rebuild.
///
/// The SDK's local echo records only an *unrecoverable* failure
/// (`LocalEchoContent::Event::send_error`), so a queue that stopped on a
/// transient error looks exactly like a queue that is still working. The actor's
/// own record is the only evidence of that state, so it is carried over — but
/// only where the echo is still there and reports nothing terminal.
pub(super) fn carry_resolved_send_failures(
    rebuilt: &mut HashMap<String, TimelineSendState>,
    previous: HashMap<String, TimelineSendState>,
) {
    for (transaction_id, state) in previous {
        if !is_recoverable_failure(&state) {
            continue;
        }
        if rebuilt.get(&transaction_id) == Some(&TimelineSendState::Sending) {
            rebuilt.insert(transaction_id, state);
        }
    }
}

pub(super) fn private_media_entry_from_msgtype(msgtype: &MessageType) -> Option<PrivateMediaEntry> {
    match msgtype {
        MessageType::Image(content) => {
            let info = content.info.as_deref();
            Some(PrivateMediaEntry {
                source: content.source.clone(),
                thumbnail_source: info.and_then(|info| info.thumbnail_source.clone()),
                mimetype: info.and_then(|info| info.mimetype.clone()),
                size: info
                    .and_then(|info| uint_to_u64(info.size.as_ref()))
                    .unwrap_or(0),
                width: info.and_then(|info| uint_to_u64(info.width.as_ref())),
                height: info.and_then(|info| uint_to_u64(info.height.as_ref())),
                thumbnail_mimetype: info
                    .and_then(|info| info.thumbnail_info.as_deref())
                    .and_then(|info| info.mimetype.clone()),
                thumbnail_width: info
                    .and_then(|info| info.thumbnail_info.as_deref())
                    .and_then(|info| uint_to_u64(info.width.as_ref())),
                thumbnail_height: info
                    .and_then(|info| info.thumbnail_info.as_deref())
                    .and_then(|info| uint_to_u64(info.height.as_ref())),
            })
        }
        MessageType::File(content) => {
            let info = content.info.as_deref();
            Some(PrivateMediaEntry {
                source: content.source.clone(),
                thumbnail_source: info.and_then(|info| info.thumbnail_source.clone()),
                mimetype: info.and_then(|info| info.mimetype.clone()),
                size: info
                    .and_then(|info| uint_to_u64(info.size.as_ref()))
                    .unwrap_or(0),
                width: None,
                height: None,
                thumbnail_mimetype: info
                    .and_then(|info| info.thumbnail_info.as_deref())
                    .and_then(|info| info.mimetype.clone()),
                thumbnail_width: info
                    .and_then(|info| info.thumbnail_info.as_deref())
                    .and_then(|info| uint_to_u64(info.width.as_ref())),
                thumbnail_height: info
                    .and_then(|info| info.thumbnail_info.as_deref())
                    .and_then(|info| uint_to_u64(info.height.as_ref())),
            })
        }
        MessageType::Audio(content) => {
            let info = content.info.as_deref();
            Some(PrivateMediaEntry {
                source: content.source.clone(),
                thumbnail_source: None,
                mimetype: info.and_then(|info| info.mimetype.clone()),
                size: info
                    .and_then(|info| uint_to_u64(info.size.as_ref()))
                    .unwrap_or(0),
                width: None,
                height: None,
                thumbnail_mimetype: None,
                thumbnail_width: None,
                thumbnail_height: None,
            })
        }
        MessageType::Video(content) => {
            let info = content.info.as_deref();
            Some(PrivateMediaEntry {
                source: content.source.clone(),
                thumbnail_source: info.and_then(|info| info.thumbnail_source.clone()),
                mimetype: info.and_then(|info| info.mimetype.clone()),
                size: info
                    .and_then(|info| uint_to_u64(info.size.as_ref()))
                    .unwrap_or(0),
                width: info.and_then(|info| uint_to_u64(info.width.as_ref())),
                height: info.and_then(|info| uint_to_u64(info.height.as_ref())),
                thumbnail_mimetype: info
                    .and_then(|info| info.thumbnail_info.as_deref())
                    .and_then(|info| info.mimetype.clone()),
                thumbnail_width: info
                    .and_then(|info| info.thumbnail_info.as_deref())
                    .and_then(|info| uint_to_u64(info.width.as_ref())),
                thumbnail_height: info
                    .and_then(|info| info.thumbnail_info.as_deref())
                    .and_then(|info| uint_to_u64(info.height.as_ref())),
            })
        }
        _ => None,
    }
}

pub(super) fn private_media_entry_from_sticker_content(
    content: &matrix_sdk::ruma::events::sticker::StickerEventContent,
) -> PrivateMediaEntry {
    use matrix_sdk::ruma::events::sticker::StickerMediaSource;

    let info = &content.info;
    let source = match &content.source {
        StickerMediaSource::Plain(uri) => MediaSource::Plain(uri.clone()),
        StickerMediaSource::Encrypted(file) => MediaSource::Encrypted(file.clone()),
        _ => MediaSource::Plain(matrix_sdk::ruma::OwnedMxcUri::from("")),
    };
    PrivateMediaEntry {
        source,
        thumbnail_source: info.thumbnail_source.clone(),
        mimetype: info.mimetype.clone(),
        size: uint_to_u64(info.size.as_ref()).unwrap_or(0),
        width: uint_to_u64(info.width.as_ref()),
        height: uint_to_u64(info.height.as_ref()),
        thumbnail_mimetype: info
            .thumbnail_info
            .as_deref()
            .and_then(|info| info.mimetype.clone()),
        thumbnail_width: info
            .thumbnail_info
            .as_deref()
            .and_then(|info| uint_to_u64(info.width.as_ref())),
        thumbnail_height: info
            .thumbnail_info
            .as_deref()
            .and_then(|info| uint_to_u64(info.height.as_ref())),
    }
}

/// #1769: the hydration lookup sees the original as raw event JSON, which is
/// also the only place a sticker's private source and public kind are both
/// available.
pub(super) fn raw_event_reply_quote_media(
    raw: &serde_json::Value,
) -> Option<(PrivateMediaEntry, ReplyQuoteMedia)> {
    let event_type = raw.get("type").and_then(serde_json::Value::as_str)?;
    let content = raw.get("content")?.clone();
    match event_type {
        "m.room.message" => {
            let message = serde_json::from_value::<
                matrix_sdk::ruma::events::room::message::RoomMessageEventContent,
            >(content)
            .ok()?;
            let entry = private_media_entry_from_msgtype(&message.msgtype)?;
            let media = message_projection_from_msgtype(&message.msgtype, message.body())
                .media
                .as_ref()
                .map(reply_quote_media_from_timeline_media)?;
            Some((entry, media))
        }
        "m.sticker" => {
            let sticker = serde_json::from_value::<
                matrix_sdk::ruma::events::sticker::StickerEventContent,
            >(content)
            .ok()?;
            let entry = private_media_entry_from_sticker_content(&sticker);
            let media =
                reply_quote_media_from_sticker(&sticker.info, &sticker.body, &sticker.source);
            Some((entry, media))
        }
        _ => None,
    }
}

pub(super) fn reply_quote_media_from_content(
    content: &TimelineItemContent,
) -> Option<ReplyQuoteMedia> {
    if let Some(sticker) = content.as_sticker() {
        return Some(reply_quote_media_from_sticker(
            &sticker.content().info,
            &sticker.content().body,
            &sticker.content().source,
        ));
    }
    let message = content.as_message()?;
    message_projection_from_msgtype(message.msgtype(), message.body())
        .media
        .as_ref()
        .map(reply_quote_media_from_timeline_media)
}

pub(super) fn private_media_entry_from_content(
    content: &TimelineItemContent,
) -> Option<PrivateMediaEntry> {
    if let Some(sticker) = content.as_sticker() {
        return Some(private_media_entry_from_sticker_content(sticker.content()));
    }
    content
        .as_message()
        .and_then(|message| private_media_entry_from_msgtype(message.msgtype()))
}

pub(super) fn cache_sdk_item_media_source(
    cache: &mut HashMap<String, PrivateMediaEntry>,
    item: &Arc<SdkTimelineItem>,
) {
    use matrix_sdk_ui::timeline::TimelineItemKind;

    let TimelineItemKind::Event(event_item) = item.kind() else {
        return;
    };
    let Some(event_id) = event_item.event_id() else {
        return;
    };
    // A `Set` diff can carry an edited event that no longer has media, so an
    // absent media entry must clear any metadata cached for the same event.
    let entry = private_media_entry_from_content(event_item.content());

    match entry {
        Some(entry) => {
            cache.insert(event_id.to_string(), entry);
        }
        None => {
            cache.remove(event_id.as_str());
        }
    }
}

fn normalized_mime_top_level_type(mime_type: &str) -> Option<&str> {
    let essence = mime_type.split(';').next()?.trim();
    let (top_level, subtype) = essence.split_once('/')?;
    if top_level.is_empty() || subtype.is_empty() || subtype.contains('/') {
        return None;
    }
    Some(top_level)
}

pub(super) fn attachment_info_for_upload(request: &UploadMediaRequest) -> AttachmentInfo {
    let size = u64::try_from(request.bytes.len())
        .ok()
        .and_then(uint_from_u64);

    match request.kind {
        UploadMediaKind::Image { width, height } => AttachmentInfo::Image(BaseImageInfo {
            width: width.and_then(uint_from_u64),
            height: height.and_then(uint_from_u64),
            size,
            ..Default::default()
        }),
        UploadMediaKind::File => match normalized_mime_top_level_type(&request.mime_type) {
            // #2360: `matrix-sdk` selects `m.audio` / `m.video` from the MIME
            // top-level type (`audio/*` / `video/*`) and drops `size` if
            // `AttachmentInfo` is `File` instead of the matching variant.
            Some(kind) if kind.eq_ignore_ascii_case("audio") => {
                AttachmentInfo::Audio(BaseAudioInfo {
                    size,
                    ..Default::default()
                })
            }
            Some(kind) if kind.eq_ignore_ascii_case("video") => {
                AttachmentInfo::Video(BaseVideoInfo {
                    size,
                    ..Default::default()
                })
            }
            _ => AttachmentInfo::File(BaseFileInfo { size }),
        },
    }
}

pub(super) fn thumbnail_for_upload(request: &UploadMediaRequest) -> Option<Thumbnail> {
    let thumbnail = request.thumbnail.as_ref()?;
    Some(Thumbnail {
        data: thumbnail.bytes.clone(),
        content_type: thumbnail.mime_type.parse().ok()?,
        height: uint_from_u64(thumbnail.height)?,
        width: uint_from_u64(thumbnail.width)?,
        size: uint_from_u64(u64::try_from(thumbnail.bytes.len()).ok()?)?,
    })
}

pub(super) fn media_request_for_download(
    entry: &PrivateMediaEntry,
    selection: &MediaDownloadSelection,
) -> Option<MediaRequestParameters> {
    match selection {
        MediaDownloadSelection::File => Some(MediaRequestParameters {
            source: entry.source.clone(),
            format: MediaFormat::File,
        }),
        MediaDownloadSelection::Thumbnail { width, height } => {
            if let Some(source) = entry.thumbnail_source.clone() {
                return Some(MediaRequestParameters {
                    source,
                    format: MediaFormat::File,
                });
            }
            Some(MediaRequestParameters {
                source: entry.source.clone(),
                format: MediaFormat::Thumbnail(MediaThumbnailSettings::new(
                    uint_from_u64(*width)?,
                    uint_from_u64(*height)?,
                )),
            })
        }
    }
}

/// Produce a path-safe hex string from a Matrix identifier.
///
/// Matrix room ids and event ids contain `!`, `$`, `#`, `:`, `.`, and `/`
/// which are illegal or ambiguous in file-system path components on Windows
/// and some POSIX contexts.  We hash the identifier to a fixed-length hex
/// string so the path component is always safe.  The original identifier is
/// never written to the filesystem; it is only used as the hash input.
pub(super) fn sanitize_matrix_id_for_path(id: &str) -> String {
    use std::hash::Hash;
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    id.hash(&mut hasher);
    std::hash::Hasher::finish(&hasher)
        .to_string()
        .chars()
        .take(16)
        .collect()
}

fn uint_to_u64(value: Option<&matrix_sdk::ruma::UInt>) -> Option<u64> {
    value.map(|value| (*value).into())
}

fn uint_from_u64(value: u64) -> Option<matrix_sdk::ruma::UInt> {
    matrix_sdk::ruma::UInt::try_from(value).ok()
}

pub(crate) fn timeline_item_can_react(
    is_event_backed: bool,
    can_hold_reactions: bool,
    is_redacted: bool,
    has_renderable_content: bool,
) -> bool {
    is_event_backed && can_hold_reactions && !is_redacted && has_renderable_content
}

pub(crate) fn validate_send_reaction(
    can_react: bool,
    my_reaction_event_id: Option<&str>,
) -> Result<(), TimelineFailureKind> {
    if !can_react {
        return Err(TimelineFailureKind::InvalidReactionTarget);
    }
    if my_reaction_event_id.is_some() {
        return Err(TimelineFailureKind::InvalidReactionState);
    }
    Ok(())
}

pub(crate) fn validate_redact_reaction(
    can_react: bool,
    my_reaction_event_id: Option<&str>,
    reaction_event_id: &str,
) -> Result<(), TimelineFailureKind> {
    if !can_react {
        return Err(TimelineFailureKind::InvalidReactionTarget);
    }
    match my_reaction_event_id {
        Some(current) if current == reaction_event_id => Ok(()),
        _ => Err(TimelineFailureKind::InvalidReactionState),
    }
}

pub(crate) fn timeline_item_can_redact(
    is_event_backed: bool,
    is_own_message: bool,
    is_redacted: bool,
    has_renderable_content: bool,
) -> bool {
    is_event_backed && is_own_message && !is_redacted && has_renderable_content
}

pub(crate) fn timeline_item_can_edit(
    is_event_backed: bool,
    is_own_message: bool,
    is_redacted: bool,
    has_editable_content: bool,
) -> bool {
    is_event_backed && is_own_message && !is_redacted && has_editable_content
}

/// Shape of a media message, used for the edit decision and its diagnostics.
///
/// The presence of a shape is what marks a message type as media; it is the
/// single list both `msgtype_carries_editable_caption` and the edit diagnostics
/// read, so the two cannot drift apart.
#[derive(Clone, Copy)]
struct MediaMessageShape {
    encrypted: bool,
    has_info: bool,
    has_caption: bool,
}

fn msgtype_media_shape(msgtype: &MessageType) -> Option<MediaMessageShape> {
    fn shape(source: &MediaSource, has_info: bool, has_caption: bool) -> Option<MediaMessageShape> {
        Some(MediaMessageShape {
            encrypted: matches!(source, MediaSource::Encrypted(_)),
            has_info,
            has_caption,
        })
    }

    match msgtype {
        MessageType::Audio(content) => shape(
            &content.source,
            content.info.is_some(),
            content.caption().is_some(),
        ),
        MessageType::File(content) => shape(
            &content.source,
            content.info.is_some(),
            content.caption().is_some(),
        ),
        MessageType::Image(content) => shape(
            &content.source,
            content.info.is_some(),
            content.caption().is_some(),
        ),
        MessageType::Video(content) => shape(
            &content.source,
            content.info.is_some(),
            content.caption().is_some(),
        ),
        _ => None,
    }
}

/// Whether the SDK can edit this message type's caption in place.
///
/// Media message types carry the attachment in the same `m.room.message`
/// content as the caption, and the caption-preserving SDK path supports exactly
/// the types that `msgtype_media_shape` recognises.
pub(super) fn msgtype_carries_editable_caption(msgtype: &MessageType) -> bool {
    msgtype_media_shape(msgtype).is_some()
}

/// Resolve the SDK message type behind an edit target.
///
/// This mirrors the SDK's own `rfind_event_by_item_id`, which `Timeline::edit`
/// uses to locate the item: last match wins, an event id matches any item that
/// carries it (including a local echo the server has already accepted), and a
/// transaction id matches the local echo that owns it. Comparing
/// `EventTimelineItem::identifier()` instead would miss a sent local echo looked
/// up by transaction id, because that item reports its event id.
///
/// One SDK case stays out of reach: a remote item's originating transaction id
/// has no public accessor. Such an item always carries an event id, and
/// `item_ids_for_event` tries the event id first, so the caption decision still
/// sees it.
///
/// Returns `None` when the target is absent from the timeline or is not an
/// `m.room.message` (state events, polls, stickers).
pub(super) fn edit_target_msgtype<'items>(
    items: &'items eyeball_im::Vector<Arc<SdkTimelineItem>>,
    item_id: &TimelineEventItemId,
) -> Option<&'items MessageType> {
    use matrix_sdk_ui::timeline::TimelineItemKind;

    items.iter().rev().find_map(|item| {
        let TimelineItemKind::Event(event_item) = item.kind() else {
            return None;
        };
        let is_target = match item_id {
            TimelineEventItemId::EventId(event_id) => {
                event_item.event_id() == Some(event_id.as_ref())
            }
            TimelineEventItemId::TransactionId(transaction_id) => {
                event_item.transaction_id() == Some(transaction_id.as_ref())
            }
        };
        if !is_target {
            return None;
        }
        event_item
            .content()
            .as_message()
            .map(|message| message.msgtype())
    })
}

/// Choose the replacement content for an edit of `body`.
///
/// A media message keeps its attachment (`url`/`file`/`info`/`filename`) in the
/// same content as its caption, so replacing the event with `m.text` drops the
/// attachment and reads as data loss in the timeline (issue #328). Media rows
/// therefore edit the caption in place; everything else keeps the plain-text
/// replacement. This decision stays in core because the GUI submits only the new
/// visible text and never sees the original Matrix content.
pub(super) fn edited_document_content_for_edit_target(
    msgtype: Option<&MessageType>,
    document: &ComposerDocument,
    formatting_options: ComposerFormattingOptions,
) -> EditedContent {
    let body = document.plain_body();
    let formatted_body = document.formatted_body_with_options(formatting_options);
    let mentions = document.mention_intent();
    if msgtype.is_some_and(msgtype_carries_editable_caption) {
        return EditedContent::MediaCaption {
            caption: Some(body),
            formatted_caption: formatted_body.map(FormattedBody::html),
            mentions: ruma_mentions_from_intent(&mentions),
        };
    }

    let mut content = match (msgtype, formatted_body) {
        (Some(MessageType::Emote(_)), Some(formatted)) => {
            RoomMessageEventContentWithoutRelation::emote_html(body, formatted)
        }
        (Some(MessageType::Notice(_)), Some(formatted)) => {
            RoomMessageEventContentWithoutRelation::notice_html(body, formatted)
        }
        (_, Some(formatted)) => RoomMessageEventContentWithoutRelation::text_html(body, formatted),
        (Some(MessageType::Emote(_)), None) => {
            RoomMessageEventContentWithoutRelation::emote_plain(body)
        }
        (Some(MessageType::Notice(_)), None) => {
            RoomMessageEventContentWithoutRelation::notice_plain(body)
        }
        (_, None) => RoomMessageEventContentWithoutRelation::text_plain(body),
    };
    if let Some(mentions) = ruma_mentions_from_intent(&mentions) {
        content = content.add_mentions(mentions);
    }
    EditedContent::RoomMessage(content)
}

#[cfg(test)]
fn edited_content_for_edit_target(
    msgtype: Option<&MessageType>,
    body: &str,
    mentions: &MentionIntent,
) -> EditedContent {
    if msgtype.is_some_and(msgtype_carries_editable_caption) {
        return EditedContent::MediaCaption {
            caption: Some(body.to_owned()),
            formatted_caption: None,
            mentions: ruma_mentions_from_intent(mentions),
        };
    }

    let mut content = match msgtype {
        Some(MessageType::Emote(_)) => RoomMessageEventContentWithoutRelation::emote_plain(body),
        Some(MessageType::Notice(_)) => RoomMessageEventContentWithoutRelation::notice_plain(body),
        _ => RoomMessageEventContentWithoutRelation::text_plain(body),
    };
    if let Some(mentions) = ruma_mentions_from_intent(mentions) {
        content = content.add_mentions(mentions);
    }
    EditedContent::RoomMessage(content)
}

fn message_edit_target_token(msgtype: Option<&MessageType>) -> &'static str {
    match msgtype {
        None => "unresolved",
        Some(MessageType::Audio(_)) => "audio",
        Some(MessageType::Emote(_)) => "emote",
        Some(MessageType::File(_)) => "file",
        Some(MessageType::Image(_)) => "image",
        Some(MessageType::Notice(_)) => "notice",
        Some(MessageType::Text(_)) => "text",
        Some(MessageType::Video(_)) => "video",
        Some(_) => "other",
    }
}

/// Record which replacement shape an edit chose for its target.
///
/// Private-data-free: message type tokens and presence booleans only, never
/// bodies, captions, filenames, MXC URIs, event ids, or raw SDK errors.
pub(super) fn trace_message_edit_target(msgtype: Option<&MessageType>, content: &EditedContent) {
    let media = msgtype.and_then(msgtype_media_shape);
    koushi_diagnostics::record(
        DiagnosticEvent::new(
            DiagnosticLevel::Info,
            "core.timeline_edit",
            "replacement_selected",
        )
        .field(DiagnosticField::token(
            "target",
            message_edit_target_token(msgtype),
        ))
        .field(DiagnosticField::token(
            "replacement",
            match content {
                EditedContent::MediaCaption { .. } => "media_caption",
                _ => "text",
            },
        ))
        .field(DiagnosticField::boolean(
            "has_url",
            media.is_some_and(|shape| !shape.encrypted),
        ))
        .field(DiagnosticField::boolean(
            "has_file",
            media.is_some_and(|shape| shape.encrypted),
        ))
        .field(DiagnosticField::boolean(
            "has_info",
            media.is_some_and(|shape| shape.has_info),
        ))
        .field(DiagnosticField::boolean(
            "has_caption",
            media.is_some_and(|shape| shape.has_caption),
        )),
    );
}

pub(super) fn mention_summary_for_message_type(
    msgtype: Option<&MessageType>,
) -> (HashSet<String>, bool) {
    let Some(msgtype) = msgtype else {
        return (HashSet::new(), false);
    };
    let Ok(raw) = serde_json::to_value(msgtype) else {
        return (HashSet::new(), false);
    };
    let Some(mentions) = raw.get("m.mentions") else {
        return (HashSet::new(), false);
    };
    let users = mentions
        .get("user_ids")
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(serde_json::Value::as_str)
        .map(str::to_owned)
        .collect();
    let room = mentions
        .get("room")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    (users, room)
}

pub(super) fn mention_counts_for_edit(
    original: Option<&MessageType>,
    edited: &EditedContent,
) -> (usize, usize) {
    let old = mention_summary_for_message_type(original);
    let next = match edited {
        EditedContent::RoomMessage(content) => content
            .mentions
            .as_ref()
            .map(|mentions| {
                (
                    mentions.user_ids.iter().map(ToString::to_string).collect(),
                    mentions.room,
                )
            })
            .unwrap_or_default(),
        EditedContent::MediaCaption { mentions, .. } => mentions
            .as_ref()
            .map(|mentions| {
                (
                    mentions.user_ids.iter().map(ToString::to_string).collect(),
                    mentions.room,
                )
            })
            .unwrap_or_default(),
        EditedContent::PollStart { .. } => (HashSet::new(), false),
    };
    let final_count = next.0.len() + usize::from(next.1);
    let revision_count = next.0.difference(&old.0).count() + usize::from(next.1 && !old.1);
    (final_count, revision_count)
}

pub(super) fn trace_message_edit_lifecycle(
    stage: &'static str,
    target: &'static str,
    original_mention_count: usize,
    final_mention_count: usize,
    revision_mention_count: Option<usize>,
    outcome: Option<&'static str>,
) {
    let mut event = DiagnosticEvent::new(DiagnosticLevel::Info, "core.timeline_edit", stage)
        .field(DiagnosticField::token("target", target))
        .field(DiagnosticField::count(
            "original_mention_count",
            original_mention_count.try_into().unwrap_or(u64::MAX),
        ))
        .field(DiagnosticField::count(
            "final_mention_count",
            final_mention_count.try_into().unwrap_or(u64::MAX),
        ));
    if let Some(count) = revision_mention_count {
        event = event.field(DiagnosticField::count(
            "revision_mention_count",
            count.try_into().unwrap_or(u64::MAX),
        ));
    }
    if let Some(outcome) = outcome {
        event = event.field(DiagnosticField::token("outcome", outcome));
    }
    koushi_diagnostics::record(event);
}

pub(crate) fn validate_retry_send(
    state: Option<&TimelineSendState>,
) -> Result<(), TimelineFailureKind> {
    match state {
        Some(TimelineSendState::NotSent { .. }) => Ok(()),
        Some(
            TimelineSendState::Sending | TimelineSendState::Cancelled | TimelineSendState::Sent,
        ) => Err(TimelineFailureKind::InvalidSendState),
        None => Err(TimelineFailureKind::InvalidSendTarget),
    }
}

/// #1846: `RetrySend` and the rendered row read one derivation on the same input.
/// The input is the row itself, so the command judges the report the projection
/// renders from — including a manager-owned row the SDK has not bound yet.
pub(super) fn retry_admission(
    authority: &SendStateAuthority,
    item: &TimelineItem,
) -> Result<(), TimelineFailureKind> {
    validate_retry_send(authority.derive_for_item(item).as_ref())
}

pub(crate) fn validate_cancel_send(
    state: Option<&TimelineSendState>,
) -> Result<(), TimelineFailureKind> {
    match state {
        Some(TimelineSendState::Sending | TimelineSendState::NotSent { .. }) => Ok(()),
        Some(TimelineSendState::Cancelled | TimelineSendState::Sent) => {
            Err(TimelineFailureKind::InvalidSendState)
        }
        None => Err(TimelineFailureKind::InvalidSendTarget),
    }
}

/// #2111: how many reaction senders one `ReactionGroup` names.
///
/// `count` is always the true total, so this bounds only the names one reaction
/// key of one row ships and the renderer lists. A message that hundreds of people
/// reacted to would otherwise put a list of every reactor of every key into every
/// projection of that row, and into every diff that carries it. The renderer's
/// tooltip and its "reacted with" popover read up to this many names; the senders
/// past it are reported as a count, never as a name, so neither surface pretends
/// its list is complete. Raising it is a payload decision, not a display one.
pub(crate) const REACTION_SENDER_PREVIEW_LIMIT: usize = 50;

pub(crate) fn reaction_groups_from_sdk(
    reactions: &ReactionsByKeyBySender,
    own_user_id: Option<&matrix_sdk::ruma::UserId>,
) -> Vec<koushi_protocol::event::ReactionGroup> {
    reactions
        .iter()
        .map(|(key, senders)| koushi_protocol::event::ReactionGroup {
            key: key.clone(),
            count: senders.len().min(u32::MAX as usize) as u32,
            reacted_by_me: own_user_id
                .map(|user_id| {
                    senders
                        .keys()
                        .any(|sender| sender.as_str() == user_id.as_str())
                })
                .unwrap_or(false),
            my_reaction_event_id: own_user_id.and_then(|user_id| {
                senders.iter().find_map(|(sender, info)| {
                    if sender.as_str() == user_id.as_str() {
                        // 0.19: the SDK reports the reaction's own event ID only
                        // once it is known; a local echo has none yet, exactly as
                        // the previous `LocalTo*` reaction statuses did.
                        info.event_id.as_ref().map(ToString::to_string)
                    } else {
                        None
                    }
                })
            }),
            sender_preview: senders
                .keys()
                .take(REACTION_SENDER_PREVIEW_LIMIT)
                .map(|sender| ReactionSender {
                    user_id: sender.to_string(),
                    display_label: None,
                })
                .collect(),
        })
        .collect()
}

/// Convert one ordered SDK diff batch while tracking the evolving canonical
/// length. `PopBack` has no explicit index and `Append` has no equivalent wire
/// variant, so both must be expanded with the batch's actual preceding state.
pub(super) fn sdk_vector_diffs_to_timeline_diffs(
    diffs: &[eyeball_im::VectorDiff<Arc<SdkTimelineItem>>],
    initial_canonical_len: usize,
    key: &TimelineKey,
    own_user_id: Option<&matrix_sdk::ruma::UserId>,
    key_request_states: Option<&std::collections::BTreeMap<String, KeyRequestUiState>>,
    withheld_codes: Option<&std::collections::BTreeMap<(String, String), &'static str>>,
) -> Vec<TimelineDiff> {
    let mut canonical_len = initial_canonical_len;
    let mut converted = Vec::with_capacity(diffs.len());
    for diff in diffs {
        match diff {
            eyeball_im::VectorDiff::PushFront { value } => {
                converted.push(TimelineDiff::PushFront {
                    item: sdk_item_to_timeline_item_with_send_states(
                        key,
                        value,
                        own_user_id,
                        None,
                        key_request_states,
                        withheld_codes,
                    ),
                });
                canonical_len += 1;
            }
            eyeball_im::VectorDiff::PushBack { value } => {
                converted.push(TimelineDiff::PushBack {
                    item: sdk_item_to_timeline_item_with_send_states(
                        key,
                        value,
                        own_user_id,
                        None,
                        key_request_states,
                        withheld_codes,
                    ),
                });
                canonical_len += 1;
            }
            eyeball_im::VectorDiff::Insert { index, value } => {
                converted.push(TimelineDiff::Insert {
                    index: *index,
                    item: sdk_item_to_timeline_item_with_send_states(
                        key,
                        value,
                        own_user_id,
                        None,
                        key_request_states,
                        withheld_codes,
                    ),
                });
                canonical_len += 1;
            }
            eyeball_im::VectorDiff::Set { index, value } => {
                converted.push(TimelineDiff::Set {
                    index: *index,
                    item: sdk_item_to_timeline_item_with_send_states(
                        key,
                        value,
                        own_user_id,
                        None,
                        key_request_states,
                        withheld_codes,
                    ),
                });
            }
            eyeball_im::VectorDiff::Remove { index } => {
                converted.push(TimelineDiff::Remove { index: *index });
                if *index < canonical_len {
                    canonical_len -= 1;
                }
            }
            eyeball_im::VectorDiff::Truncate { length } => {
                converted.push(TimelineDiff::Truncate { length: *length });
                canonical_len = canonical_len.min(*length);
            }
            eyeball_im::VectorDiff::Clear => {
                converted.push(TimelineDiff::Clear);
                canonical_len = 0;
            }
            eyeball_im::VectorDiff::Reset { values } => {
                converted.push(TimelineDiff::Reset {
                    items: values
                        .iter()
                        .map(|value| {
                            sdk_item_to_timeline_item_with_send_states(
                                key,
                                value,
                                own_user_id,
                                None,
                                None,
                                None,
                            )
                        })
                        .collect(),
                });
                canonical_len = values.len();
            }
            eyeball_im::VectorDiff::PopFront => {
                if canonical_len > 0 {
                    converted.push(TimelineDiff::Remove { index: 0 });
                    canonical_len -= 1;
                }
            }
            eyeball_im::VectorDiff::PopBack => {
                if canonical_len > 0 {
                    canonical_len -= 1;
                    converted.push(TimelineDiff::Remove {
                        index: canonical_len,
                    });
                }
            }
            eyeball_im::VectorDiff::Append { values } => {
                converted.extend(values.iter().map(|value| TimelineDiff::PushBack {
                    item: sdk_item_to_timeline_item_with_send_states(
                        key,
                        value,
                        own_user_id,
                        None,
                        key_request_states,
                        withheld_codes,
                    ),
                }));
                canonical_len += values.len();
            }
        }
    }
    converted
}

pub(super) fn classify_reaction_error(err: &matrix_sdk_ui::timeline::Error) -> TimelineFailureKind {
    match err {
        matrix_sdk_ui::timeline::Error::EventNotInTimeline(_) => {
            TimelineFailureKind::InvalidReactionTarget
        }
        _ => TimelineFailureKind::Sdk,
    }
}

#[cfg(test)]
mod edit_formatting_tests;

#[cfg(test)]
mod formatted_link_ranges_tests;

#[cfg(test)]
mod tests;

#[cfg(test)]
mod content_policy_tests;

#[cfg(test)]
mod notice_category_tests;

#[cfg(test)]
mod receipt_scope_tests;

#[cfg(test)]
mod profile_notice_tests;

#[cfg(test)]
mod pin_action_tests;

#[cfg(test)]
mod attachment_info_tests;

#[cfg(test)]
mod captionless_edit_tests;
