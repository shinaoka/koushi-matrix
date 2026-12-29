#[cfg(test)]
use std::collections::BTreeSet;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::mem::size_of;
use std::sync::{Arc, Mutex};

use futures_util::StreamExt;
use koushi_sdk::{
    MatrixClientSession, MatrixCommittedRoomTimelineCheckpoint as MatrixRoomSubscriptionCheckpoint,
    MatrixLiveTailRefreshCancellation, MatrixLiveTailRefreshResult, MatrixTimelineGapError,
    MatrixTimelineGapInspection, MatrixTimelineGapRepairResult,
};
use koushi_state::{AppAction, ThreadRootAttention, TimelineMediaGalleryItem};

use matrix_sdk::send_queue::{RoomSendQueueUpdate, SendHandle};
use matrix_sdk_ui::timeline::Timeline;
#[cfg(test)]
use matrix_sdk_ui::timeline::TimelineItem as SdkTimelineItem;
use tokio::sync::{broadcast, mpsc, oneshot, watch};

use crate::account_work::{
    AccountVisibility, AccountWorkKind, AccountWorkScheduler, RoomRepairWaitOutcome,
};
#[cfg(test)]
use crate::causal_projection::CausalProjectionId;
use crate::executor;
use crate::link_preview::LinkPreviewContext;
use crate::search::SearchIndexMessage;
use crate::startup_trace::{self, StartupPhase};
use crate::threads_list::ThreadRootProjectionService;
use koushi_protocol::command::MediaDownloadSelection;
use koushi_protocol::event::{
    CoreEvent, LinkPreview, PaginationDirection, TimelineDiff, TimelineItem, TimelineItemId,
    TimelineNavigationSnapshot, TimelineReadStateSync, TimelineResyncReason, TimelineSendState,
    TimelineViewportObservation,
};
use koushi_protocol::failure::{CoreFailure, TimelineFailureKind};
use koushi_protocol::ids::{
    RequestId, RuntimeConnectionId, TimelineBatchId, TimelineGeneration, TimelineKey, TimelineKind,
};

// BEGIN GENERATED SIBLING IMPORTS
use super::activity_index::CanonicalActivityIndex;
use super::diagnostics::{
    event_cache_origin_trace_token, record_live_catchup_gate, record_subscribe_stage,
    record_timeline_gap_demand, record_timeline_gap_projection_boundary,
    record_timeline_gap_repair_evaluation, trace_event_cache_diffs, trace_event_cache_items,
    trace_timeline_items, trace_timeline_paginate,
};
use super::display_projection::{DisplayProjectionContext, DisplayProjectionState};
use super::gap_repair::{
    GapRepairEvaluationDiagnosticSignature, GapRepairViewportWakeDecision, GlobalCommitDecision,
    GlobalCommitFence, GlobalResponseCommit, PendingLiveTailRefreshCompletion,
    PendingTimelineGapProjection, TimelineGapProjectionCorrelation, TimelineGapRepairTracker,
    TimelineGapRepairTrigger, historical_causal_projection_operation, projected_gaps_contain_id,
    rendered_live_edge_target, retain_room_subscription_checkpoint,
    room_checkpoint_advances_global_fence, should_record_gap_repair_evaluation,
};
use super::item_projection::{
    ReceiptObservationTarget, apply_link_previews_to_item, apply_timeline_item_visibility,
    cache_sdk_item_media_source, carry_resolved_send_failures, compact_receipt_summaries_by_row,
    emit_compact_receipt_summary_actions, has_readable_activity,
    live_event_window_ids_from_sdk_items, receipt_scope_for_timeline_kind, remember_local_echo,
    sdk_item_to_timeline_item, thread_auto_requestable_event_id, timeline_item_event_id,
    timeline_room_id, withheld_update_should_publish,
};
use super::manager::TimelineMessage;
use super::media::{
    MediaDownloadOutcome, PrivateMediaEntry, media_gallery_items_from_timeline_items,
    media_gallery_updated_action,
};
use super::navigation::{
    ActivePaginationTask, INITIAL_EMPTY_ROOM_BACKFILL_EVENT_COUNT,
    INITIAL_EMPTY_ROOM_HYDRATION_MAX_ROUNDS, InitialItemsRequestIdentity, PaginationCompletion,
    TimelineActorGenerationGate, emit_initial_items_for_generation,
    emit_timeline_events_for_generation, send_generation_fenced,
    should_hydrate_empty_initial_room_timeline,
};
use super::outbound_send::{
    MatrixTimelineSendEnqueueContext, PendingSendProjection, SharedSendCompletionCoordinator,
    TimelineSendEnqueueContext, TimelineSendTerminalIngress, run_send_queue_monitor,
    thread_activity_observed_action, thread_attention_action,
};
use super::preview_projection::PreviewProjectionCache;
use super::read_state::{ReadActorApplyKind, run_typing_notifications};
use super::relay::{
    HistoryUndecryptableEvidence, RELAY_RESTART_BASE_DELAY, RELAY_RESTART_MAX_DELAY,
    RelayRestartBackoff, TimelineRelayBatch, TimelineRelayControl, accepted_relay_batch,
    koushi_timeline_subscribe, run_diff_relay,
};
use super::room_key_recovery::{
    DecryptRetryController, DecryptRetrySettledResult, KeyRequestUiState,
    decrypt_retry_settlement_operation,
};
use super::thread_projection::{
    RoomThreadActivityIndex, ThreadAttentionCounters, ThreadAttentionTracker,
    thread_root_item_with_authoritative_aggregate, thread_summary_observations_for_windows,
};
// END GENERATED SIBLING IMPORTS
#[cfg(test)]
use super::gap_repair::TestGapRepairCompletionPause;
#[cfg(test)]
use super::thread_projection::ThreadAttentionBatchProvenance;

const TIMELINE_ACTOR_CONTROL_QUEUE_CAPACITY: usize = 16;

async fn subscribe_timeline_with_history(
    session: &MatrixClientSession,
    timeline: Arc<Timeline>,
) -> (
    eyeball_im::Vector<Arc<matrix_sdk_ui::timeline::TimelineItem>>,
    impl futures_util::Stream<
        Item = Vec<eyeball_im::VectorDiff<Arc<matrix_sdk_ui::timeline::TimelineItem>>>,
    > + Send
    + use<>,
) {
    let started = std::time::Instant::now();
    let before = koushi_sdk::persisted_read_sample(session).await;
    let (items, stream) = koushi_timeline_subscribe(timeline).await;
    let after = koushi_sdk::persisted_read_sample(session).await;
    koushi_sdk::record_persisted_read_delta(
        koushi_diagnostics::HistoryOrigin::Hydration,
        before,
        after,
        started.elapsed(),
        items.len() as u64,
    );
    (items, stream)
}

/// #1634: whether beginning the foreground gap demand inspects gaps now. A
/// selection's begin inspects only visible gaps (its live-tail snapshot
/// inspects the rest); a resume after a hold always does, since projected gaps
/// may have changed while held.
pub(super) fn gap_demand_begin_inspects(resumed: bool, visible_gap_count: usize) -> bool {
    resumed || visible_gap_count > 0
}

fn should_fetch_members(kind: &TimelineKind) -> bool {
    matches!(
        kind,
        TimelineKind::Room { .. } | TimelineKind::Focused { .. }
    )
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum ThreadSummaryProjectionWake {
    Updated {
        root_event_id: String,
        activity_revision: u64,
        summary_revision: u64,
    },
    Cleared {
        root_event_id: String,
        activity_revision: u64,
        summary_revision: u64,
    },
}

#[derive(Clone)]
pub(super) struct ThreadSummaryProjectionIngress {
    tx: watch::Sender<BTreeMap<String, ThreadSummaryProjectionWake>>,
}

impl ThreadSummaryProjectionIngress {
    pub(super) fn channel() -> (
        Self,
        watch::Receiver<BTreeMap<String, ThreadSummaryProjectionWake>>,
    ) {
        let (tx, rx) = watch::channel(BTreeMap::new());
        (Self { tx }, rx)
    }

    /// Latest-wins, bounded publication. The watch value remains owned until
    /// the Room actor atomically drains it, so manager publication never waits
    /// for the ordinary actor mailbox.
    pub(super) fn publish(&self, wake: ThreadSummaryProjectionWake) {
        let (root_event_id, activity_revision, summary_revision) = match &wake {
            ThreadSummaryProjectionWake::Updated {
                root_event_id,
                activity_revision,
                summary_revision,
            }
            | ThreadSummaryProjectionWake::Cleared {
                root_event_id,
                activity_revision,
                summary_revision,
            } => (root_event_id.clone(), *activity_revision, *summary_revision),
        };
        self.tx.send_modify(|pending| {
            assert!(
                pending.contains_key(&root_event_id)
                    || pending.len() < crate::threads_list::THREAD_SUMMARY_PROJECTION_MAX_ROOTS,
                "thread-summary projection wake slots exceeded"
            );
            let newer = pending.get(&root_event_id).is_none_or(|current| {
                let current_revisions = match current {
                    ThreadSummaryProjectionWake::Updated {
                        activity_revision,
                        summary_revision,
                        ..
                    }
                    | ThreadSummaryProjectionWake::Cleared {
                        activity_revision,
                        summary_revision,
                        ..
                    } => (*activity_revision, *summary_revision),
                };
                (activity_revision, summary_revision) >= current_revisions
            });
            if newer {
                pending.insert(root_event_id.clone(), wake);
            }
        });
    }

    fn drain(
        &self,
        receiver: &mut watch::Receiver<BTreeMap<String, ThreadSummaryProjectionWake>>,
    ) -> Vec<ThreadSummaryProjectionWake> {
        let mut drained = BTreeMap::new();
        loop {
            self.tx.send_modify(|pending| drained.append(pending));
            // Mark the clear (or a racing publication) observed. If a publisher
            // won before this borrow, the non-empty check loops and drains it;
            // if it wins after the check, `changed()` remains ready.
            receiver.borrow_and_update();
            if self.tx.borrow().is_empty() {
                break;
            }
        }
        drained.into_values().collect()
    }
}

enum ThreadUnreadRefresh {
    Incremental,
    Outstanding,
    Root(String),
}

pub(super) enum TimelineActorMessage {
    PrepareColdRoomRelease(super::cold_room::ColdRoomFence),
    BindHistoryRecovery(mpsc::Sender<crate::room::RoomMessage>),
    /// #1676: the event-focused cache behind a `Focused` actor's SDK timeline,
    /// retained from its build so the forward end can read its last event.
    BindFocusedCache(matrix_sdk::event_cache::EventFocusedCache),
    ReadReceiptWindow {
        source: koushi_protocol::view::ReceiptSourceRef,
        start: u64,
        limit: koushi_protocol::view::ReaderWindowLimit,
        response: oneshot::Sender<
            Result<
                super::receipt_endpoints::RawReceiptWindow,
                crate::view_scope_lifecycle::ScopeError,
            >,
        >,
    },
    /// #1981: whether the published display window shows `event_id` as a row.
    ShowsEvent {
        event_id: String,
        response: oneshot::Sender<bool>,
    },
    /// #1634 / #1973: whether the published display window shows a self-authored
    /// delivered event carrying `unsigned.org.matrix.msc4140.delay_id`.
    ShowsDelayedEvent {
        delay_id: String,
        response: oneshot::Sender<bool>,
    },
    RoomSubscriptionCheckpoint(MatrixRoomSubscriptionCheckpoint),
    /// Ordered generation advance for a retained room whose subscription set
    /// changed because another room was added/removed (issue #518). The actor
    /// must accept new-generation checkpoints after this message is processed.
    UpdateSubscriptionGeneration(u64),
    /// #1259: re-overlay the room root items whose thread unread changed because a
    /// read marker advanced outside this actor.
    RefreshThreadUnread,
    /// #2795: re-read one thread root's SDK unread after a specific thread read.
    RefreshThreadUnreadRoot {
        root_event_id: String,
    },
    /// #2080: repaint this thread timeline's root row from the room timeline's
    /// reaction groups.
    RefreshThreadRootReactions,
    GlobalResponseCommitted(GlobalResponseCommit),
    StartLiveTailRefresh {
        epoch: u64,
        operation_generation: u64,
        limit: u16,
    },
    CancelLiveTailNetwork {
        operation_generation: u64,
        acknowledged: oneshot::Sender<()>,
    },
    LiveTailRefreshFinished {
        actor_generation: u64,
        epoch: u64,
        operation_generation: u64,
        requested_limit: u16,
        result: MatrixLiveTailRefreshResult,
        duration_ms: u128,
    },
    InspectTimelineGaps {
        trigger: TimelineGapRepairTrigger,
    },
    TimelineGapInspectionFinished {
        serial: u64,
        trigger: TimelineGapRepairTrigger,
        committed_response: Option<MatrixRoomSubscriptionCheckpoint>,
        global_commit: Option<GlobalResponseCommit>,
        result: Result<MatrixTimelineGapInspection, MatrixTimelineGapError>,
    },
    TimelineGapRepairFinished {
        serial: u64,
        trigger: TimelineGapRepairTrigger,
        repaired_live_edge_fallback: bool,
        result: Result<MatrixTimelineGapRepairResult, MatrixTimelineGapError>,
    },
    TimelineGapRelaySettlementDue {
        actor_generation: u64,
        repair_generation: u64,
        trigger: TimelineGapRepairTrigger,
    },
    Paginate {
        request_id: RequestId,
        direction: PaginationDirection,
        event_count: u16,
    },
    CancelPagination {
        request_id: RequestId,
    },
    CancelLinkPreviews {
        request_id: RequestId,
    },
    PaginationFinished {
        serial: u64,
        request_id: RequestId,
        direction: PaginationDirection,
        completion: PaginationCompletion,
    },
    OwnReadReceiptChanged,
    ReturnToLive {
        request_id: RequestId,
    },
    ObserveViewport {
        observation: TimelineViewportObservation,
    },
    BeginGapRepairDemand,
    /// #1634: begin the foreground demand a gap-repair hold deferred. Unlike
    /// a selection's begin it always inspects: projected gaps may have changed
    /// while the demand was held.
    ResumeGapRepairDemand,
    EndGapRepairDemand,
    LoadMessageSource {
        request_id: RequestId,
        event_id: String,
    },
    ReplyQuoteOriginalLoaded {
        event_id: String,
        token: super::reply_quote_hydration::HydrationToken,
        outcome: super::reply_quote_hydration::OriginalLookupOutcome,
    },
    ReplyQuoteRetryDue {
        event_id: String,
        token: super::reply_quote_hydration::HydrationToken,
    },
    RequestRoomKey {
        request_id: Option<RequestId>,
        event_id: String,
        origin: koushi_protocol::command::KeyRequestOrigin,
    },
    RequestLateDecryption {
        request_id: Option<RequestId>,
        trigger: &'static str,
    },
    RoomKeyRecoveryTick {
        session_id: String,
        attempt: u32,
        actor_generation: u64,
    },
    RoomKeyRecoveryStepFinished {
        session_id: String,
        attempt: u32,
        stage: super::recovery_model::RecoveryStage,
        actor_generation: u64,
        outcome: super::recovery_model::RecoveryStepOutcome,
    },
    RoomKeyWithheldObserved {
        room_id: String,
        session_id: String,
        code: &'static str,
    },
    DecryptRetryTimeout {
        operation: u64,
        actor_generation: u64,
    },
    DecryptRetryNetworkFinished {
        event_id: String,
        operation: u64,
        actor_generation: u64,
        request_id: Option<RequestId>,
        outcome: super::room_key_recovery::DecryptRetryNetworkOutcome,
    },
    RetrySend {
        request_id: RequestId,
        transaction_id: String,
    },
    CancelSend {
        request_id: RequestId,
        transaction_id: String,
    },
    DownloadMedia {
        request_id: RequestId,
        event_id: String,
        selection: MediaDownloadSelection,
    },
    RequestReplyQuoteThumbnail {
        request_id: RequestId,
        quoted_event_id: String,
    },
    /// #2545 stage 4: a reply-quote task of the display demand ledger.
    DisplayExecutor(crate::display_demand_service::DisplayExecutorCommand),
    /// #1969: load older media into the room gallery.
    PaginateMediaGallery,
    /// #1969: rows or a page outcome from the media browser task `serial`.
    MediaBrowserUpdate {
        serial: u64,
        update: super::media_browser::MediaBrowserUpdate,
    },
    /// #2713: the SDK unloaded old history, or did not.
    HistoryTrimFinished {
        trimmed: bool,
        /// Something else was using the history; ask again.
        retry: bool,
    },
    MediaDownloadFinished {
        request_id: RequestId,
        event_id: String,
        outcome: MediaDownloadOutcome,
    },
    ReplyQuoteThumbnailFinished {
        request_id: RequestId,
        quoted_event_id: String,
        /// The worker's identity in `reply_quote_thumbnail_tasks`.
        task: u64,
        source: PrivateMediaEntry,
        outcome: MediaDownloadOutcome,
    },
    ApplyReadSuccess {
        kind: ReadActorApplyKind,
        event_id: String,
        acknowledged: oneshot::Sender<bool>,
    },
    ReadStateProjection {
        local_viewed_event_id: Option<String>,
        server_confirmed_read_event_id: Option<String>,
        sync: TimelineReadStateSync,
    },
    ReadStatePolicyChanged {
        send_read_receipts: bool,
    },
    DisplayPolicyChanged {
        /// #1110: the redaction display preference, applied by Rust so the
        /// renderer never owns a second visibility policy.
        hide_redacted: bool,
        /// #2041: whether profile and membership notices are shown at all.
        show_room_and_member_changes: bool,
    },
    RefreshPendingSendProjection {
        actor_generation: u64,
        projections: Vec<PendingSendProjection>,
        acknowledged: oneshot::Sender<bool>,
    },
    TypingUsersUpdated(Vec<String>),
    IgnoredUsersUpdated(std::collections::BTreeSet<String>),
    OwnAvatarUpdated(Option<String>),
    LoadLinkPreviews {
        request_id: RequestId,
        event_id: String,
    },
    LinkPreviewsFetched {
        request_id: RequestId,
        event_id: String,
        previews: Vec<LinkPreview>,
        pending_count: usize,
        ready_count: usize,
        failed_count: usize,
        elapsed_ms: u128,
    },
    HideLinkPreview {
        request_id: RequestId,
        event_id: String,
    },
    LinkPreviewPolicyChanged {
        unencrypted_global_enabled: bool,
        encrypted_global_enabled: bool,
        room_enabled: Option<bool>,
        gif_picker: koushi_state::GifPickerSettings,
    },
    /// Internal: send completed (from send queue monitor task).
    SendQueueUpdate(RoomSendQueueUpdate),
    /// Internal: send queue broadcast lagged and the actor must resync the
    /// SDK-owned local echo snapshot before projecting outbound send states.
    SendQueueLagged,
    /// Internal: re-emit the current navigation_items as InitialItems without
    /// tearing down the SDK subscription. A user-command Subscribe supplies
    /// its exact cause; internal recovery replay is causeless.
    ReplayInitialItems {
        cause_request_id: Option<RequestId>,
    },
    /// Inject one SDK-shaped batch through the normal diff path and wait for
    /// the actor to settle it. Used by tests that need an acknowledged diff
    /// seam (ignored-user reset), not by the removed anchor restore (#1395).
    #[cfg(test)]
    TestInjectDiff {
        diffs: Vec<eyeball_im::VectorDiff<Arc<SdkTimelineItem>>>,
        projections: BTreeSet<CausalProjectionId>,
        acknowledged: oneshot::Sender<()>,
    },
    #[cfg(test)]
    TestArmGapRepairAdmissionPause {
        pause: super::gap_repair::TestGapRepairAdmissionPause,
        acknowledged: oneshot::Sender<()>,
    },
    #[cfg(test)]
    TestArmGapRepairCompletionPause {
        pause: TestGapRepairCompletionPause,
        acknowledged: oneshot::Sender<()>,
    },
    #[cfg(test)]
    TestDecryptRetryOperation {
        event_id: String,
        response: oneshot::Sender<Option<u64>>,
    },
    #[cfg(test)]
    TestObserveDecryptRetryNetworkFinished {
        tx: mpsc::UnboundedSender<(
            String,
            u64,
            super::room_key_recovery::DecryptRetryNetworkOutcome,
        )>,
        acknowledged: oneshot::Sender<()>,
    },
    /// #2545 stage 5: read the reply-quote bookkeeping of one quoted event.
    #[cfg(test)]
    TestRecoverReplyQuote {
        path: super::media::TestQuoteRecovery,
        remove_row: bool,
        renew_interim: bool,
        quoted_event_id: String,
        response: oneshot::Sender<super::media::ReplyQuoteProbe>,
    },
    #[cfg(test)]
    TestReplyQuoteProbe {
        quoted_event_id: String,
        response: oneshot::Sender<super::media::ReplyQuoteProbe>,
    },
    #[cfg(test)]
    TestGallerySourceProbe {
        event_id: String,
        revision: u64,
        response: oneshot::Sender<super::media::GallerySourceProbe>,
    },
    #[cfg(test)]
    Barrier(oneshot::Sender<()>),
}

pub(super) enum TimelineActorControl {
    ReplayInitialItems {
        cause_request_id: RequestId,
    },
    RefreshThreadUnread,
    RefreshThreadUnreadRoot {
        root_event_id: String,
    },
    /// #2080: the room timeline reprojected this thread root's reaction groups.
    RefreshThreadRootReactions,
    StartLiveTailRefresh {
        epoch: u64,
        operation_generation: u64,
        limit: u16,
    },
    CancelLiveTailNetwork {
        operation_generation: u64,
        acknowledged: oneshot::Sender<()>,
    },
    ApplyReadSuccess {
        kind: ReadActorApplyKind,
        event_id: String,
        acknowledged: oneshot::Sender<bool>,
    },
    ReadStateProjection {
        local_viewed_event_id: Option<String>,
        server_confirmed_read_event_id: Option<String>,
        sync: TimelineReadStateSync,
    },
    ReadStatePolicyChanged {
        send_read_receipts: bool,
    },
    DisplayPolicyChanged {
        hide_redacted: bool,
        show_room_and_member_changes: bool,
    },
    BeginGapRepairDemand,
    /// #1634: begin the foreground demand a gap-repair hold deferred. Unlike
    /// a selection's begin it always inspects: projected gaps may have changed
    /// while the demand was held.
    ResumeGapRepairDemand,
    EndGapRepairDemand,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) struct TimelineActorCleanupState {
    shutdown_requested: bool,
    end_gap_demand_serial: u64,
    cancel_network_serial: u64,
    cancel_network_operation_generation: u64,
    pub(super) cancel_pagination_serial: u64,
    pub(super) cancel_link_previews_serial: u64,
}

#[derive(Clone)]
pub(super) struct TimelineActorCleanupIngress {
    tx: watch::Sender<TimelineActorCleanupState>,
    pub(super) actor_activity: Arc<std::sync::atomic::AtomicU64>,
}

impl TimelineActorCleanupIngress {
    pub(super) fn note_actor_activity(&self) {
        use std::sync::atomic::Ordering;
        let _ = self
            .actor_activity
            .fetch_update(Ordering::Release, Ordering::Relaxed, |serial| {
                serial.checked_add(1)
            });
    }

    pub(super) fn channel() -> (Self, watch::Receiver<TimelineActorCleanupState>) {
        let (tx, rx) = watch::channel(TimelineActorCleanupState::default());
        (
            Self {
                tx,
                actor_activity: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            },
            rx,
        )
    }

    fn request_shutdown(&self) {
        self.tx.send_modify(|state| state.shutdown_requested = true);
    }

    fn end_gap_repair_demand(&self) {
        self.tx.send_modify(|state| {
            state.end_gap_demand_serial = state.end_gap_demand_serial.wrapping_add(1).max(1);
        });
    }

    fn cancel_live_tail_network(&self, operation_generation: u64) {
        self.tx.send_modify(|state| {
            state.cancel_network_serial = state.cancel_network_serial.wrapping_add(1).max(1);
            state.cancel_network_operation_generation = operation_generation;
        });
    }

    fn cancel_pagination(&self) {
        self.tx.send_modify(|state| {
            state.cancel_pagination_serial = state.cancel_pagination_serial.wrapping_add(1).max(1);
        });
    }

    fn cancel_link_previews(&self) {
        self.tx.send_modify(|state| {
            state.cancel_link_previews_serial =
                state.cancel_link_previews_serial.wrapping_add(1).max(1);
        });
    }
}

impl From<TimelineActorControl> for TimelineActorMessage {
    fn from(control: TimelineActorControl) -> Self {
        match control {
            TimelineActorControl::ReplayInitialItems { cause_request_id } => {
                Self::ReplayInitialItems {
                    cause_request_id: Some(cause_request_id),
                }
            }
            TimelineActorControl::RefreshThreadUnread => Self::RefreshThreadUnread,
            TimelineActorControl::RefreshThreadUnreadRoot { root_event_id } => {
                Self::RefreshThreadUnreadRoot { root_event_id }
            }
            TimelineActorControl::RefreshThreadRootReactions => Self::RefreshThreadRootReactions,
            TimelineActorControl::StartLiveTailRefresh {
                epoch,
                operation_generation,
                limit,
            } => Self::StartLiveTailRefresh {
                epoch,
                operation_generation,
                limit,
            },
            TimelineActorControl::CancelLiveTailNetwork {
                operation_generation,
                acknowledged,
            } => Self::CancelLiveTailNetwork {
                operation_generation,
                acknowledged,
            },
            TimelineActorControl::ApplyReadSuccess {
                kind,
                event_id,
                acknowledged,
            } => Self::ApplyReadSuccess {
                kind,
                event_id,
                acknowledged,
            },
            TimelineActorControl::ReadStateProjection {
                local_viewed_event_id,
                server_confirmed_read_event_id,
                sync,
            } => Self::ReadStateProjection {
                local_viewed_event_id,
                server_confirmed_read_event_id,
                sync,
            },
            TimelineActorControl::ReadStatePolicyChanged { send_read_receipts } => {
                Self::ReadStatePolicyChanged { send_read_receipts }
            }
            TimelineActorControl::DisplayPolicyChanged {
                hide_redacted,
                show_room_and_member_changes,
            } => Self::DisplayPolicyChanged {
                hide_redacted,
                show_room_and_member_changes,
            },
            TimelineActorControl::BeginGapRepairDemand => Self::BeginGapRepairDemand,
            TimelineActorControl::ResumeGapRepairDemand => Self::ResumeGapRepairDemand,
            TimelineActorControl::EndGapRepairDemand => Self::EndGapRepairDemand,
        }
    }
}

/// #1110: project a raw SDK item window into canonical items with the one
/// authoritative visibility policy already applied.
///
/// The initial-hydration decision and the actor's first item list must agree on
/// which rows a reader can actually see, so both use this projection instead of
/// counting raw SDK items.
fn project_initial_items<'a>(
    key: &TimelineKey,
    sdk_items: impl IntoIterator<Item = &'a Arc<matrix_sdk_ui::timeline::TimelineItem>>,
    own_user_id: Option<&matrix_sdk::ruma::UserId>,
    hide_redacted: bool,
    ignored_user_ids: &std::collections::BTreeSet<String>,
    show_room_and_member_changes: bool,
) -> Vec<TimelineItem> {
    sdk_items
        .into_iter()
        .map(|item| sdk_item_to_timeline_item(key, item, own_user_id))
        .map(|mut item| {
            apply_timeline_item_visibility(
                &mut item,
                hide_redacted,
                ignored_user_ids,
                show_room_and_member_changes,
            );
            item
        })
        .collect()
}

pub(super) async fn reserve_canonical_activity_action(
    action_tx: &mpsc::Sender<Vec<AppAction>>,
    key: &TimelineKey,
) -> Option<mpsc::OwnedPermit<Vec<AppAction>>> {
    if !matches!(key.kind, TimelineKind::Room { .. }) {
        return None;
    }
    action_tx.clone().reserve_owned().await.ok()
}

/// Ordered delivery for projection state-machine actions. These transitions
/// must wait for reducer capacity; `try_send` would let Core/frontend retain a
/// root snapshot while AppState permanently misses its matching transition.
pub(super) async fn emit_app_action_reliable(
    action_tx: &mpsc::Sender<Vec<AppAction>>,
    action: AppAction,
) -> bool {
    action_tx.send(vec![action]).await.is_ok()
}

pub(super) struct TimelineActorHandle {
    pub(super) tx: mpsc::Sender<TimelineActorMessage>,
    pub(super) control_tx: Option<mpsc::Sender<TimelineActorControl>>,
    pub(super) thread_summary_projection: ThreadSummaryProjectionIngress,
    pub(super) position_rx: Option<watch::Receiver<Arc<TimelinePositionIndex>>>,
    pub(super) task: Option<executor::JoinHandle<()>>,
    pub(super) auxiliary_tasks: Vec<executor::JoinHandle<()>>,
    pub(super) subscription_generation: Option<u64>,
    pub(super) enqueue_context: Option<TimelineSendEnqueueContext>,
}

fn text_len(text: &str) -> u64 {
    u64::try_from(text.len()).unwrap_or(u64::MAX)
}

fn position_index_text_bytes(item: &TimelineItem) -> u64 {
    let mut bytes = 0_u64;
    if let Some(body) = &item.body {
        bytes = bytes.saturating_add(text_len(body));
    }
    if let Some(formatted) = &item.formatted {
        bytes = bytes.saturating_add(text_len(&formatted.html));
        bytes = bytes.saturating_add(text_len(&formatted.plain_text));
    }
    bytes
}

fn same_position_index_inputs(before: &TimelineItem, after: &TimelineItem) -> bool {
    let before_id = match &before.id {
        TimelineItemId::Event { event_id } => Some(event_id.as_str()),
        _ => None,
    };
    let after_id = match &after.id {
        TimelineItemId::Event { event_id } => Some(event_id.as_str()),
        _ => None,
    };
    before_id == after_id
        && position_index_text_bytes(before) == position_index_text_bytes(after)
        && has_readable_activity(before) == has_readable_activity(after)
        && before.body.is_some() == after.body.is_some()
        && before.formatted.is_some() == after.formatted.is_some()
        && before.media.is_some() == after.media.is_some()
        && before.is_redacted == after.is_redacted
        && before.thread_root == after.thread_root
}

/// Whether a committed batch can leave the position index (ranks, text totals,
/// newest readable row, generation) untouched. Metadata-only `Set` batches
/// (reactions, link previews, quote settlement, thread-summary overlay) skip
/// rebuilding every rank and text total.
pub(super) fn timeline_position_index_unchanged<'a>(
    diffs: &[TimelineDiff],
    replaced: &[TimelineItem],
    added: impl IntoIterator<Item = &'a TimelineItem>,
) -> bool {
    if !diffs
        .iter()
        .all(|diff| matches!(diff, TimelineDiff::Set { .. }))
    {
        return false;
    }
    let added = added.into_iter().collect::<Vec<_>>();
    replaced.len() == added.len()
        && replaced
            .iter()
            .zip(added)
            .all(|(before, after)| same_position_index_inputs(before, after))
}

pub(super) struct TimelinePositionIndex {
    pub(super) generation: u128,
    pub(super) ranks: HashMap<String, u64>,
    /// Newest row of the main conversation this window holds (#2030 B2).
    pub(super) newest_readable_event_id: Option<String>,
    /// Lower bound of the resident projection's inline struct bytes (#1394).
    pub(super) resident_item_struct_bytes: u64,
    /// Bytes of resident message text this actor projects (#1394). Lower
    /// bound only: shared and derived allocations are not counted.
    pub(super) resident_item_text_bytes: u64,
}

impl TimelinePositionIndex {
    pub(super) fn from_items(
        actor_generation: u64,
        timeline_generation: TimelineGeneration,
        items: &[TimelineItem],
    ) -> Self {
        let generation = (u128::from(actor_generation) << 64) | u128::from(timeline_generation.0);
        let ranks = items
            .iter()
            .enumerate()
            .filter_map(|(rank, item)| {
                let TimelineItemId::Event { event_id } = &item.id else {
                    return None;
                };
                Some((event_id.clone(), rank.try_into().unwrap_or(u64::MAX)))
            })
            .collect();
        let resident_item_struct_bytes = u64::try_from(items.len())
            .unwrap_or(u64::MAX)
            .saturating_mul(size_of::<TimelineItem>() as u64);
        let resident_item_text_bytes = items.iter().fold(0_u64, |total, item| {
            let mut bytes = total;
            if let Some(body) = &item.body {
                bytes = bytes.saturating_add(text_len(body));
            }
            if let Some(formatted) = &item.formatted {
                bytes = bytes.saturating_add(text_len(&formatted.html));
                bytes = bytes.saturating_add(text_len(&formatted.plain_text));
            }
            bytes
        });
        // The newest row a room read boundary could name: a row with content of
        // its own, not a state change or a thread reply.
        let newest_readable_event_id = items
            .iter()
            .filter(|item| has_readable_activity(item))
            .filter_map(timeline_item_event_id)
            .next_back()
            .map(str::to_owned);
        Self {
            generation,
            ranks,
            newest_readable_event_id,
            resident_item_struct_bytes,
            resident_item_text_bytes,
        }
    }

    /// The newest event of the main conversation this window can place; a read
    /// boundary naming it has no readable row after it (#2030 B2).
    pub(super) fn newest_readable_event_id(&self) -> Option<&str> {
        self.newest_readable_event_id.as_deref()
    }

    pub(super) fn evidence(
        &self,
        event_id: &str,
    ) -> Option<crate::read_state::ReadPositionEvidence> {
        self.ranks
            .get(event_id)
            .copied()
            .map(|rank| crate::read_state::ReadPositionEvidence {
                generation: self.generation,
                rank,
            })
    }

    pub(super) fn actor_generation(&self) -> u64 {
        (self.generation >> 64) as u64
    }
}

impl TimelineActorHandle {
    pub(super) fn thread_summary_projection(&self) -> &ThreadSummaryProjectionIngress {
        &self.thread_summary_projection
    }

    pub(super) async fn send(&self, msg: TimelineActorMessage) -> bool {
        let Ok(permit) = self.tx.reserve().await else {
            return false;
        };
        self.note_cold_room_activity();
        permit.send(msg);
        true
    }

    pub(super) fn try_reserve(
        &self,
    ) -> Result<mpsc::Permit<'_, TimelineActorMessage>, mpsc::error::TrySendError<()>> {
        self.tx.try_reserve()
    }

    pub(super) async fn send_control(&self, control: TimelineActorControl) -> bool {
        match &self.control_tx {
            Some(tx) => {
                let Ok(permit) = tx.reserve().await else {
                    return false;
                };
                self.note_cold_room_activity();
                permit.send(control);
                true
            }
            None => self.send(control.into()).await,
        }
    }

    fn try_send_control(&self, control: TimelineActorControl) -> bool {
        match &self.control_tx {
            Some(tx) => {
                let Ok(permit) = tx.try_reserve() else {
                    return false;
                };
                self.note_cold_room_activity();
                permit.send(control);
            }
            None => {
                let Ok(permit) = self.tx.try_reserve() else {
                    return false;
                };
                self.note_cold_room_activity();
                permit.send(control.into());
            }
        }
        true
    }

    pub(super) fn note_cold_room_activity(&self) {
        if let Some(cleanup) = self.cleanup_ingress() {
            cleanup.note_actor_activity();
        }
    }

    pub(super) fn cold_room_activity(&self) -> Option<u64> {
        let serial = self
            .cleanup_ingress()?
            .actor_activity
            .load(std::sync::atomic::Ordering::Acquire);
        (serial != u64::MAX).then_some(serial)
    }

    pub(super) fn end_gap_repair_demand(&self) {
        if let Some(cleanup) = self.cleanup_ingress() {
            cleanup.end_gap_repair_demand();
        } else {
            let _ = self.try_send_control(TimelineActorControl::EndGapRepairDemand);
        }
    }

    pub(super) fn cancel_live_tail_network(&self, operation_generation: u64) -> bool {
        if let Some(cleanup) = self.cleanup_ingress() {
            cleanup.cancel_live_tail_network(operation_generation);
            true
        } else {
            let (acknowledged, _acknowledgement) = oneshot::channel();
            self.try_send_control(TimelineActorControl::CancelLiveTailNetwork {
                operation_generation,
                acknowledged,
            })
        }
    }

    pub(super) fn cancel_pagination_after_commit(&self) {
        if let Some(cleanup) = self.cleanup_ingress() {
            cleanup.cancel_pagination();
        }
    }

    pub(super) fn cancel_link_previews_after_commit(&self) {
        if let Some(cleanup) = self.cleanup_ingress() {
            cleanup.cancel_link_previews();
        }
    }

    pub(super) fn cleanup_ingress(&self) -> Option<&TimelineActorCleanupIngress> {
        match self.enqueue_context.as_ref() {
            Some(TimelineSendEnqueueContext::Matrix(context)) => context.cleanup.as_ref(),
            #[cfg(test)]
            Some(TimelineSendEnqueueContext::Synthetic { .. }) => None,
            #[cfg(test)]
            Some(TimelineSendEnqueueContext::CleanupProbe { cleanup }) => Some(cleanup),
            None => None,
        }
    }

    pub(super) fn read_position(
        &self,
        event_id: &str,
    ) -> Option<crate::read_state::ReadPositionEvidence> {
        self.position_rx
            .as_ref()
            .and_then(|receiver| receiver.borrow().evidence(event_id))
    }

    pub(super) fn read_position_index(&self) -> Option<Arc<TimelinePositionIndex>> {
        self.position_rx
            .as_ref()
            .map(|receiver| Arc::clone(&receiver.borrow()))
    }

    pub(super) async fn stop(mut self) {
        for task in &self.auxiliary_tasks {
            task.abort();
        }
        if let Some(cleanup) = self.cleanup_ingress() {
            cleanup.request_shutdown();
        } else if let Some(task) = self.task.as_ref() {
            task.abort();
        }
        if let Some(task) = self.task.as_mut() {
            let _ = task.await;
            self.task.take();
        }
        while let Some(task) = self.auxiliary_tasks.last_mut() {
            let _ = task.await;
            self.auxiliary_tasks.pop();
        }
    }
}

impl Drop for TimelineActorHandle {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
        }
        for task in &self.auxiliary_tasks {
            task.abort();
        }
    }
}

pub(super) struct LocalViewedBoundary {
    pub(super) event_id: String,
    pub(super) position: Option<crate::read_state::ReadPositionEvidence>,
}

pub(super) struct TimelineActor {
    cold_room_fence: Option<super::cold_room::ColdRoomFence>,
    pub(super) history_recovery: Option<mpsc::Sender<crate::room::RoomMessage>>,
    /// #2795: incremental UTD evidence for the room history-recovery report.
    pub(super) history_undecryptable_evidence: HistoryUndecryptableEvidence,
    pub(super) key: TimelineKey,
    pub(super) timeline: Arc<Timeline>,
    pub(super) session: Arc<MatrixClientSession>,
    pub(super) action_tx: mpsc::Sender<Vec<AppAction>>,
    pub(super) event_tx: broadcast::Sender<CoreEvent>,
    pub(super) msg_tx: mpsc::Sender<TimelineActorMessage>,
    msg_rx: mpsc::Receiver<TimelineActorMessage>,
    control_rx: mpsc::Receiver<TimelineActorControl>,
    cleanup_rx: watch::Receiver<TimelineActorCleanupState>,
    last_end_gap_demand_cleanup_serial: u64,
    last_cancel_network_cleanup_serial: u64,
    last_cancel_pagination_cleanup_serial: u64,
    last_cancel_link_previews_cleanup_serial: u64,
    pub(super) position_tx: watch::Sender<Arc<TimelinePositionIndex>>,
    pub(super) relay_control_tx: mpsc::Sender<TimelineRelayControl>,
    relay_control_rx: mpsc::Receiver<TimelineRelayControl>,
    pub(super) relay_data_rx: Option<mpsc::Receiver<TimelineRelayBatch>>,
    pub(super) relay_task: Option<executor::JoinHandle<()>>,
    pub(super) relay_restart_backoff: RelayRestartBackoff,
    pub(super) relay_restart_task: Option<executor::JoinHandle<()>>,
    pub(super) generation: TimelineGeneration,
    /// Stable identity of the actor-owned InitialItems projection. Replays
    /// preserve this id so a remounted consumer acknowledges the same owner.
    pub(super) projection_request_id: RequestId,
    pub(super) initial_projection_committed: bool,
    pub(super) next_batch_id: TimelineBatchId,
    /// Correlates send queue completions across the enqueue / SentEvent race.
    pub(super) send_completion: SharedSendCompletionCoordinator,
    /// SDK transaction id -> Rust-owned outbound send state.
    pub(super) send_statuses: HashMap<String, TimelineSendState>,
    /// SDK transaction id -> SDK send handle used for retry/cancel.
    pub(super) send_handles: HashMap<String, SendHandle>,
    /// Manager-owned sends retained even when the SDK local echo is omitted.
    pub(super) pending_send_projections: Vec<PendingSendProjection>,
    /// Current account user id, used to project reaction ownership.
    pub(super) own_user_id: Option<matrix_sdk::ruma::OwnedUserId>,
    /// #2059: the account avatar the SDK knows for the session user, when it is
    /// known. The display projection fills a self-authored row's missing sender
    /// avatar from it, so it must follow profile updates.
    pub(super) own_avatar_mxc_uri: Option<String>,
    /// event_id → SDK transaction id for events this actor sent. Used to
    /// address local-echo items whose remote echo has not arrived (e.g.
    /// some Sliding Sync implementations do not echo own events into the timeline),
    /// so edit/redact by event id can fall back to the transaction identity.
    pub(super) sent_event_txns: super::mutation::SentEventTransactions,
    /// event_id -> SDK media source. This cache may contain encrypted media
    /// keys/hashes and must never be serialized or logged.
    pub(super) media_sources: HashMap<String, PrivateMediaEntry>,
    /// Event IDs for which a download is currently in flight. Prevents duplicate
    /// concurrent downloads when the user clicks an attachment repeatedly.
    pub(super) media_downloads_in_progress: HashSet<String>,
    /// In-flight media download workers keyed by event id; aborted on actor drop.
    pub(super) display_jobs: HashMap<crate::display_demand::JobId, executor::JoinHandle<()>>,
    pub(super) media_download_tasks: HashMap<String, executor::JoinHandle<()>>,
    /// In-flight reply-quote thumbnail workers, keyed by quoted event, with
    /// the identity each worker's completion carries; the map is also the
    /// coalescing gate and is aborted on actor drop.
    pub(super) reply_quote_thumbnail_tasks: HashMap<String, (u64, executor::JoinHandle<()>)>,
    /// The identity of the next reply-quote thumbnail worker. A completion
    /// whose identity no longer names the map's worker (it was cancelled,
    /// released or replaced while its message was queued) is stale.
    pub(super) next_reply_quote_thumbnail_task: u64,
    /// #2545 stage 4: display demand jobs waiting for a quote download, by
    /// quoted event. Each ticket reports its job's settlement exactly once;
    /// a ticket dropped with the actor reports it cancelled.
    pub(super) reply_quote_display_jobs:
        HashMap<String, Vec<crate::display_demand_service::DisplayJobTicket>>,
    /// Quoted events a legacy transport without display demand requested. Their
    /// thumbnail state is kept as before when the ledger releases the quote.
    pub(super) reply_quote_interim_consumers: HashSet<String>,
    /// #2545 stage 5: quotes released by the ledger whose state still waits
    /// for a worker or is kept for a consumed interim registration.
    pub(super) reply_quote_release_marks: super::media::ReplyQuoteReleaseMarks,
    /// #2509: the reply-quote thumbnail entry handed out per quoted event. The
    /// quoted original is usually not resident, so a hold follows the rows that
    /// quote it instead: it is released after the batch in which the last
    /// resident row quoting that event leaves the window, and replaced on a
    /// refresh.
    pub(super) reply_quote_media_pins: super::media::MediaCachePins,
    /// Reliable Files metadata mutation sender; absent before a search session.
    pub(super) search_index_tx: Option<mpsc::Sender<crate::search::SearchIndexMessage>>,
    /// Rust-owned pane-level thread attention read-state tracker. Only thread
    /// timelines update it, and React reads its projection through
    /// `AppState.thread_attention`.
    pub(super) thread_attention: ThreadAttentionTracker,
    /// #1238 diagnostic (temporary): the unopened-thread delivery boundary is
    /// measured once per room actor.
    pub(super) thread_delivery_diagnosed: bool,
    /// Rust-owned navigation projection source. The webview reports viewport
    /// facts; item ordering, unread marker semantics, and counts stay here.
    pub(super) navigation_items: Vec<TimelineItem>,
    pub(super) receipt_endpoints: super::receipt_endpoints::ReceiptEndpointMirror,
    /// Canonical-slot membership plus the normalized bounded sequence last
    /// emitted to the Room UI. SDK indices are translated through this state;
    /// raw navigation indices never reach `ItemsUpdated`.
    pub(super) display_projection: DisplayProjectionState,
    pub(super) media_gallery_items: Vec<TimelineMediaGalleryItem>,
    /// #1969: the pagination state last published with `media_gallery_items`.
    pub(super) media_gallery_published_pagination: koushi_state::MediaGalleryPagination,
    /// #1969: the actor-owned media-browser pagination state machine.
    pub(super) media_gallery_pagination: koushi_state::MediaGalleryPagination,
    /// #1969: the lazily started media-only timeline; dropped with the actor.
    pub(super) media_browser: Option<super::media_browser::MediaBrowser>,
    pub(super) next_media_browser_serial: u64,
    thread_unread_recheck: Option<(u32, executor::Instant)>,
    // The actor is scoped to one room and retired on leave or session reset.
    published_thread_attention: HashMap<String, ThreadRootAttention>,
    pub(super) fully_read_event_id: Option<String>,
    pub(super) server_confirmed_read_event_id: Option<String>,
    pub(super) local_viewed_boundary: Option<LocalViewedBoundary>,
    pub(super) read_state_sync: TimelineReadStateSync,
    pub(super) send_read_receipts: bool,
    pub(super) viewport_observation: TimelineViewportObservation,
    pub(super) last_navigation_snapshot: Option<TimelineNavigationSnapshot>,
    pub(super) ignored_user_ids: std::collections::BTreeSet<String>,
    /// URL preview policy for this timeline.
    pub(super) link_preview_policy: LinkPreviewContext,
    /// In-flight URL preview fetch workers keyed by event_id.
    pub(super) link_preview_fetches: HashMap<String, executor::JoinHandle<()>>,
    /// In-flight reply quote hydration lookups and retry wakes, keyed by the
    /// original event id and fenced by their ledger token. A result whose token
    /// no longer matches is ignored, so an evicted or superseded lookup can
    /// never settle a later entry for the same original.
    pub(super) reply_quote_tasks: HashMap<
        String,
        (
            super::reply_quote_hydration::HydrationToken,
            executor::JoinHandle<()>,
        ),
    >,
    /// Manager-owned bounded hydration state shared by replacement Room
    /// actors. This is not a `Timeline` and cannot paginate.
    pub(super) thread_root_projection_service: Arc<Mutex<ThreadRootProjectionService>>,
    /// #2795: exact Activity/thread preview projections keyed by event identity
    /// and content revision, shared by the actor's consumers and bounded here.
    pub(super) preview_cache: PreviewProjectionCache,
    /// #2795: the eligible rows of a Room timeline in Activity order, and the
    /// window of them the runtime holds. `None` for other timelines.
    pub(super) canonical_activity_index: Option<CanonicalActivityIndex>,
    /// #2795: root/reply/canonical/redaction identity index for targeted
    /// thread-root activity reconciliation, updated from each committed batch.
    pub(super) thread_activity_index: RoomThreadActivityIndex,
    /// #2795: reverse quote-target dependencies for canonical rows, updated from
    /// each committed batch so edits/redactions reach only affected dependents.
    pub(super) quote_dependency_index: super::reply_quote_hydration::QuoteDependencyIndex,
    pub(super) thread_summary_projection: ThreadSummaryProjectionIngress,
    thread_summary_projection_rx: watch::Receiver<BTreeMap<String, ThreadSummaryProjectionWake>>,
    /// #1110: the redaction display preference. It participates in the one
    /// authoritative row-visibility policy, so a change re-emits item diffs.
    pub(super) hide_redacted: bool,
    /// #2041: whether profile and membership notices are shown. It is part of
    /// the same policy and re-emits item diffs the same way.
    pub(super) show_room_and_member_changes: bool,
    /// Manager-owned serial fence for display events and their actor generation.
    pub(super) timeline_actor_generations: Arc<TimelineActorGenerationGate>,
    pub(super) actor_generation: u64,
    pub(super) subscription_generation: Option<u64>,
    pub(super) room_subscription_checkpoint: Option<MatrixRoomSubscriptionCheckpoint>,
    pub(super) deferred_room_subscription_checkpoint: Option<MatrixRoomSubscriptionCheckpoint>,
    pub(super) global_commit_fence: GlobalCommitFence,
    pub(super) missing_committed_response_retry: Option<(u64, u64)>,
    /// Bounded root hydration workers are manager-owned so their completion is
    /// ordered with unsubscribe/shutdown lifecycle commands.
    pub(super) manager_tx: mpsc::Sender<TimelineMessage>,
    /// Stable manager-owned FIFO for send terminal ownership transfer. Unlike
    /// `manager_tx`, admission never awaits actor mailbox capacity.
    pub(super) terminal_ingress: TimelineSendTerminalIngress,
    /// Reply event IDs already handed to the SDK for replied-to details during
    /// this actor lifetime. This avoids retry loops on every viewport tick.
    pub(super) reply_quote_hydration: super::reply_quote_hydration::ReplyQuoteHydration,
    /// Originals whose settled quote changed (an edit or redaction): every
    /// dependent quote must be re-derived, resolved or not, until the next
    /// republish consumes the set.
    pub(super) reply_quote_refresh: HashSet<String>,
    /// A republish was requested while an anchor restore was buffering its
    /// coalesced emission; it runs at the end of the loop once the restore has
    /// flushed.
    pub(super) pagination_task: Option<ActivePaginationTask>,
    /// Pagination requests that arrived while another page was in flight. They
    /// run in arrival order after the active page settles instead of being
    /// dropped without a terminal event.
    pub(super) pending_paginations: VecDeque<(RequestId, PaginationDirection, u16)>,
    /// #2278: consecutive anchored forward ends reported `Idle` because the
    /// projection did not hold the final row; reset once the tail latches.
    pub(super) unconfirmed_forward_ends: u32,
    /// #1676: retained event-focused cache of a `Focused` actor.
    pub(super) focused_cache: Option<matrix_sdk::event_cache::EventFocusedCache>,
    /// #1676: the anchored view's live-tail latch for this actor generation.
    pub(super) focused_live_tail: super::focused_live_tail::FocusedLiveTail,
    pub(super) cache_reset_refill_pending: bool,
    /// #2713: when the loaded history is checked against its limits, and what
    /// is remembered of the rows that were unloaded.
    pub(super) history_cap: super::history_cap::HistoryCap,
    pub(super) next_pagination_serial: u64,
    /// Application data directory for cached preview images.
    pub(super) data_dir: Option<std::path::PathBuf>,
    pub(super) account_work: AccountWorkScheduler,
    /// #2795: automatic fetches wait while another account's tab is shown.
    pub(super) account_visibility: AccountVisibility,
    /// Monotonically increasing counter, incremented at the start of every
    /// `handle_diff_batch` call (restore or not).
    pub(super) diff_batch_seq: u64,
    pub(super) gap_repair: TimelineGapRepairTracker,
    pub(super) gap_projection_correlation: TimelineGapProjectionCorrelation,
    pub(super) pending_gap_projection: Option<PendingTimelineGapProjection>,
    /// Historical projection released by a coalesced restore publication.
    /// The synchronous flush records the exact published batch; the actor loop
    /// performs the existing async scheduler handoff immediately afterwards.
    pub(super) live_tail_projection_correlation: TimelineGapProjectionCorrelation,
    pub(super) pending_live_tail_projection: Option<PendingLiveTailRefreshCompletion>,
    pub(super) live_tail_refresh: Option<(
        u64,
        MatrixLiveTailRefreshCancellation,
        executor::JoinHandle<()>,
    )>,
    /// A replacement waits for the running refresh's non-cancellable cache
    /// commit. Retain only the latest start while it settles.
    pub(super) deferred_live_tail_start: Option<(u64, u64, u16)>,
    pub(super) gap_work_task: Option<executor::JoinHandle<()>>,
    pub(super) gap_relay_settlement_task: Option<executor::JoinHandle<()>>,
    #[cfg(test)]
    pub(super) test_gap_repair_completion_pause: Option<TestGapRepairCompletionPause>,
    #[cfg(test)]
    pub(super) test_gap_repair_admission_pause:
        Option<super::gap_repair::TestGapRepairAdmissionPause>,
    last_gap_repair_evaluation_diagnostic: Option<GapRepairEvaluationDiagnosticSignature>,
    /// Diagnostic-only evidence that this actor received foreground repair demand.
    /// It deliberately does not affect repair admission or actor lifecycle.
    pub(super) foreground_gap_demand_active: bool,
    pub(super) decrypt_retry: DecryptRetryController,
    /// Per-event outbound `RequestRoomKey` network tasks, keyed by event id so
    /// superseding the active retry timer for a distinct event does not abort
    /// the previous event's in-flight outbound key request.
    pub(super) decrypt_retry_network_tasks:
        std::collections::BTreeMap<String, (u64, executor::JoinHandle<()>)>,
    #[cfg(test)]
    pub(super) test_decrypt_retry_network_finished_tx: Option<
        mpsc::UnboundedSender<(
            String,
            u64,
            super::room_key_recovery::DecryptRetryNetworkOutcome,
        )>,
    >,
    pub(super) decrypt_retry_timeout_task: Option<executor::JoinHandle<()>>,
    /// Standard-only room-key recovery operations (issue #478), keyed by the
    /// Megolm session id internally (never exported).
    pub(super) room_key_recovery:
        std::collections::BTreeMap<String, super::recovery_model::RecoveryOperation>,
    /// Per-event room-key request presentation state (issue #460), keyed by
    /// event id (already visible timeline correlation).
    pub(super) key_request_states: std::collections::BTreeMap<String, KeyRequestUiState>,
    /// Issue #460: automatic key-request candidates whose try_send hit a full
    /// mailbox; retried on the next actor loop iteration.
    pub(super) pending_auto_key_requests: Vec<String>,
    /// Closed `m.room_key.withheld` codes per (room, session) observed in this
    /// timeline's room (issue #460).
    pub(super) withheld_codes: std::collections::BTreeMap<(String, String), &'static str>,
    /// #1494: the window's classified senders, observed by the Room actor's
    /// sender-device-advisory task. `None` for thread and focused actors.
    pub(super) sender_device_senders: Option<watch::Sender<Vec<String>>>,
    pub(super) next_session_alias: u64,
    pub(super) recovery_tick_tasks: std::collections::BTreeMap<String, executor::JoinHandle<()>>,
    pub(super) recovery_step_tasks: std::collections::BTreeMap<
        String,
        (
            u32,
            super::recovery_model::RecoveryStage,
            executor::JoinHandle<()>,
        ),
    >,
}

impl Drop for TimelineActor {
    fn drop(&mut self) {
        for task in self.take_abortable_children() {
            task.abort();
        }
        if let Some((_, cancellation, _)) = self.live_tail_refresh.as_ref() {
            // The SDK may already be committing cache changes. Its
            // cancellation handle only interrupts the preceding network phase.
            cancellation.cancel();
        }
    }
}

impl TimelineActor {
    fn take_abortable_children(&mut self) -> Vec<executor::JoinHandle<()>> {
        let mut tasks: Vec<_> = [
            self.relay_task.take(),
            self.relay_restart_task.take(),
            self.pagination_task.take().map(|active| active.task),
            self.gap_work_task.take(),
            self.gap_relay_settlement_task.take(),
            self.decrypt_retry_timeout_task.take(),
            self.media_browser
                .take()
                .map(super::media_browser::MediaBrowser::into_task),
        ]
        .into_iter()
        .flatten()
        .collect();
        tasks.extend(self.link_preview_fetches.drain().map(|(_, task)| task));
        tasks.extend(self.reply_quote_tasks.drain().map(|(_, (_, task))| task));
        tasks.extend(self.display_jobs.drain().map(|(_, task)| task));
        tasks.extend(self.media_download_tasks.drain().map(|(_, task)| task));
        tasks.extend(
            self.reply_quote_thumbnail_tasks
                .drain()
                .map(|(_, (_, task))| task),
        );
        tasks.extend(
            std::mem::take(&mut self.decrypt_retry_network_tasks)
                .into_values()
                .map(|(_, task)| task),
        );
        tasks.extend(std::mem::take(&mut self.recovery_tick_tasks).into_values());
        tasks.extend(
            std::mem::take(&mut self.recovery_step_tasks)
                .into_values()
                .map(|(_, _, task)| task),
        );
        tasks
    }

    async fn settle_children(&mut self) {
        // A live-tail worker reports its result here after leaving the SDK.
        // Closing the receiver lets it finish even if the mailbox is full.
        self.msg_rx.close();
        self.control_rx.close();
        let tasks = self.take_abortable_children();
        for task in &tasks {
            task.abort();
        }
        if let Some((_, cancellation, task)) = self.live_tail_refresh.as_mut() {
            cancellation.cancel();
            let _ = task.await;
            self.live_tail_refresh.take();
        }
        for task in tasks {
            let _ = task.await;
        }
    }
}

fn canonical_pending_event_ids(
    projections: &[PendingSendProjection],
    canonical_items: &[TimelineItem],
) -> Vec<String> {
    projections
        .iter()
        .filter_map(|projection| projection.terminal_event_id.as_deref())
        .filter(|event_id| {
            canonical_items.iter().any(|item| {
                matches!(&item.id, TimelineItemId::Event { event_id: canonical } if canonical == event_id)
            })
        })
        .map(str::to_owned)
        .collect()
}

impl TimelineActor {
    pub(super) fn display_projection_context(&self) -> DisplayProjectionContext {
        // #1846: the projection re-derives every rendered send state from the
        // table as it stands now; nothing about the state is stored in a row.
        let mut context =
            DisplayProjectionContext::for_timeline(&self.key.kind, &self.viewport_observation)
                .with_send_states(&self.send_statuses)
                .with_own_avatar(
                    self.own_user_id.as_ref().map(|user_id| user_id.as_str()),
                    self.own_avatar_mxc_uri.as_deref(),
                );
        if matches!(self.key.kind, TimelineKind::Room { .. }) {
            context.include_append = self.viewport_observation.at_bottom
                && self
                    .display_projection
                    .window_reaches_live_end(self.navigation_items.len());
        }
        context.with_thread_roots(
            self.thread_root_projection_service
                .lock()
                .expect("thread-root projection service lock must not be poisoned")
                .display_data_for_room(self.key.room_id()),
        )
    }

    pub(super) fn reproject_display_items(&mut self) -> Vec<TimelineDiff> {
        let context = self.display_projection_context();
        self.display_projection.reproject(&context)
    }

    pub(super) fn update_send_status(
        &mut self,
        transaction_id: &str,
        send_state: TimelineSendState,
    ) {
        // #1846: recording the state is the whole write. The rows are re-derived
        // from the table, so no publisher has to patch a row (and none can roll
        // a resolved row back by copying an older one).
        self.send_statuses
            .insert(transaction_id.to_owned(), send_state);
        let diffs = self.reproject_display_items();
        if !diffs.is_empty() {
            self.emit_items_updated(diffs);
        }
        // #2181: the bar is room-wide send state, not a row. Publish the new
        // unsent list even when no display row changed (for example, the failed
        // row was evicted from the bounded window).
        self.emit_navigation_if_changed();
    }

    pub(super) async fn refresh_pending_send_projection(
        &mut self,
        actor_generation: u64,
        mut projections: Vec<PendingSendProjection>,
    ) -> bool {
        if actor_generation != self.actor_generation
            || self
                .timeline_actor_generations
                .current_generation(&self.key)
                != Some(self.actor_generation)
        {
            return false;
        }
        let converged_event_ids = canonical_pending_event_ids(&projections, &self.navigation_items);
        if !converged_event_ids.is_empty() {
            let mut coordinator = self
                .send_completion
                .lock()
                .expect("send completion coordinator lock must not be poisoned");
            for event_id in converged_event_ids {
                coordinator.reconcile_remote_event(self.key.room_id(), &event_id);
            }
            projections = coordinator.projections_for_key(&self.key);
        }
        let settled_transaction_ids = self
            .send_completion
            .lock()
            .expect("send completion coordinator lock must not be poisoned")
            .settled_transaction_ids(
                self.key.room_id(),
                &super::outbound_send::canonical_event_ids(&self.navigation_items),
            );
        self.pending_send_projections = projections;
        let mut pending_items = self
            .pending_send_projections
            .iter()
            .map(|projection| projection.item.clone())
            .collect::<Vec<_>>();
        // No batch is being committed here: the canonical items are current.
        self.overlay_reply_quotes_on_pending(&mut pending_items, &HashMap::new());
        let mut suppressed = self
            .pending_send_projections
            .iter()
            .filter(|projection| {
                matches!(
                    projection.phase,
                    super::outbound_send::PendingSendPhase::SentAwaitingRemote
                        | super::outbound_send::PendingSendPhase::HydratedSent
                )
            })
            .filter_map(|projection| projection.sdk_transaction_id.clone())
            .collect::<std::collections::HashSet<_>>();
        suppressed.extend(settled_transaction_ids);
        let diffs = self.display_projection.replace_pending(
            pending_items,
            suppressed,
            &self.display_projection_context(),
        );
        // Manager-owned pending sends can carry quotes whose originals are not
        // in the canonical batch; start their lookups here too.
        self.maybe_hydrate_reply_quotes();
        if !diffs.is_empty() && !self.emit_items_updated(diffs) {
            return false;
        }
        // #2181: a pending send that has no canonical row yet still belongs to
        // the room-wide unsent list the bar acts on.
        self.emit_navigation_if_changed();
        true
    }

    /// #1259: read the SDK thread cache for this room's roots. A forced read
    /// also revisits tracked unread roots outside the current room window.
    ///
    /// Returns the roots whose row was repainted.
    pub(super) async fn refresh_thread_unread_counts(&mut self, force: bool) -> Vec<String> {
        if force {
            self.refresh_thread_unread_counts_scope(ThreadUnreadRefresh::Outstanding)
                .await
        } else {
            self.refresh_thread_unread_counts_scope(ThreadUnreadRefresh::Incremental)
                .await
        }
    }

    pub(super) async fn refresh_thread_unread_counts_for_root(
        &mut self,
        root_event_id: String,
    ) -> Vec<String> {
        self.refresh_thread_unread_counts_scope(ThreadUnreadRefresh::Root(root_event_id))
            .await
    }

    async fn refresh_thread_unread_counts_scope(
        &mut self,
        scope: ThreadUnreadRefresh,
    ) -> Vec<String> {
        if !matches!(self.key.kind, TimelineKind::Room { .. }) {
            return Vec::new();
        }
        let room_id = self.key.room_id().to_owned();
        let own_user_id = self.own_user_id.as_ref().map(|user_id| user_id.as_str());
        let candidates = {
            let service = self
                .thread_root_projection_service
                .lock()
                .expect("thread-root projection service lock must not be poisoned");
            match scope {
                ThreadUnreadRefresh::Incremental => service
                    .roots_needing_unread_refresh_with_sender(&room_id, &self.navigation_items),
                ThreadUnreadRefresh::Outstanding => service
                    .roots_outstanding_unread_refresh_with_sender(
                        &room_id,
                        &self.navigation_items,
                        own_user_id,
                    ),
                ThreadUnreadRefresh::Root(root_event_id) => {
                    let window_item = self
                        .position_tx
                        .borrow()
                        .ranks
                        .get(&root_event_id)
                        .copied()
                        .and_then(|rank| usize::try_from(rank).ok())
                        .and_then(|rank| self.navigation_items.get(rank));
                    service
                        .unread_refresh_candidate_for_root(&room_id, &root_event_id, window_item)
                        .into_iter()
                        .collect()
                }
            }
        };
        let mut refreshed = Vec::new();
        for (root_event_id, signature, latest_sender) in candidates {
            if let Some(attention) = super::thread_projection::sdk_thread_unread_counts(
                &self.session,
                &room_id,
                &root_event_id,
            )
            .await
            {
                refreshed.push((root_event_id, signature, latest_sender, attention));
            }
        }
        if refreshed.is_empty() {
            return Vec::new();
        }
        {
            let mut service = self
                .thread_root_projection_service
                .lock()
                .expect("thread-root projection service lock must not be poisoned");
            for (root_event_id, signature, latest_sender, attention) in refreshed.iter() {
                service.apply_thread_unread_with_sender(
                    &room_id,
                    root_event_id,
                    signature.clone(),
                    *attention,
                    latest_sender.clone(),
                );
            }
        }
        for (root_event_id, _, _, attention) in refreshed {
            if self.published_thread_attention.get(&root_event_id) == Some(&attention) {
                continue;
            }
            // #1259/#1238: the Threads list is state-rendered, so mirror the value
            // there; the reducer also sums it into the room's thread badge fields.
            if !self
                .emit_action_reliable(koushi_state::AppAction::ThreadUnreadObserved {
                    room_id: room_id.clone(),
                    root_event_id: root_event_id.clone(),
                    unread: attention.unread,
                    highlight: attention.highlight,
                })
                .await
            {
                return Vec::new();
            }
            self.published_thread_attention
                .insert(root_event_id, attention);
        }
        let repainted = self.repaint_thread_unread();
        // #1634/#1636: a read that raced the receipt stored 0; arm the bounded
        // recheck unless one is already running (its caller re-arms it itself).
        if self.thread_unread_recheck.is_none() {
            self.schedule_thread_unread_recheck(1);
        }
        repainted
    }

    /// #1259: the SDK learns a threaded read only from the sync echo of its receipt,
    /// which lands after the send success that asked for this refresh. Re-read a bounded
    /// number of times so the dot clears on its own instead of waiting for unrelated room
    /// activity. A new read restarts the actor's single recheck deadline.
    fn schedule_thread_unread_recheck(&mut self, attempt: u32) {
        const MAX_ATTEMPTS: u32 = 10;
        const INTERVAL: std::time::Duration = std::time::Duration::from_millis(1_000);
        self.thread_unread_recheck = (attempt <= MAX_ATTEMPTS
            && (self.has_unread_thread_root() || self.has_stored_root_awaiting_thread_receipt()))
        .then(|| (attempt, executor::Instant::now() + INTERVAL));
    }

    fn has_stored_root_awaiting_thread_receipt(&self) -> bool {
        self.thread_root_projection_service
            .lock()
            .expect("thread-root projection service lock must not be poisoned")
            .has_stored_root_awaiting_thread_receipt(
                self.key.room_id(),
                self.own_user_id.as_ref().map(|user_id| user_id.as_str()),
            )
    }

    /// #1259: whether any tracked thread root still reports unread replies.
    fn has_unread_thread_root(&self) -> bool {
        let room_id = self.key.room_id();
        let service = self
            .thread_root_projection_service
            .lock()
            .expect("thread-root projection service lock must not be poisoned");
        service.has_tracked_unread_root(room_id)
    }

    /// #1259: re-overlay the root items whose dot changed and emit a `Set` for each, so
    /// a read clears the chip without waiting for the next diff batch. Returns those roots.
    fn repaint_thread_unread(&mut self) -> Vec<String> {
        if !matches!(self.key.kind, TimelineKind::Room { .. }) {
            return Vec::new();
        }
        let mut repainted = Vec::new();
        let mut core_diffs = Vec::new();
        for (index, item) in self.navigation_items.iter_mut().enumerate() {
            if item.thread_root.is_some() || item.thread_summary.is_none() {
                continue;
            }
            let before = item
                .thread_summary
                .as_ref()
                .map(|summary| summary.unread_count);
            let overlaid = super::thread_projection::overlay_thread_summary_item(
                &self.thread_root_projection_service,
                &self.key,
                item,
            );
            let after = overlaid
                .thread_summary
                .as_ref()
                .map(|summary| summary.unread_count);
            if before != after {
                *item = overlaid.clone();
                repainted.extend(timeline_item_event_id(item).map(str::to_owned));
                core_diffs.push(koushi_protocol::event::TimelineDiff::Set {
                    index,
                    item: overlaid,
                });
            }
        }
        if !core_diffs.is_empty() {
            let _ = self.emit_non_sdk_item_sets(core_diffs);
        }
        // A visible root can have an actor-projected summary before its SDK
        // item has one. Refresh that overlay from the current unread count.
        let display_diffs = self.reproject_display_items();
        if !display_diffs.is_empty() {
            self.emit_items_updated(display_diffs);
        }
        repainted
    }

    /// #2080: repaint this thread timeline's root row from the room timeline's
    /// reaction groups, so a reaction sent to the root shows the same count in
    /// the thread pane as in the room row without reopening the thread.
    fn repaint_thread_root_reactions(&mut self) {
        if !matches!(self.key.kind, TimelineKind::Thread { .. }) {
            return;
        }
        let Some(reactions) = super::thread_projection::thread_root_reactions(
            &self.thread_root_projection_service,
            &self.key,
        ) else {
            return;
        };
        if let Some(diff) = super::thread_projection::thread_root_reaction_repaint_diff(
            &self.key,
            &mut self.navigation_items,
            reactions,
        ) {
            let _ = self.emit_non_sdk_item_sets(vec![diff]);
        }
    }

    async fn drain_thread_summary_projection_wakes(&mut self) {
        if self
            .timeline_actor_generations
            .current_generation(&self.key)
            != Some(self.actor_generation)
        {
            return;
        }
        let mut woke = false;
        for wake in self
            .thread_summary_projection
            .drain(&mut self.thread_summary_projection_rx)
        {
            woke = true;
            let (root_event_id, activity_revision, summary_revision, cleared) = match wake {
                ThreadSummaryProjectionWake::Updated {
                    root_event_id,
                    activity_revision,
                    summary_revision,
                } => (root_event_id, activity_revision, summary_revision, false),
                ThreadSummaryProjectionWake::Cleared {
                    root_event_id,
                    activity_revision,
                    summary_revision,
                } => (root_event_id, activity_revision, summary_revision, true),
            };
            let service = self
                .thread_root_projection_service
                .lock()
                .expect("thread-root projection service lock must not be poisoned");
            let current = service.has_display_revision(
                self.key.room_id(),
                &root_event_id,
                activity_revision,
                summary_revision,
            );
            drop(service);
            if cleared == current {
                continue;
            }

            let mut canonical_set = None;
            if let Some(aggregate) = self
                .thread_root_projection_service
                .lock()
                .expect("thread-root projection service lock must not be poisoned")
                .aggregate_at_revision(
                    self.key.room_id(),
                    &root_event_id,
                    activity_revision,
                    summary_revision,
                )
                && let Some((index, item)) =
                    self.navigation_items.iter().enumerate().find(|(_, item)| {
                        matches!(
                            &item.id,
                            TimelineItemId::Event { event_id }
                                if event_id == &root_event_id && item.thread_root.is_none()
                        )
                    })
            {
                let next = thread_root_item_with_authoritative_aggregate(item, &aggregate);
                if *item != next {
                    self.navigation_items[index] = next.clone();
                    canonical_set = Some((index, next));
                }
            }

            // A fetched root arrives with an unresolved quote: settle it from
            // what this actor already knows before the row is drawn.
            self.overlay_reply_quotes_on_thread_roots(&HashSet::new());
            let display_diffs = if let Some((index, item)) = canonical_set {
                let context = self.display_projection_context();
                super::display_projection::apply_non_sdk_item_set_diffs_to_display_items(
                    &mut self.display_projection,
                    &[TimelineDiff::Set { index, item }],
                    &context,
                )
            } else {
                self.reproject_display_items()
            };
            if display_diffs.is_empty() {
                continue;
            }
            let batch_id = self.next_batch_id;
            if super::navigation::emit_items_updated_for_generation(
                &self.event_tx,
                &self.timeline_actor_generations,
                &self.key,
                self.actor_generation,
                self.generation,
                batch_id,
                display_diffs,
            )
            .accepted
            {
                self.next_batch_id = TimelineBatchId(batch_id.0 + 1);
                self.emit_navigation_if_changed();
            }
        }
        // A fetched root can display a quote whose original no batch brings.
        self.maybe_hydrate_reply_quotes();
        // #1634: a hydrated off-window root is tracked only now; read its unread.
        if woke {
            Box::pin(self.observe_settled_room_replies(&self.viewport_observation)).await;
            self.refresh_thread_unread_counts(false).await;
        }
    }

    pub(super) async fn publish_thread_summary_window_observations<'a>(
        &self,
        before: impl IntoIterator<Item = &'a TimelineItem>,
        after: impl IntoIterator<Item = &'a TimelineItem>,
    ) -> bool {
        for observation in thread_summary_observations_for_windows(&self.key, before, after) {
            if self
                .manager_tx
                .send(TimelineMessage::ThreadSummaryActivityObserved {
                    key: self.key.clone(),
                    actor_generation: self.actor_generation,
                    observation,
                })
                .await
                .is_err()
            {
                return false;
            }
        }
        true
    }

    fn window_senders(&self) -> Vec<String> {
        super::sender_device_advisories::window_senders(
            &self.navigation_items,
            self.own_user_id.as_ref().map(|user_id| user_id.as_str()),
            &self.ignored_user_ids,
        )
    }

    /// #1494: republish the window's classified senders; the observer task
    /// re-classifies only when the set changed.
    pub(super) fn publish_sender_device_window(&self) {
        let Some(senders_tx) = &self.sender_device_senders else {
            return;
        };
        let senders = self.window_senders();
        senders_tx.send_if_modified(|current| {
            if *current == senders {
                return false;
            }
            *current = senders;
            true
        });
    }

    /// Send the runtime the whole published window. A replay may reach a runtime
    /// that no longer holds this room's rows.
    async fn publish_current_canonical_activity(&self) {
        let Some(activity_permit) =
            reserve_canonical_activity_action(&self.action_tx, &self.key).await
        else {
            return;
        };
        let Some(commit_lease) = self
            .timeline_actor_generations
            .try_acquire(&self.key, self.actor_generation)
        else {
            drop(activity_permit);
            return;
        };
        if let Some(index) = &self.canonical_activity_index {
            activity_permit.send(vec![index.window_action()]);
        }
        drop(commit_lease);
    }

    /// Spawn an actor whose handle has no selection claim (tests only): such an
    /// actor is never withdrawn, so it always returns a handle.
    #[cfg(test)]
    #[expect(
        clippy::too_many_arguments,
        reason = "actor wiring: independent owned handles moved into one task"
    )]
    pub(super) async fn spawn_unclaimed(
        key: TimelineKey,
        timeline: Arc<Timeline>,
        session: Arc<MatrixClientSession>,
        subscribe_request_id: RequestId,
        send_read_receipts: bool,
        action_tx: mpsc::Sender<Vec<AppAction>>,
        event_tx: broadcast::Sender<CoreEvent>,
        search_index_tx: Option<mpsc::Sender<crate::search::SearchIndexMessage>>,
        ignored_user_ids: std::collections::BTreeSet<String>,
        data_dir: Option<std::path::PathBuf>,
        link_preview_policy: LinkPreviewContext,
        account_work: AccountWorkScheduler,
        thread_root_projection_service: Arc<Mutex<ThreadRootProjectionService>>,
        hide_redacted: bool,
        show_room_and_member_changes: bool,
        timeline_actor_generations: Arc<TimelineActorGenerationGate>,
        actor_generation: u64,
        subscription_generation: Option<u64>,
        send_completion: SharedSendCompletionCoordinator,
        terminal_ingress: TimelineSendTerminalIngress,
        manager_tx: mpsc::Sender<TimelineMessage>,
        own_avatar_mxc_uri: Option<String>,
        cold_room_read_boundary: super::cold_room::ColdRoomReadBoundary,
    ) -> TimelineActorHandle {
        Self::spawn(
            key,
            timeline,
            session,
            subscribe_request_id,
            send_read_receipts,
            action_tx,
            event_tx,
            search_index_tx,
            ignored_user_ids,
            data_dir,
            link_preview_policy,
            account_work,
            thread_root_projection_service,
            hide_redacted,
            show_room_and_member_changes,
            timeline_actor_generations,
            actor_generation,
            subscription_generation,
            send_completion,
            terminal_ingress,
            manager_tx,
            own_avatar_mxc_uri,
            cold_room_read_boundary,
        )
        .await
        .expect("an actor whose handle holds no selection claim is never withdrawn")
    }

    /// Spawn the actor, emit InitialItems, and return the handle.
    ///
    /// Returns `None` when `account_work` is bound to a room-selection claim
    /// that went stale during the empty-room hydration (#2328): the superseded
    /// selection installs no actor and starts no subscription.
    #[expect(
        clippy::too_many_arguments,
        reason = "actor wiring: independent owned handles moved into one task"
    )]
    pub(super) async fn spawn(
        key: TimelineKey,
        timeline: Arc<Timeline>,
        session: Arc<MatrixClientSession>,
        subscribe_request_id: RequestId,
        send_read_receipts: bool,
        action_tx: mpsc::Sender<Vec<AppAction>>,
        event_tx: broadcast::Sender<CoreEvent>,
        search_index_tx: Option<mpsc::Sender<crate::search::SearchIndexMessage>>,
        ignored_user_ids: std::collections::BTreeSet<String>,
        data_dir: Option<std::path::PathBuf>,
        link_preview_policy: LinkPreviewContext,
        account_work: AccountWorkScheduler,
        thread_root_projection_service: Arc<Mutex<ThreadRootProjectionService>>,
        hide_redacted: bool,
        show_room_and_member_changes: bool,
        timeline_actor_generations: Arc<TimelineActorGenerationGate>,
        actor_generation: u64,
        subscription_generation: Option<u64>,
        send_completion: SharedSendCompletionCoordinator,
        terminal_ingress: TimelineSendTerminalIngress,
        manager_tx: mpsc::Sender<TimelineMessage>,
        own_avatar_mxc_uri: Option<String>,
        cold_room_read_boundary: super::cold_room::ColdRoomReadBoundary,
    ) -> Option<TimelineActorHandle> {
        struct AbortTasksOnDrop(Vec<executor::JoinHandle<()>>);
        impl AbortTasksOnDrop {
            fn push(&mut self, task: executor::JoinHandle<()>) {
                self.0.push(task);
            }
            fn into_vec(mut self) -> Vec<executor::JoinHandle<()>> {
                std::mem::take(&mut self.0)
            }
        }
        impl Drop for AbortTasksOnDrop {
            fn drop(&mut self) {
                for task in &self.0 {
                    task.abort();
                }
            }
        }
        let mut auxiliary_tasks = AbortTasksOnDrop(Vec::new());

        // Subscribe the event cache BEFORE the timeline load so the initial
        // load's provenance (store=cache vs network) is observed. The helper
        // decides whether to mirror the observation to stderr.
        {
            let client = session.client();
            if let Ok(parsed_room_id) = matrix_sdk::ruma::RoomId::parse(key.room_id())
                && let Some(observer_room) = client.get_room(&parsed_room_id)
                && let Some(event_cache) = client.event_cache()
                && let Ok((cache, drop_guards)) = event_cache.room(&parsed_room_id).await
                && let Ok((initial, mut updates)) = cache.subscribe().await
            {
                if !initial.is_empty() {
                    // Cache already had events at restore: warm initial state.
                    startup_trace::trace_origin("cache");
                }
                trace_event_cache_items("cache_initial", &key, &initial);
                super::diagnostics::trace_room_receipt_cache(&key, &observer_room, &initial);
                let trace_key = key.clone();
                auxiliary_tasks.push(executor::spawn(async move {
                    let _event_cache_drop_guards = drop_guards;
                    use matrix_sdk::event_cache::RoomEventCacheUpdate;
                    loop {
                        match updates.recv().await {
                            Ok(RoomEventCacheUpdate::UpdateTimelineEvents(diffs)) => {
                                startup_trace::trace_origin(event_cache_origin_trace_token(
                                    &diffs.origin,
                                ));
                                trace_event_cache_diffs(
                                    "cache_update",
                                    &trace_key,
                                    &diffs.origin,
                                    &diffs.diffs,
                                );
                            }
                            Ok(_) => {}
                            // Broadcast lagged or channel closed — stop the observer.
                            Err(_) => break,
                        }
                    }
                }));
            }
        }

        // Subscribe to the SDK timeline to get initial items + diff stream.
        let subscribe_started = Some(startup_trace::now());
        let (mut initial_sdk_items, mut diff_stream) =
            subscribe_timeline_with_history(&session, timeline.clone()).await;
        startup_trace::trace_phase_items(
            StartupPhase::TimelineSubscribe,
            subscribe_started,
            initial_sdk_items.len(),
        );
        let own_user_id = session.client().user_id().map(|user_id| user_id.to_owned());
        // #1110: decide the initial-hydration need from the *projected* rows. A
        // snapshot whose items are all suppressed technical state events is
        // empty for the reader even though the SDK item count is not.
        let mut projected_initial_items = project_initial_items(
            &key,
            &initial_sdk_items,
            own_user_id.as_deref(),
            hide_redacted,
            &ignored_user_ids,
            show_room_and_member_changes,
        );
        if should_hydrate_empty_initial_room_timeline(&key.kind, &projected_initial_items) {
            // #1125: the window can be entirely hidden technical state events, so
            // one guarded pass does not always reach a displayed row. Keep taking
            // passes while the projection is still empty; the round cap is the
            // bound, because a page can also reach the timeline after its
            // pagination call returns, so a "the edges did not move" check could
            // stop one pass too early.
            let mut hydrate_rounds = 0_u8;
            // #2323 / #2328: keep the selected room's demand registered while
            // this handle still owns the foreground initial-history claim, and
            // release it immediately if the user switches rooms or accounts
            // between rounds, on the first displayable row, history start, the
            // round cap, an error, or teardown of this future.
            let mut foreground_demand = (account_work.initial_room_history_kind()
                == AccountWorkKind::InitialRoomHistory)
                .then(|| account_work.hold_foreground_demand());
            // #2328: if a gap repair for this same room is already in flight,
            // wait for it to settle and re-evaluate projected rows before
            // issuing a redundant backward `/messages` fetch.
            let mut selection_withdrawn = false;
            match account_work
                .wait_for_active_room_repair(key.room_id())
                .await
            {
                RoomRepairWaitOutcome::NoActiveRepair => {}
                RoomRepairWaitOutcome::Withdrawn => {
                    selection_withdrawn = true;
                }
                RoomRepairWaitOutcome::Settled => {
                    // The repair ran on another actor's timeline; its permit
                    // drops only after the repaired rows are committed to the
                    // shared event cache, so the resubscription below reads
                    // them.
                    if account_work.is_selected_room_claim_current() {
                        let resubscribe_started = Some(startup_trace::now());
                        let (hydrated_items, hydrated_stream) =
                            subscribe_timeline_with_history(&session, timeline.clone()).await;
                        startup_trace::trace_phase_items(
                            StartupPhase::TimelineSubscribe,
                            resubscribe_started,
                            hydrated_items.len(),
                        );
                        initial_sdk_items = hydrated_items;
                        diff_stream = hydrated_stream;
                        projected_initial_items = project_initial_items(
                            &key,
                            &initial_sdk_items,
                            own_user_id.as_deref(),
                            hide_redacted,
                            &ignored_user_ids,
                            show_room_and_member_changes,
                        );
                    } else {
                        selection_withdrawn = true;
                    }
                }
            }
            while !selection_withdrawn
                && should_hydrate_empty_initial_room_timeline(&key.kind, &projected_initial_items)
                && hydrate_rounds < INITIAL_EMPTY_ROOM_HYDRATION_MAX_ROUNDS
            {
                if !account_work.is_selected_room_claim_current() {
                    selection_withdrawn = true;
                    break;
                }
                hydrate_rounds += 1;
                let gate_started = Some(std::time::Instant::now());
                // #2323 / #2328: the committed selection of the shown account
                // admits through the foreground slot, rechecked per round
                // against both the shown account and this room's selection
                // generation.
                let hydrate_work_kind = account_work.initial_room_history_kind();
                if hydrate_work_kind == AccountWorkKind::InitialRoomHistory {
                    if foreground_demand.is_none() {
                        foreground_demand = Some(account_work.hold_foreground_demand());
                    }
                } else {
                    foreground_demand = None;
                }
                let hydrate_result = {
                    let Some(_permit) = account_work
                        .acquire_if_claim_current(hydrate_work_kind)
                        .await
                    else {
                        selection_withdrawn = true;
                        break;
                    };
                    let gate_wait = gate_started.map(|started| started.elapsed());
                    trace_timeline_paginate(
                        "initial_hydrate_gate_acquired",
                        subscribe_request_id,
                        &key,
                        PaginationDirection::Backward,
                        INITIAL_EMPTY_ROOM_BACKFILL_EVENT_COUNT,
                        None,
                        gate_wait.map(|duration| duration.as_millis()),
                        None,
                    );
                    let paginate_started = Some(startup_trace::now());
                    let trace_started = Some(std::time::Instant::now());
                    let read_started = std::time::Instant::now();
                    let read_before = koushi_sdk::persisted_read_sample(&session).await;
                    let outcome = timeline
                        .paginate_backwards(INITIAL_EMPTY_ROOM_BACKFILL_EVENT_COUNT)
                        .await;
                    let read_after = koushi_sdk::persisted_read_sample(&session).await;
                    koushi_sdk::record_persisted_read_delta(
                        koushi_diagnostics::HistoryOrigin::Hydration,
                        read_before,
                        read_after,
                        read_started.elapsed(),
                        0,
                    );
                    let outcome_token = match &outcome {
                        Ok(true) => "end_reached",
                        Ok(false) => "idle",
                        Err(_) => "failed",
                    };
                    trace_timeline_paginate(
                        "initial_hydrate_sdk_finish",
                        subscribe_request_id,
                        &key,
                        PaginationDirection::Backward,
                        INITIAL_EMPTY_ROOM_BACKFILL_EVENT_COUNT,
                        trace_started.map(|started| started.elapsed().as_millis()),
                        gate_wait.map(|duration| duration.as_millis()),
                        Some(outcome_token),
                    );
                    startup_trace::trace_paginate(
                        paginate_started,
                        gate_wait,
                        matches!(outcome, Ok(true)),
                    );
                    outcome
                };
                let reached_start = matches!(&hydrate_result, Ok(true));
                if !account_work.is_selected_room_claim_current() {
                    selection_withdrawn = true;
                    break;
                }
                if hydrate_result.is_err() {
                    break;
                }
                let resubscribe_started = Some(startup_trace::now());
                let (hydrated_items, hydrated_stream) =
                    subscribe_timeline_with_history(&session, timeline.clone()).await;
                startup_trace::trace_phase_items(
                    StartupPhase::TimelineSubscribe,
                    resubscribe_started,
                    hydrated_items.len(),
                );
                initial_sdk_items = hydrated_items;
                diff_stream = hydrated_stream;
                projected_initial_items = project_initial_items(
                    &key,
                    &initial_sdk_items,
                    own_user_id.as_deref(),
                    hide_redacted,
                    &ignored_user_ids,
                    show_room_and_member_changes,
                );
                if reached_start {
                    break;
                }
            }
            drop(foreground_demand);
            // #2328: a superseded selection must not install an actor or start
            // a subscription. Returning here drops this build's timeline
            // subscription and aborts its auxiliary tasks; the manager rolls
            // the activation back as a superseded spawn.
            if selection_withdrawn {
                return None;
            }
        }
        // #2080: the thread pane's root row reads the room timeline's reaction
        // groups, so opening the thread cannot show a second count for the same
        // event id.
        super::thread_projection::overlay_thread_root_reactions_items(
            &thread_root_projection_service,
            &key,
            &mut projected_initial_items,
        );
        let mut initial_read_receipt_changes = if own_user_id.is_some() {
            Some(timeline.subscribe_own_user_read_receipts_changed().await)
        } else {
            None
        };
        let initial_read_receipt_event_id = match own_user_id.as_deref() {
            Some(own_user_id) => timeline
                .latest_user_read_receipt_timeline_event_id(own_user_id)
                .await
                .map(|event_id| event_id.to_string()),
            None => None,
        };
        let room_id = key.room_id().to_owned();
        // #1851: subscribe to the room's send queue before the first projection.
        // The echoes it replays are the only record the actor has of a request the
        // SDK snapshot no longer reports, so seeding the authority afterwards would
        // leave the initial rows rendered from whatever each row carries.
        let startup_pending_projections = send_completion
            .lock()
            .expect("send completion coordinator lock must not be poisoned")
            .projections_for_key(&key);
        let mut send_statuses = HashMap::new();
        let mut send_handles = HashMap::new();
        let mut send_queue_updates = None;
        if let Ok(room_id) = matrix_sdk::ruma::RoomId::parse(&room_id)
            && let Some(room) = session.client().get_room(&room_id)
            && let Ok((local_echoes, update_rx)) = room.send_queue().subscribe().await
        {
            for echo in &local_echoes {
                remember_local_echo(&mut send_statuses, &mut send_handles, echo);
            }
            send_queue_updates = Some(update_rx);
        }
        // #1851: the echoes cannot express a recoverable failure either, so a
        // stopped queue would render as sending again in a replacement actor. The
        // manager still owns the failed request; its phase is that evidence.
        {
            carry_resolved_send_failures(
                &mut send_statuses,
                super::outbound_send::resolved_send_failures(&startup_pending_projections),
            );
        }

        let mut media_sources = HashMap::new();
        let mut initial_reply_quote_sources = HashMap::new();
        let mut initial_reply_quote_descriptors = HashMap::new();
        for item in &initial_sdk_items {
            cache_sdk_item_media_source(&mut media_sources, item);
            super::media::apply_sdk_reply_quote_media_diff(
                &mut initial_reply_quote_sources,
                &mut initial_reply_quote_descriptors,
                &eyeball_im::VectorDiff::PushBack {
                    value: Arc::clone(item),
                },
            );
        }

        let mut initial_items = projected_initial_items;
        for item in &mut initial_items {
            apply_link_previews_to_item(&mut *item, &room_id, &link_preview_policy, &session).await;
        }
        trace_timeline_items("initial", &key, &initial_items);
        let navigation_items = initial_items.clone();
        for item in &navigation_items {
            super::thread_projection::seed_thread_summary_item(
                &thread_root_projection_service,
                &key,
                item,
            );
        }
        let mut display_projection = DisplayProjectionState::from_canonical_window(
            &navigation_items,
            0..if matches!(key.kind, TimelineKind::Room { .. }) {
                0
            } else {
                navigation_items.len()
            },
        );
        let initial_display_context = DisplayProjectionContext::for_timeline(
            &key.kind,
            &TimelineViewportObservation::default(),
        )
        .with_send_states(&send_statuses)
        .with_own_avatar(
            own_user_id.as_ref().map(|user_id| user_id.as_str()),
            own_avatar_mxc_uri.as_deref(),
        )
        .with_thread_roots(
            thread_root_projection_service
                .lock()
                .expect("thread-root projection service lock must not be poisoned")
                .display_data_for_room(key.room_id()),
        );
        let (pending_send_projections, settled_transaction_ids) = {
            let coordinator = send_completion
                .lock()
                .expect("send completion coordinator lock must not be poisoned");
            (
                startup_pending_projections,
                coordinator.settled_transaction_ids(
                    key.room_id(),
                    &super::outbound_send::canonical_event_ids(&initial_items),
                ),
            )
        };
        let pending_items = pending_send_projections
            .iter()
            .map(|projection| projection.item.clone())
            .collect();
        let mut suppressed = pending_send_projections
            .iter()
            .filter(|projection| {
                matches!(
                    projection.phase,
                    super::outbound_send::PendingSendPhase::SentAwaitingRemote
                        | super::outbound_send::PendingSendPhase::HydratedSent
                )
            })
            .filter_map(|projection| projection.sdk_transaction_id.clone())
            .collect::<std::collections::HashSet<_>>();
        suppressed.extend(settled_transaction_ids);
        if matches!(key.kind, TimelineKind::Room { .. }) {
            display_projection.return_to_live_window(&navigation_items, &initial_display_context);
        }
        display_projection.replace_pending(pending_items, suppressed, &initial_display_context);
        let initial_media_gallery_items =
            media_gallery_items_from_timeline_items(&key, &initial_items);
        let initial_receipt_scope = receipt_scope_for_timeline_kind(&key.kind);
        let initial_window_event_ids =
            live_event_window_ids_from_sdk_items(initial_sdk_items.iter());
        let receipt_endpoints =
            super::receipt_endpoints::ReceiptEndpointMirror::new(initial_sdk_items.iter());

        let (actor_tx, actor_rx) = mpsc::channel(256);
        let (actor_control_tx, actor_control_rx) =
            mpsc::channel(TIMELINE_ACTOR_CONTROL_QUEUE_CAPACITY);
        let (thread_summary_projection, thread_summary_projection_rx) =
            ThreadSummaryProjectionIngress::channel();
        let (actor_cleanup_tx, actor_cleanup_rx) = TimelineActorCleanupIngress::channel();
        let (relay_control_tx, relay_control_rx) = mpsc::channel(1);
        let (relay_data_tx, relay_data_rx) = mpsc::channel(256);
        if let Some(mut receipt_changes) = initial_read_receipt_changes.take() {
            use futures_util::StreamExt;
            let receipt_tx = actor_tx.clone();
            auxiliary_tasks.push(executor::spawn(async move {
                while receipt_changes.next().await.is_some() {
                    if receipt_tx
                        .send(TimelineActorMessage::OwnReadReceiptChanged)
                        .await
                        .is_err()
                    {
                        break;
                    }
                }
            }));
        }

        // Room-key withheld observer (issue #460): capture standard
        // m.room_key.withheld codes for this room into closed presentation
        // tokens, so the UI can show localized refusal copy.
        {
            let withheld_tx = actor_tx.clone();
            let withheld_room = key.room_id().to_owned();
            let withheld_session = session.clone();
            auxiliary_tasks.push(executor::spawn(async move {
                // Establish the broadcast subscription BEFORE reading the
                // stored snapshot: the underlying channel does not replay, so
                // an observation between the snapshot and the subscription
                // would otherwise be lost from both sources. The wrapper
                // subscribes eagerly; no timeout is needed (the task is
                // detached and never awaited by actor construction).
                let mut stream =
                    Box::pin(koushi_sdk::room_key_withheld_stream(&withheld_session).await);
                // Seed from stored withheld state (duplicates are idempotent
                // in the observer handler).
                for (session_id, code) in
                    koushi_sdk::room_key_withheld_codes(&withheld_session, &withheld_room).await
                {
                    let _ = withheld_tx
                        .send(TimelineActorMessage::RoomKeyWithheldObserved {
                            room_id: withheld_room.clone(),
                            session_id,
                            code: code.token(),
                        })
                        .await;
                }
                while let Some(batch) = stream.next().await {
                    for (room_id, session_id, code) in batch {
                        if room_id != withheld_room {
                            continue;
                        }
                        if withheld_tx
                            .send(TimelineActorMessage::RoomKeyWithheldObserved {
                                room_id,
                                session_id,
                                code: code.token(),
                            })
                            .await
                            .is_err()
                        {
                            break;
                        }
                    }
                }
            }));
        }

        // Late-decryption reports observer (#476): when the event-cache
        // redecryptor reports lag or backup availability, drive the bounded
        // local retry for this timeline's visible UTD sessions.
        {
            use futures_util::StreamExt;
            let late_decryption_tx = actor_tx.clone();
            let late_decryption_reports = koushi_sdk::late_decryption_report_stream(&session);
            auxiliary_tasks.push(executor::spawn(async move {
                use matrix_sdk::event_cache::RedecryptorReport;
                let mut reports = late_decryption_reports;
                let mut last_sent = std::time::Instant::now()
                    - crate::room_key_receive::LATE_DECRYPTION_RETRY_COALESCE_WINDOW;
                while let Some(report) = reports.next().await {
                    let Ok(report) = report else { continue };
                    let trigger = match &report {
                        RedecryptorReport::Lagging => {
                            crate::room_key_receive::RECEIVE_SUMMARY_TRIGGER_STREAM_LAGGED
                        }
                        RedecryptorReport::BackupAvailable => {
                            crate::room_key_receive::RECEIVE_SUMMARY_TRIGGER_BACKUP_AVAILABLE
                        }
                        RedecryptorReport::ResolvedUtds { .. } => continue,
                    };
                    if last_sent.elapsed()
                        < crate::room_key_receive::LATE_DECRYPTION_RETRY_COALESCE_WINDOW
                    {
                        continue;
                    }
                    last_sent = std::time::Instant::now();
                    if late_decryption_tx
                        .send(TimelineActorMessage::RequestLateDecryption {
                            request_id: None,
                            trigger,
                        })
                        .await
                        .is_err()
                    {
                        break;
                    }
                }
            }));
        }

        // Emit InitialItems (generation 0) from the actor-owned display
        // projection. Navigation items remain canonical and are used for the
        // Activity mirror below.
        let generation = TimelineGeneration(0);
        let initial_display_items = display_projection.display_items().to_vec();
        let initial_pending_traces = super::outbound_send::initial_pending_publication_traces(
            &pending_send_projections,
            &initial_display_items,
        );
        let initial_emitted = emit_initial_items_for_generation(
            &event_tx,
            &timeline_actor_generations,
            &key,
            actor_generation,
            InitialItemsRequestIdentity::fresh(subscribe_request_id),
            generation,
            initial_display_items,
            Vec::new(),
        );
        if initial_emitted.published {
            super::outbound_send::record_pending_publication(initial_pending_traces);
        }
        let initial_emitted = initial_emitted.accepted;
        record_subscribe_stage(
            if initial_emitted {
                "initial_emitted"
            } else {
                "initial_rejected_stale_generation"
            },
            Some(initial_items.len()),
        );
        let mut preview_cache = PreviewProjectionCache::default();
        let canonical_activity_index =
            CanonicalActivityIndex::from_items(&key, &navigation_items, &mut preview_cache);
        let thread_activity_index = RoomThreadActivityIndex::from_items(&navigation_items);
        let mut history_undecryptable_evidence = HistoryUndecryptableEvidence::default();
        history_undecryptable_evidence.rebuild_from_items(initial_sdk_items.iter());
        let quote_dependency_index =
            super::reply_quote_hydration::QuoteDependencyIndex::from_items(&navigation_items);
        if initial_emitted
            && let Some(activity_permit) = reserve_canonical_activity_action(&action_tx, &key).await
            && let Some(index) = &canonical_activity_index
        {
            activity_permit.send(vec![index.window_action()]);
        }
        if initial_emitted
            && let Some(action) = thread_activity_observed_action(&key, &navigation_items)
        {
            let _ = action_tx.send(vec![action]).await;
        }
        if let Some(action) = media_gallery_updated_action(
            &key,
            initial_media_gallery_items.clone(),
            koushi_state::MediaGalleryPagination::Idle,
        ) {
            let _ = action_tx.send(vec![action]).await;
        }

        // Spawn the diff relay task: converts SDK VectorDiff stream into actor messages.
        let initial_items: Vec<_> = initial_sdk_items.iter().cloned().collect();
        let relay_task = Some(executor::spawn(run_diff_relay(
            relay_data_tx,
            relay_control_tx.clone(),
            generation,
            actor_generation,
            diff_stream,
            initial_items,
        )));
        if should_fetch_members(&key.kind) {
            let timeline = Arc::clone(&timeline);
            auxiliary_tasks.push(executor::spawn(async move {
                timeline.fetch_members().await;
            }));
        }

        // Spawn the send queue monitor task: forwards RoomSendQueueUpdate to actor.
        let room_id_str = match &key.kind {
            TimelineKind::Room { room_id }
            | TimelineKind::Thread { room_id, .. }
            | TimelineKind::Focused { room_id, .. } => room_id.clone(),
        };
        let mut initial_fully_read_event_id = None;
        if let Ok(room_id) = matrix_sdk::ruma::RoomId::parse(&room_id_str)
            && let Some(room) = session.client().get_room(&room_id)
        {
            let sq_tx = actor_tx.clone();
            if let Some(update_rx) = send_queue_updates.take() {
                auxiliary_tasks.push(executor::spawn(run_send_queue_monitor(sq_tx, update_rx)));
            }

            let (typing_guard, typing_rx) = room.subscribe_to_typing_notifications();
            let typing_tx = actor_tx.clone();
            auxiliary_tasks.push(executor::spawn(run_typing_notifications(
                typing_tx,
                typing_guard,
                typing_rx,
            )));

            let room_id = room_id_str.clone();
            // The actor's initial receipt observation reconciles its own scope
            // over its own initial window. It must run even when the initial
            // snapshot has no receipt entries, so a retired actor's summaries
            // inside that window are removed instead of merged over.
            if initial_emitted && !initial_window_event_ids.is_empty() {
                let summaries = compact_receipt_summaries_by_row(
                    &display_projection,
                    &receipt_endpoints,
                    receipt_endpoints.endpoint_event_ids_with_readers(),
                    own_user_id.as_deref(),
                    &ignored_user_ids,
                );
                let _ = emit_compact_receipt_summary_actions(
                    session.as_ref(),
                    &action_tx,
                    &timeline_actor_generations,
                    &key,
                    actor_generation,
                    &room_id,
                    &ignored_user_ids,
                    summaries,
                    ReceiptObservationTarget::Live {
                        scope: initial_receipt_scope,
                        scoped_event_ids: initial_window_event_ids,
                    },
                )
                .await;
            }
            let _ = action_tx
                .send(vec![AppAction::FullyReadMarkerUpdated {
                    room_id,
                    event_id: {
                        let observed = super::room_fully_read_event_id(&room).await;
                        initial_fully_read_event_id = super::cold_room::resume_read_marker(
                            &navigation_items,
                            cold_room_read_boundary.confirmed,
                            observed,
                        );
                        initial_fully_read_event_id.clone()
                    },
                }])
                .await;
        }

        let initial_server_confirmed_read_event_id = match &key.kind {
            TimelineKind::Thread { .. } => initial_read_receipt_event_id.clone(),
            TimelineKind::Room { .. } | TimelineKind::Focused { .. } => {
                initial_fully_read_event_id.clone()
            }
        };
        let thread_attention = ThreadAttentionTracker::hydrate(
            &key,
            &navigation_items,
            own_user_id.as_ref().map(|user_id| user_id.as_str()),
            initial_read_receipt_event_id,
        );
        if thread_attention.counts != ThreadAttentionCounters::default()
            && let Some(action) = thread_attention_action(thread_attention.counts, &key)
        {
            let _ = action_tx.send(vec![action]).await;
        }
        let mut gap_repair = TimelineGapRepairTracker::default();
        if matches!(key.kind, TimelineKind::Room { .. }) {
            gap_repair.observe_live_edge_target(rendered_live_edge_target(&navigation_items));
        }
        let sent_event_txns = super::mutation::SentEventTransactions::default();
        let enqueue_context =
            TimelineSendEnqueueContext::Matrix(Box::new(MatrixTimelineSendEnqueueContext {
                key: key.clone(),
                room: timeline.room().clone(),
                timeline: Some(Arc::clone(&timeline)),
                actor_generation: Some(actor_generation),
                session: Arc::clone(&session),
                cleanup: Some(actor_cleanup_tx),
                diagnostic_trace: None,
                sent_event_txns: sent_event_txns.clone(),
                poll_selections: Default::default(),
            }));
        let (position_tx, position_rx) = watch::channel(Arc::new(
            TimelinePositionIndex::from_items(actor_generation, generation, &navigation_items),
        ));
        let local_viewed_boundary = cold_room_read_boundary.viewed.map(|event_id| {
            let position = position_tx.borrow().evidence(&event_id);
            LocalViewedBoundary { event_id, position }
        });
        let mut reply_quote_hydration =
            super::reply_quote_hydration::ReplyQuoteHydration::default();
        reply_quote_hydration.set_room_id(key.room_id());
        // #1769: an initially ready quote can point at an off-window original,
        // so seed the same quote/source learning the batch path uses.
        let mut initial_reply_quote_refreshes =
            super::reply_quote_hydration::ReplyQuoteRefreshes::default();
        super::reply_quote_hydration::learn_projected_originals(
            &mut reply_quote_hydration,
            navigation_items.iter(),
            &mut initial_reply_quote_refreshes,
            &initial_reply_quote_sources,
            &media_sources,
            &initial_reply_quote_descriptors,
        );
        if let TimelineKind::Thread { root_event_id, .. } = &key.kind {
            // A Thread actor's root is never evicted: replies to it must always
            // resolve even after the ledger fills up.
            reply_quote_hydration.retain(root_event_id);
        }
        let mut actor = TimelineActor {
            cold_room_fence: None,
            history_recovery: None,
            history_undecryptable_evidence,
            key: key.clone(),
            timeline,
            session,
            action_tx,
            event_tx,
            msg_tx: actor_tx.clone(),
            msg_rx: actor_rx,
            control_rx: actor_control_rx,
            cleanup_rx: actor_cleanup_rx,
            last_end_gap_demand_cleanup_serial: 0,
            last_cancel_network_cleanup_serial: 0,
            last_cancel_pagination_cleanup_serial: 0,
            last_cancel_link_previews_cleanup_serial: 0,
            position_tx,
            relay_control_tx,
            relay_control_rx,
            relay_data_rx: Some(relay_data_rx),
            relay_task,
            relay_restart_backoff: RelayRestartBackoff::new(
                RELAY_RESTART_BASE_DELAY,
                RELAY_RESTART_MAX_DELAY,
            ),
            relay_restart_task: None,
            generation,
            projection_request_id: subscribe_request_id,
            initial_projection_committed: initial_emitted,
            next_batch_id: TimelineBatchId(0),
            send_completion: Arc::clone(&send_completion),
            send_statuses,
            send_handles,
            pending_send_projections,
            own_user_id,
            own_avatar_mxc_uri,
            sent_event_txns,
            media_sources,
            media_downloads_in_progress: HashSet::new(),
            display_jobs: HashMap::new(),
            media_download_tasks: HashMap::new(),
            reply_quote_thumbnail_tasks: HashMap::new(),
            next_reply_quote_thumbnail_task: 0,
            reply_quote_display_jobs: HashMap::new(),
            reply_quote_interim_consumers: HashSet::new(),
            reply_quote_release_marks: Default::default(),
            reply_quote_media_pins: Default::default(),
            search_index_tx,
            thread_attention,
            thread_delivery_diagnosed: false,
            navigation_items,
            receipt_endpoints,
            display_projection,
            media_gallery_items: initial_media_gallery_items,
            media_gallery_published_pagination: koushi_state::MediaGalleryPagination::Idle,
            media_gallery_pagination: koushi_state::MediaGalleryPagination::Idle,
            media_browser: None,
            next_media_browser_serial: 0,
            thread_unread_recheck: None,
            published_thread_attention: HashMap::new(),
            fully_read_event_id: initial_fully_read_event_id,
            server_confirmed_read_event_id: initial_server_confirmed_read_event_id,
            local_viewed_boundary,
            read_state_sync: TimelineReadStateSync::Synced,
            send_read_receipts,
            viewport_observation: TimelineViewportObservation::default(),
            last_navigation_snapshot: None,
            ignored_user_ids,
            link_preview_policy,
            link_preview_fetches: HashMap::new(),
            reply_quote_tasks: HashMap::new(),
            thread_root_projection_service,
            preview_cache,
            canonical_activity_index,
            thread_activity_index,
            quote_dependency_index,
            thread_summary_projection: thread_summary_projection.clone(),
            thread_summary_projection_rx,
            hide_redacted,
            show_room_and_member_changes,
            timeline_actor_generations,
            actor_generation,
            subscription_generation,
            room_subscription_checkpoint: None,
            deferred_room_subscription_checkpoint: None,
            global_commit_fence: GlobalCommitFence::default(),
            missing_committed_response_retry: None,
            manager_tx,
            terminal_ingress,
            reply_quote_hydration,
            reply_quote_refresh: HashSet::new(),
            pagination_task: None,
            pending_paginations: VecDeque::new(),
            unconfirmed_forward_ends: 0,
            focused_cache: None,
            focused_live_tail: super::focused_live_tail::FocusedLiveTail::default(),
            cache_reset_refill_pending: false,
            history_cap: Default::default(),
            next_pagination_serial: 0,
            data_dir,
            account_visibility: account_work.account_visibility(),
            account_work,
            diff_batch_seq: 0,
            gap_repair,
            gap_projection_correlation: TimelineGapProjectionCorrelation::default(),
            pending_gap_projection: None,
            live_tail_projection_correlation: TimelineGapProjectionCorrelation::default(),
            pending_live_tail_projection: None,
            live_tail_refresh: None,
            deferred_live_tail_start: None,
            gap_work_task: None,
            gap_relay_settlement_task: None,
            #[cfg(test)]
            test_gap_repair_completion_pause: None,
            #[cfg(test)]
            test_gap_repair_admission_pause: None,
            last_gap_repair_evaluation_diagnostic: None,
            foreground_gap_demand_active: false,
            decrypt_retry: DecryptRetryController::default(),
            decrypt_retry_network_tasks: Default::default(),
            #[cfg(test)]
            test_decrypt_retry_network_finished_tx: None,
            decrypt_retry_timeout_task: None,
            room_key_recovery: Default::default(),
            next_session_alias: 0,
            recovery_tick_tasks: Default::default(),
            recovery_step_tasks: Default::default(),
            key_request_states: Default::default(),
            pending_auto_key_requests: Vec::new(),
            withheld_codes: Default::default(),
            sender_device_senders: None,
        };

        actor
            .forward_initial_items_to_search(initial_sdk_items.iter().cloned())
            .await;
        if let TimelineKind::Room { room_id } = &key.kind {
            let (senders_tx, senders_rx) = watch::channel(actor.window_senders());
            actor.sender_device_senders = Some(senders_tx);
            auxiliary_tasks.push(executor::spawn(
                super::sender_device_advisories::run_sender_device_advisories(
                    Arc::clone(&actor.session),
                    actor.action_tx.clone(),
                    Arc::clone(&actor.timeline_actor_generations),
                    key.clone(),
                    actor.actor_generation,
                    room_id.clone(),
                    senders_rx,
                ),
            ));
        }
        // Issue #460: automatic one-shot key requests for Thread timelines at
        // subscription time — existing UTD rows are delivered as InitialItems,
        // not as diffs, so the diff-batch scanner never sees them. The actor
        // processes these after startup; mailbox-full candidates are retained
        // in the pending set and retried by the run loop. The automatic guard
        // in handle_request_room_key refuses repeats for already-requested
        // events.
        if matches!(key.kind, TimelineKind::Thread { .. }) {
            let initial_candidates: Vec<String> = initial_sdk_items
                .iter()
                .filter_map(thread_auto_requestable_event_id)
                .collect();
            actor.dispatch_auto_key_requests(initial_candidates);
        }
        let task = executor::spawn(actor.run());

        Some(TimelineActorHandle {
            tx: actor_tx,
            control_tx: Some(actor_control_tx),
            thread_summary_projection,
            position_rx: Some(position_rx),
            task: Some(task),
            auxiliary_tasks: auxiliary_tasks.into_vec(),
            subscription_generation,
            enqueue_context: Some(enqueue_context),
        })
    }
    async fn run(mut self) {
        let mut stop = self.cleanup_rx.clone();
        tokio::select! {
            biased;
            _ = stop.wait_for(|state| state.shutdown_requested) => {}
            _ = Box::pin(self.run_mailboxes()) => {}
        }
        Box::pin(self.settle_children()).await;
    }

    async fn run_mailboxes(&mut self) {
        // This must run only after `spawn` has returned the handle to the
        // manager. Publishing through the manager mailbox while construction
        // is still awaited can self-deadlock when that bounded mailbox is full.
        self.publish_authoritative_read_state().await;
        if matches!(self.key.kind, TimelineKind::Room { .. }) {
            self.maybe_hydrate_missing_thread_roots(None).await;
        }
        self.maybe_hydrate_reply_quotes();
        if matches!(self.key.kind, TimelineKind::Thread { .. }) {
            let _ = self
                .publish_thread_summary_window_observations(&[], &self.navigation_items)
                .await;
        }
        let initial_trigger = if self.gap_repair.has_live_edge_target() {
            TimelineGapRepairTrigger::LiveEdge
        } else {
            TimelineGapRepairTrigger::Automatic
        };
        self.gap_repair.queue_inspection(initial_trigger);
        loop {
            // Issue #460: retry automatic key-request candidates that were
            // deferred when the mailbox was full (deduplicated by the
            // key_request_states guard inside dispatch_auto_key_requests).
            if !self.pending_auto_key_requests.is_empty() {
                let pending = std::mem::take(&mut self.pending_auto_key_requests);
                self.dispatch_auto_key_requests(pending);
            }
            self.drain_thread_summary_projection_wakes().await;
            let recheck = self.thread_unread_recheck;
            tokio::select! {
                biased;
                summary_projection = self.thread_summary_projection_rx.changed() => {
                    if summary_projection.is_err() {
                        break;
                    }
                    self.drain_thread_summary_projection_wakes().await;
                }
                cleanup = self.cleanup_rx.changed() => {
                    if cleanup.is_err() {
                        break;
                    }
                    let cleanup = *self.cleanup_rx.borrow_and_update();
                    self.handle_cleanup(cleanup);
                }
                control = self.control_rx.recv() => {
                    let Some(control) = control else { break };
                    self.handle_msg(control.into()).await;
                }
                // Below control: a held refresh the manager already cancelled must
                // not start because the tab returned.
                _ = self.account_visibility.changed() => {
                    Box::pin(self.handle_account_visibility_changed()).await;
                }
                control = self.relay_control_rx.recv() => {
                    let Some(control) = control else { break };
                    self.handle_relay_control(control).await;
                }
                _ = async {
                    if let Some((_, deadline)) = recheck {
                        executor::sleep_until(deadline).await;
                    } else {
                        std::future::pending::<()>().await;
                    }
                } => {
                    if let Some((attempt, _)) = self.thread_unread_recheck.take() {
                        Box::pin(self.refresh_thread_unread_counts(true)).await;
                        self.schedule_thread_unread_recheck(attempt + 1);
                    }
                }
                input = async {
                    // Fair selection within ordinary work. Cleanup/control stay
                    // above this branch, but sustained relay data cannot starve
                    // pending projections and send terminals in the mailbox.
                    tokio::select! {
                        msg = self.msg_rx.recv() => Ok(msg),
                        batch = async {
                            match self.relay_data_rx.as_mut() {
                                Some(receiver) => receiver.recv().await,
                                None => futures_util::future::pending().await,
                            }
                        } => Err(batch),
                    }
                } => match input {
                    Ok(Some(message)) => self.handle_msg(message).await,
                    Ok(None) => break,
                    Err(Some(TimelineRelayBatch { generation, diffs, thread_attention_provenance, gap_repair_projections })) => {
                        if let Some(diffs) = accepted_relay_batch(self.generation, generation, diffs) {
                            self.relay_restart_backoff.reset_after_live_batch();
                            self.handle_diff_batch(diffs, thread_attention_provenance, gap_repair_projections).await;
                        }
                    }
                    Err(None) => { self.relay_data_rx = None; }
                },
            }
            self.finish_ready_causal_projection_handoffs().await;
            self.maybe_refill_reset_room_cache().await;
            self.report_cold_room_ready().await;
            self.maybe_trim_history();
        }
    }
    async fn finish_ready_causal_projection_handoffs(&mut self) {
        if self.pending_live_tail_projection.is_some()
            && !self.live_tail_projection_correlation.is_pending()
            && self.finish_pending_live_tail_projection().await
        {
            self.request_timeline_gap_inspection(TimelineGapRepairTrigger::LiveTailSnapshot)
                .await;
        }
    }

    async fn report_cold_room_ready(&mut self) {
        if self.pagination_task.is_some()
            || self.gap_work_task.is_some()
            || self.pending_gap_projection.is_some()
            || self.gap_projection_correlation.is_pending()
            || self.live_tail_refresh.is_some()
            || self.decrypt_retry.pending.is_some()
            || !self.decrypt_retry_network_tasks.is_empty()
            || self.media_gallery_pagination == koushi_state::MediaGalleryPagination::Loading
            || !self.display_jobs.is_empty()
            || !self.media_download_tasks.is_empty()
            || !self.reply_quote_thumbnail_tasks.is_empty()
            || !self.link_preview_fetches.is_empty()
        {
            return;
        }
        if let Some(fence) = self.cold_room_fence.take() {
            // The manager receives this after read reports sent by this actor,
            // even when a newer navigation arrives on its priority lane.
            let _ = self
                .manager_tx
                .send(TimelineMessage::ColdRoomReady {
                    key: self.key.clone(),
                    actor_generation: self.actor_generation,
                    fence,
                    read_boundary: super::cold_room::ColdRoomReadBoundary {
                        confirmed: self.server_confirmed_read_event_id.clone(),
                        viewed: self
                            .local_viewed_boundary
                            .as_ref()
                            .map(|boundary| boundary.event_id.clone()),
                    },
                })
                .await;
        }
    }

    fn handle_cleanup(&mut self, cleanup: TimelineActorCleanupState) {
        if cleanup.end_gap_demand_serial != self.last_end_gap_demand_cleanup_serial {
            self.last_end_gap_demand_cleanup_serial = cleanup.end_gap_demand_serial;
            self.foreground_gap_demand_active = false;
            self.gap_repair.clear_pending();
        }
        if cleanup.cancel_network_serial != self.last_cancel_network_cleanup_serial {
            self.last_cancel_network_cleanup_serial = cleanup.cancel_network_serial;
            self.cancel_live_tail_start(cleanup.cancel_network_operation_generation);
        }
        let cleanup_request_id = RequestId {
            connection_id: RuntimeConnectionId(0),
            sequence: 0,
        };
        if cleanup.cancel_pagination_serial != self.last_cancel_pagination_cleanup_serial {
            self.last_cancel_pagination_cleanup_serial = cleanup.cancel_pagination_serial;
            self.handle_cancel_pagination(cleanup_request_id);
        }
        if cleanup.cancel_link_previews_serial != self.last_cancel_link_previews_cleanup_serial {
            self.last_cancel_link_previews_cleanup_serial = cleanup.cancel_link_previews_serial;
            self.handle_cancel_link_previews(cleanup_request_id);
        }
    }
    async fn handle_msg(&mut self, msg: TimelineActorMessage) {
        match msg {
            TimelineActorMessage::PrepareColdRoomRelease(fence) => {
                self.cold_room_fence = Some(fence);
            }
            TimelineActorMessage::StartLiveTailRefresh {
                epoch,
                operation_generation,
                limit,
            } => {
                self.start_live_tail_refresh(epoch, operation_generation, limit);
            }
            TimelineActorMessage::CancelLiveTailNetwork {
                operation_generation,
                acknowledged,
            } => {
                self.cancel_live_tail_start(operation_generation);
                let _ = acknowledged.send(());
            }
            TimelineActorMessage::LiveTailRefreshFinished {
                actor_generation,
                epoch,
                operation_generation,
                requested_limit,
                result,
                duration_ms,
            } => {
                Box::pin(self.handle_live_tail_refresh_finished(
                    actor_generation,
                    epoch,
                    operation_generation,
                    requested_limit,
                    result,
                    duration_ms,
                ))
                .await;
            }
            TimelineActorMessage::UpdateSubscriptionGeneration(generation) => {
                // The subscription set changed because another room was
                // added/removed; this room stayed retained, so its expected
                // generation advances. Ordered before any new checkpoint, so
                // the actor accepts them.
                self.subscription_generation = Some(generation);
            }
            TimelineActorMessage::RoomSubscriptionCheckpoint(checkpoint) => {
                if self.key.room_id() == checkpoint.room_id()
                    && self.subscription_generation == Some(checkpoint.generation())
                {
                    let checkpoint_response_sequence = checkpoint.response_sequence();
                    let advances_global_fence = room_checkpoint_advances_global_fence(
                        self.room_subscription_checkpoint.as_ref(),
                        self.deferred_room_subscription_checkpoint.as_ref(),
                        &checkpoint,
                    );
                    let changed = retain_room_subscription_checkpoint(
                        &mut self.room_subscription_checkpoint,
                        &mut self.deferred_room_subscription_checkpoint,
                        checkpoint,
                    );
                    if advances_global_fence {
                        self.global_commit_fence
                            .note_room_checkpoint_advanced(checkpoint_response_sequence);
                    }
                    if changed
                        && self
                            .room_subscription_checkpoint
                            .as_ref()
                            .is_some_and(|current| current.has_inserted_gap())
                    {
                        self.gap_repair
                            .set_continuity(koushi_sdk::MatrixTimelineContinuity::Gapped);
                        self.gap_repair
                            .queue_inspection(TimelineGapRepairTrigger::LiveEdge);
                    }
                    record_live_catchup_gate(
                        self.live_catchup_gate(),
                        self.subscription_generation,
                        self.room_subscription_checkpoint.as_ref(),
                        self.gap_repair_scheduler_phase(),
                        self.gap_repair.batches_processed,
                    );
                    Box::pin(self.start_pending_timeline_gap_inspection()).await;
                    Box::pin(self.publish_authoritative_read_state()).await;
                }
            }
            TimelineActorMessage::GlobalResponseCommitted(commit) => {
                if matches!(
                    self.global_commit_fence.observe(commit),
                    GlobalCommitDecision::InspectNewestLiveEdge
                ) {
                    self.gap_repair
                        .queue_inspection(TimelineGapRepairTrigger::LiveEdge);
                    Box::pin(self.start_pending_timeline_gap_inspection()).await;
                }
            }
            TimelineActorMessage::InspectTimelineGaps { trigger } => {
                if matches!(trigger, TimelineGapRepairTrigger::Manual) {
                    self.gap_repair.begin_explicit_demand();
                }
                Box::pin(self.request_timeline_gap_inspection(trigger)).await;
            }
            TimelineActorMessage::TimelineGapInspectionFinished {
                serial,
                trigger,
                committed_response,
                global_commit,
                result,
            } => {
                Box::pin(self.handle_timeline_gap_inspection_finished(
                    serial,
                    trigger,
                    committed_response,
                    global_commit,
                    result,
                ))
                .await;
            }
            TimelineActorMessage::TimelineGapRepairFinished {
                serial,
                trigger,
                repaired_live_edge_fallback,
                result,
            } => {
                Box::pin(self.handle_timeline_gap_repair_finished(
                    serial,
                    trigger,
                    repaired_live_edge_fallback,
                    result,
                ))
                .await;
            }
            TimelineActorMessage::TimelineGapRelaySettlementDue {
                actor_generation,
                repair_generation,
                trigger,
            } => {
                if self.gap_projection_correlation.operation
                    == Some((
                        actor_generation,
                        historical_causal_projection_operation(repair_generation),
                    ))
                {
                    let operation = historical_causal_projection_operation(repair_generation);
                    record_timeline_gap_projection_boundary(
                        "relay_timeout",
                        "authoritative_replay",
                        actor_generation,
                        self.generation,
                        operation,
                        None,
                        None,
                        self.gap_projection_correlation
                            .expected_last_projection_batch,
                        self.gap_projection_correlation.observed_batches.len(),
                    );
                    if let Some(task) = self.gap_relay_settlement_task.take() {
                        task.abort();
                    }
                    Box::pin(self.handle_relay_overflow(
                        self.generation,
                        TimelineResyncReason::GapSettlementTimeout,
                    ))
                    .await;
                } else {
                    let _ = trigger;
                }
            }
            TimelineActorMessage::Paginate {
                request_id,
                direction,
                event_count,
            } => {
                Box::pin(self.handle_paginate(request_id, direction, event_count)).await;
            }
            TimelineActorMessage::CancelPagination { request_id } => {
                self.handle_cancel_pagination(request_id);
            }
            TimelineActorMessage::CancelLinkPreviews { request_id } => {
                self.handle_cancel_link_previews(request_id);
            }
            TimelineActorMessage::PaginationFinished {
                serial,
                request_id,
                direction,
                completion,
            } => {
                if self
                    .pagination_task
                    .as_ref()
                    .is_some_and(|active| active.serial == serial)
                {
                    self.pagination_task = None;
                    let focused_end_tail = completion.focused_end_tail.clone();
                    if let Some(tail) = focused_end_tail {
                        self.focused_live_tail.expect(tail);
                    }
                    self.emit_focused_live_tail_if_committed();
                    // #2278: the forward end of an anchored key is only the end
                    // once the projection holds the final page's newest row;
                    // `commit` above latches exactly then. Below that the page
                    // stays retryable (`Idle`) a bounded number of times, then
                    // fails explicitly (`settle_pagination_completion`).
                    let completion = self.settle_pagination_completion(direction, completion);
                    self.emit_pagination_completion(request_id, direction, completion);
                    if direction == PaginationDirection::Backward
                        && matches!(self.key.kind, TimelineKind::Focused { .. })
                    {
                        // #1634: the page settled after its rows; this ends
                        // the anchored-page extension of the live-room
                        // gap-repair hold. Delivered reliably without the
                        // actor awaiting the manager mailbox (which may be
                        // awaiting this actor).
                        let manager_tx = self.manager_tx.clone();
                        let key = self.key.clone();
                        drop(executor::spawn(async move {
                            let _ = manager_tx
                                .send(
                                    super::manager::TimelineMessage::AnchoredBackwardPageSettled {
                                        key,
                                    },
                                )
                                .await;
                        }));
                    }
                    // Queued explicit paginations are admitted before a new
                    // gap inspection can claim the timeline. A synchronous
                    // settlement (window-only page, admission block, invalid
                    // direction) leaves `pagination_task` empty, so keep
                    // draining until one really starts or the queue is empty.
                    while self.pagination_task.is_none() {
                        let Some((request_id, direction, event_count)) =
                            self.pending_paginations.pop_front()
                        else {
                            break;
                        };
                        Box::pin(self.handle_paginate(request_id, direction, event_count)).await;
                    }
                    Box::pin(self.start_pending_timeline_gap_inspection()).await;
                }
            }
            TimelineActorMessage::ShowsEvent { event_id, response } => {
                let _ = response.send(super::display_projection::display_items_show_event(
                    self.display_projection.display_items(),
                    &event_id,
                ));
            }
            TimelineActorMessage::ShowsDelayedEvent { delay_id, response } => {
                let shown = Box::pin(self.shows_delayed_event(&delay_id)).await;
                let _ = response.send(shown);
            }
            TimelineActorMessage::ReadReceiptWindow {
                source,
                start,
                limit,
                mut response,
            } => {
                if response.is_closed() {
                    return;
                }
                let current = koushi_protocol::view::TimelineViewSource {
                    key: self.key.clone(),
                    projection_request_id: self.projection_request_id,
                    generation: self.generation,
                };
                // Include readers from policy-hidden events represented by this row.
                let row_event_id = self.display_projection.receipt_row(&source.event_id);
                let row_partners: Vec<String> = self
                    .display_projection
                    .receipt_row_sources(row_event_id)
                    .into_iter()
                    .filter(|partner| partner != &source.event_id)
                    .collect();
                let mut window = self.receipt_endpoints.read_row_window(
                    &source,
                    &row_partners,
                    &current,
                    start,
                    limit,
                    self.own_user_id.as_deref(),
                    &self.ignored_user_ids,
                );
                if let Some(window) = window.as_mut() {
                    if let Err(error) = window.source_revision() {
                        let _ = response.send(Err(error));
                        return;
                    }
                    window.bind_owner(
                        &self.timeline_actor_generations,
                        &source,
                        self.actor_generation,
                        self.session.info.user_id.as_str(),
                    );
                    if !Box::pin(super::item_projection::prepare_receipt_window_profiles(
                        &self.session,
                        self.key.room_id(),
                        window,
                        &mut response,
                    ))
                    .await
                    {
                        return;
                    }
                }
                if let Some(_lease) = self
                    .timeline_actor_generations
                    .try_acquire(&self.key, self.actor_generation)
                {
                    let _ = response.send(
                        window.ok_or(crate::view_scope_lifecycle::ScopeError::SourceUnavailable),
                    );
                } else {
                    let _ = response.send(Err(
                        crate::view_scope_lifecycle::ScopeError::SourceUnavailable,
                    ));
                }
            }
            TimelineActorMessage::OwnReadReceiptChanged => {
                Box::pin(self.handle_own_read_receipt_changed()).await;
            }
            TimelineActorMessage::ReturnToLive { request_id } => {
                if !matches!(self.key.kind, TimelineKind::Room { .. }) {
                    self.emit_failure(
                        request_id,
                        CoreFailure::TimelineOperationFailed {
                            kind: TimelineFailureKind::InvalidDirection,
                        },
                    );
                    return;
                }
                // The command moves presentation only. Receipt advancement waits
                // for a fresh renderer observation of the new window.
                self.viewport_observation = TimelineViewportObservation {
                    at_bottom: true,
                    ..Default::default()
                };
                self.history_cap.request_check();
                let context = self.display_projection_context();
                let diffs = self
                    .display_projection
                    .return_to_live_window(&self.navigation_items, &context);
                self.emit_navigation_if_changed();
                if !diffs.is_empty() {
                    self.emit_items_updated(diffs);
                }
            }
            TimelineActorMessage::ObserveViewport { mut observation } => {
                if matches!(self.key.kind, TimelineKind::Room { .. }) {
                    // A surviving prepend can re-anchor a room observation,
                    // but a thread receipt needs the exact reported revision.
                    Box::pin(self.observe_settled_room_replies(&observation)).await;
                    if observation.display_window_revision
                        != Some(self.display_projection.window_revision)
                    {
                        // #2092: a prepend that landed while the observation was
                        // on its way supersedes the window it names without
                        // changing what it says about the reader's end. Re-anchor
                        // it rather than dropping it: a dropped observation has no
                        // re-attempt, so the room stays unread at the bottom.
                        if !self.display_projection.supersedes_observation(&observation) {
                            return;
                        }
                        observation.settled_thread_reply_event_ids.clear();
                        observation.display_window_revision =
                            Some(self.display_projection.window_revision);
                    }
                    if !self.display_projection.observation_is_current(&observation) {
                        if observation.visible_gap_ids.is_empty() {
                            return;
                        }
                        // Gap-only evidence may wake repair, never imply reading.
                        observation.first_visible_event_id = None;
                        observation.last_visible_event_id = None;
                        observation.at_bottom = false;
                    }
                    observation.at_bottom &= self
                        .display_projection
                        .window_reaches_live_end(self.navigation_items.len());
                    let context = self.display_projection_context();
                    let diffs = self.display_projection.reconcile_bounded_window(
                        &self.navigation_items,
                        &observation,
                        &context,
                        None,
                    );
                    self.emit_navigation_if_changed();
                    if !diffs.is_empty() {
                        self.emit_items_updated(diffs);
                    }
                }
                self.viewport_observation = observation;
                if self.viewport_observation.at_bottom {
                    self.history_cap.request_check();
                }
                self.withdraw_outdated_trim();
                if let Some(target) = self.observe_local_viewed_boundary() {
                    let _ = Box::pin(self.manager_tx.send(
                        TimelineMessage::LocalReadBoundaryObserved {
                            key: self.key.clone(),
                            actor_generation: self.actor_generation,
                            target,
                        },
                    ))
                    .await;
                }
                self.maybe_hydrate_reply_quotes();
                self.emit_navigation_if_changed();
                let viewport_range = self.viewport_item_range();
                let decision = self.gap_repair.evaluate_viewport_wake(
                    viewport_range,
                    &self.viewport_observation.visible_gap_ids,
                );
                let projected_gap_count = self.gap_repair.projected_gaps.len();
                let visible_gap_count = self.viewport_observation.visible_gap_ids.len();
                let visible_gap_validated = self
                    .viewport_observation
                    .visible_gap_ids
                    .iter()
                    .any(|id| projected_gaps_contain_id(&self.gap_repair.projected_gaps, *id));
                let scheduler_phase = self.gap_repair_scheduler_phase();
                let (decision_token, candidate_changed) = match decision {
                    GapRepairViewportWakeDecision::Wake { .. } => ("wake", true),
                    GapRepairViewportWakeDecision::WakeStaleVisibleDemand => {
                        ("wake_stale_visible", false)
                    }
                    GapRepairViewportWakeDecision::IdleNoCandidate => ("idle_no_candidate", false),
                    GapRepairViewportWakeDecision::IdleUnchangedCandidate { .. } => {
                        ("idle_unchanged", false)
                    }
                };
                let diagnostic_signature = GapRepairEvaluationDiagnosticSignature {
                    decision: decision_token,
                    projected_gap_count,
                    visible_gap_count,
                    visible_gap_validated,
                    candidate_changed,
                    scheduler_phase,
                };
                if should_record_gap_repair_evaluation(
                    &mut self.last_gap_repair_evaluation_diagnostic,
                    diagnostic_signature,
                ) {
                    record_timeline_gap_repair_evaluation(
                        decision_token,
                        projected_gap_count,
                        visible_gap_count,
                        visible_gap_validated,
                        candidate_changed,
                        scheduler_phase,
                    );
                }
                if matches!(
                    decision,
                    GapRepairViewportWakeDecision::Wake { .. }
                        | GapRepairViewportWakeDecision::WakeStaleVisibleDemand
                ) {
                    Box::pin(
                        self.request_timeline_gap_inspection(TimelineGapRepairTrigger::Automatic),
                    )
                    .await;
                }
            }
            TimelineActorMessage::BeginGapRepairDemand
            | TimelineActorMessage::ResumeGapRepairDemand => {
                let resumed = matches!(msg, TimelineActorMessage::ResumeGapRepairDemand);
                let reason = if resumed {
                    "hold_released"
                } else if self.foreground_gap_demand_active {
                    "room_reselected"
                } else {
                    "room_selected"
                };
                let foreground_demand_epoch = self.gap_repair.begin_explicit_demand();
                self.foreground_gap_demand_active = true;
                let inspection_requested = gap_demand_begin_inspects(
                    resumed,
                    self.viewport_observation.visible_gap_ids.len(),
                );
                record_timeline_gap_demand(
                    foreground_demand_epoch,
                    self.gap_repair.projected_gaps.len(),
                    self.viewport_observation.visible_gap_ids.len(),
                    inspection_requested,
                    reason,
                    self.gap_repair_scheduler_phase(),
                );
                if inspection_requested {
                    Box::pin(
                        self.request_timeline_gap_inspection(TimelineGapRepairTrigger::Automatic),
                    )
                    .await;
                }
            }
            TimelineActorMessage::EndGapRepairDemand => {
                // `repair_timeline_gap_with_projection` has no SDK cancellation
                // handle, and aborting `gap_work_task` mid-batch would orphan
                // the room-tagged permit and `TimelineGapRepairStarted` state
                // (#2323/#2328). Cross-room navigations publish the hold before
                // selection so no batch is in flight there; for an in-room jump
                // any already-admitted worker is bounded to one batch per
                // permit, and clearing demand + `pending_trigger` ensures its
                // continuation inspection starts no further repair.
                self.foreground_gap_demand_active = false;
                self.gap_repair.clear_pending();
            }
            TimelineActorMessage::LoadMessageSource {
                request_id,
                event_id,
            } => {
                Box::pin(self.handle_load_message_source(request_id, event_id)).await;
            }
            TimelineActorMessage::ReplyQuoteOriginalLoaded {
                event_id,
                token,
                outcome,
            } => {
                self.handle_reply_quote_original_loaded(event_id, token, outcome);
            }
            TimelineActorMessage::ReplyQuoteRetryDue { event_id, token } => {
                self.handle_reply_quote_retry_due(event_id, token);
            }
            TimelineActorMessage::BindHistoryRecovery(tx) => {
                self.history_recovery = Some(tx);
                Box::pin(self.report_history_decryption()).await;
            }
            TimelineActorMessage::BindFocusedCache(cache) => {
                self.focused_cache = Some(cache);
            }
            TimelineActorMessage::RequestRoomKey {
                request_id,
                event_id,
                origin,
            } => {
                Box::pin(self.handle_request_room_key(request_id, event_id, origin)).await;
            }
            TimelineActorMessage::RequestLateDecryption {
                request_id,
                trigger,
            } => {
                Box::pin(self.handle_request_late_decryption(request_id, trigger)).await;
            }
            TimelineActorMessage::RoomKeyRecoveryTick {
                session_id,
                attempt,
                actor_generation,
            } => {
                self.handle_room_key_recovery_tick(session_id, attempt, actor_generation);
            }
            TimelineActorMessage::RoomKeyRecoveryStepFinished {
                session_id,
                attempt,
                stage,
                actor_generation,
                outcome,
            } => {
                self.handle_room_key_recovery_step_finished(
                    session_id,
                    attempt,
                    stage,
                    actor_generation,
                    outcome,
                );
            }
            TimelineActorMessage::RoomKeyWithheldObserved {
                room_id,
                session_id,
                code,
            } => {
                self.withheld_codes
                    .insert((room_id.clone(), session_id.clone()), code);
                // Issue #460: a withheld observation for a session that a
                // pending request is waiting on settles that presentation and
                // publishes immediately (the to-device event carries no
                // timeline diff, so without this the refusal stays invisible).
                let pending_event_ids: Vec<String> = self
                    .key_request_states
                    .iter()
                    .filter(|(_, state)| state.session_id.as_deref() == Some(session_id.as_str()))
                    .map(|(event_id, _)| event_id.clone())
                    .collect();
                for event_id in pending_event_ids {
                    // Settle the active retry for this event first (if any):
                    // its settle path transitions the stage and publishes, and
                    // prevents the pending timeout from later downgrading the
                    // refusal to still_waiting.
                    if let Some(operation) = decrypt_retry_settlement_operation(
                        &self.decrypt_retry,
                        self.actor_generation,
                        &event_id,
                    ) {
                        self.settle_decrypt_retry(operation, DecryptRetrySettledResult::Withheld);
                        continue;
                    }
                    // Non-current requests (already timed out / settled) still
                    // surface the refusal when the observation arrives late.
                    // Terminal stages are not regressed: a recovered event stays
                    // recovered and a send failure stays failed. A stage already
                    // settled `withheld` by a diff still gains the typed code
                    // when the independent observation arrives later.
                    let should_publish =
                        self.key_request_states.get(&event_id).is_some_and(|state| {
                            withheld_update_should_publish(state.stage, state.withheld_code, code)
                        });
                    if !should_publish {
                        continue;
                    }
                    if let Some((_, task)) = self.decrypt_retry_network_tasks.remove(&event_id) {
                        task.abort();
                    }
                    if let Some(state) = self.key_request_states.get_mut(&event_id) {
                        state.stage = "withheld";
                        state.withheld_code = Some(code);
                    }
                    if let Some(state) = self.key_request_states.get(&event_id) {
                        self.publish_key_request_state(&event_id, state);
                    }
                }
            }
            TimelineActorMessage::DecryptRetryTimeout {
                operation,
                actor_generation,
            } => {
                if self.actor_generation == actor_generation
                    && self.decrypt_retry.is_current(operation, actor_generation)
                {
                    self.settle_decrypt_retry(operation, DecryptRetrySettledResult::Timeout);
                }
            }
            TimelineActorMessage::DecryptRetryNetworkFinished {
                event_id,
                operation,
                actor_generation,
                request_id,
                outcome,
            } => {
                self.handle_decrypt_retry_network_finished(
                    event_id,
                    operation,
                    actor_generation,
                    request_id,
                    outcome,
                );
            }
            TimelineActorMessage::RetrySend {
                request_id,
                transaction_id,
            } => {
                Box::pin(self.handle_retry_send(request_id, transaction_id)).await;
            }
            TimelineActorMessage::CancelSend {
                request_id,
                transaction_id,
            } => {
                Box::pin(self.handle_cancel_send(request_id, transaction_id)).await;
            }
            TimelineActorMessage::DownloadMedia {
                request_id,
                event_id,
                selection,
            } => {
                Box::pin(self.handle_download_media(request_id, event_id, selection)).await;
            }
            TimelineActorMessage::RequestReplyQuoteThumbnail {
                request_id,
                quoted_event_id,
            } => {
                self.reply_quote_interim_consumers
                    .insert(quoted_event_id.clone());
                self.reply_quote_release_marks.on_demand(&quoted_event_id);
                Box::pin(self.handle_request_reply_quote_thumbnail(request_id, quoted_event_id))
                    .await;
            }
            TimelineActorMessage::DisplayExecutor(command) => {
                Box::pin(self.handle_display_executor(command)).await;
            }
            TimelineActorMessage::PaginateMediaGallery => {
                Box::pin(self.handle_paginate_media_gallery()).await;
            }
            TimelineActorMessage::HistoryTrimFinished { trimmed, retry } => {
                self.handle_history_trim_finished(trimmed, retry);
            }
            TimelineActorMessage::MediaBrowserUpdate { serial, update } => {
                Box::pin(self.handle_media_browser_update(serial, update)).await;
            }
            TimelineActorMessage::MediaDownloadFinished {
                request_id,
                event_id,
                outcome,
            } => {
                Box::pin(self.handle_media_download_finished(request_id, event_id, outcome)).await;
            }
            TimelineActorMessage::ReplyQuoteThumbnailFinished {
                request_id,
                quoted_event_id,
                task,
                source,
                outcome,
            } => {
                Box::pin(self.handle_reply_quote_thumbnail_finished(
                    request_id,
                    quoted_event_id,
                    task,
                    source,
                    outcome,
                ))
                .await;
            }
            TimelineActorMessage::ApplyReadSuccess {
                kind,
                event_id,
                acknowledged,
            } => {
                let applied = Box::pin(self.handle_read_success(kind, event_id)).await;
                let _ = acknowledged.send(applied);
            }
            TimelineActorMessage::ReadStateProjection {
                local_viewed_event_id,
                server_confirmed_read_event_id,
                sync,
            } => {
                self.handle_read_state_projection(
                    local_viewed_event_id,
                    server_confirmed_read_event_id,
                    sync,
                );
            }
            TimelineActorMessage::ReadStatePolicyChanged { send_read_receipts } => {
                self.viewport_observation
                    .settled_thread_reply_event_ids
                    .clear();
                self.send_read_receipts = send_read_receipts;
                if !send_read_receipts && matches!(self.key.kind, TimelineKind::Thread { .. }) {
                    self.read_state_sync = TimelineReadStateSync::NotRequested;
                    self.emit_navigation_if_changed();
                }
            }
            TimelineActorMessage::RefreshPendingSendProjection {
                actor_generation,
                projections,
                acknowledged,
            } => {
                let accepted =
                    Box::pin(self.refresh_pending_send_projection(actor_generation, projections))
                        .await;
                let _ = acknowledged.send(accepted);
            }
            TimelineActorMessage::DisplayPolicyChanged {
                hide_redacted,
                show_room_and_member_changes,
            } => {
                // #1110: the redaction preference belongs to the one
                // authoritative visibility policy, so changing it re-emits the
                // affected rows instead of leaving the renderer to recompute
                // `is_hidden` from the setting on its own. #2041 joins it, so
                // one settings change is one visibility pass.
                if self.hide_redacted != hide_redacted
                    || self.show_room_and_member_changes != show_room_and_member_changes
                {
                    self.hide_redacted = hide_redacted;
                    self.show_room_and_member_changes = show_room_and_member_changes;
                    let ignored_user_ids = self.ignored_user_ids.clone();
                    Box::pin(self.reapply_item_visibility(ignored_user_ids)).await;
                }
            }
            TimelineActorMessage::TypingUsersUpdated(user_ids) => {
                self.emit_typing_users_action(user_ids);
            }
            TimelineActorMessage::OwnAvatarUpdated(mxc_uri) => {
                if self.own_avatar_mxc_uri != mxc_uri {
                    self.own_avatar_mxc_uri = mxc_uri;
                    // The rows are re-derived, so a visible self-authored row
                    // gains the avatar without a reopen.
                    let diffs = self.reproject_display_items();
                    if !diffs.is_empty() {
                        self.emit_items_updated(diffs);
                    }
                }
            }
            TimelineActorMessage::IgnoredUsersUpdated(user_ids) => {
                Box::pin(self.handle_ignored_users_updated(user_ids)).await;
            }
            TimelineActorMessage::LoadLinkPreviews {
                request_id,
                event_id,
            } => {
                Box::pin(self.handle_load_link_previews(request_id, event_id)).await;
            }
            TimelineActorMessage::LinkPreviewsFetched {
                request_id,
                event_id,
                previews,
                pending_count,
                ready_count,
                failed_count,
                elapsed_ms,
            } => {
                Box::pin(self.handle_link_previews_fetched(
                    request_id,
                    event_id,
                    previews,
                    pending_count,
                    ready_count,
                    failed_count,
                    elapsed_ms,
                ))
                .await;
            }
            TimelineActorMessage::HideLinkPreview {
                request_id,
                event_id,
            } => {
                Box::pin(self.handle_hide_link_preview(request_id, event_id)).await;
            }
            TimelineActorMessage::LinkPreviewPolicyChanged {
                unencrypted_global_enabled,
                encrypted_global_enabled,
                room_enabled,
                gif_picker,
            } => {
                Box::pin(self.handle_link_preview_policy_changed(
                    unencrypted_global_enabled,
                    encrypted_global_enabled,
                    room_enabled,
                    gif_picker,
                ))
                .await;
            }
            TimelineActorMessage::SendQueueUpdate(update) => {
                Box::pin(self.handle_send_queue_update(update)).await;
            }
            TimelineActorMessage::SendQueueLagged => {
                Box::pin(self.handle_send_queue_lagged()).await;
                Box::pin(self.publish_current_canonical_activity()).await;
            }
            TimelineActorMessage::RefreshThreadUnread => {
                Box::pin(self.refresh_thread_unread_counts(true)).await;
                self.schedule_thread_unread_recheck(1);
            }
            TimelineActorMessage::RefreshThreadUnreadRoot { root_event_id } => {
                Box::pin(self.refresh_thread_unread_counts_for_root(root_event_id)).await;
                self.schedule_thread_unread_recheck(1);
            }
            TimelineActorMessage::RefreshThreadRootReactions => {
                self.repaint_thread_root_reactions();
            }
            TimelineActorMessage::ReplayInitialItems { cause_request_id } => {
                self.handle_replay_initial_items(cause_request_id).await;
                Box::pin(self.publish_current_canonical_activity()).await;
            }
            #[cfg(test)]
            TimelineActorMessage::TestInjectDiff {
                diffs,
                projections,
                acknowledged,
            } => {
                let provenance = ThreadAttentionBatchProvenance::from_sdk_diffs(&diffs);
                Box::pin(self.handle_diff_batch(diffs, provenance, projections)).await;
                let _ = acknowledged.send(());
            }
            #[cfg(test)]
            TimelineActorMessage::TestArmGapRepairAdmissionPause {
                pause,
                acknowledged,
            } => {
                self.test_gap_repair_admission_pause = Some(pause);
                let _ = acknowledged.send(());
            }
            #[cfg(test)]
            TimelineActorMessage::TestArmGapRepairCompletionPause {
                pause,
                acknowledged,
            } => {
                self.test_gap_repair_completion_pause = Some(pause);
                let _ = acknowledged.send(());
            }
            #[cfg(test)]
            TimelineActorMessage::TestDecryptRetryOperation { event_id, response } => {
                let op = self
                    .decrypt_retry_network_tasks
                    .get(&event_id)
                    .map(|(op, _)| *op)
                    .or_else(|| {
                        self.decrypt_retry
                            .pending
                            .as_ref()
                            .filter(|pending| pending.event_id == event_id)
                            .map(|pending| pending.operation)
                    });
                let _ = response.send(op);
            }
            #[cfg(test)]
            TimelineActorMessage::TestObserveDecryptRetryNetworkFinished { tx, acknowledged } => {
                self.test_decrypt_retry_network_finished_tx = Some(tx);
                let _ = acknowledged.send(());
            }
            #[cfg(test)]
            TimelineActorMessage::TestRecoverReplyQuote {
                path,
                remove_row,
                renew_interim,
                quoted_event_id,
                response,
            } => {
                use super::media::TestQuoteRecovery;
                if remove_row {
                    // Model a window change not yet observed by the regular relay.
                    match path {
                        TestQuoteRecovery::Replay => self.navigation_items.clear(),
                        _ => self.timeline.clear().await,
                    }
                }
                if renew_interim {
                    self.reply_quote_interim_consumers
                        .insert(quoted_event_id.clone());
                }
                match path {
                    TestQuoteRecovery::Replay => self.handle_replay_initial_items(None).await,
                    TestQuoteRecovery::Overflow => {
                        Box::pin(self.handle_relay_overflow(
                            self.generation,
                            TimelineResyncReason::QueueOverflow,
                        ))
                        .await;
                    }
                    TestQuoteRecovery::SendQueue => self.handle_send_queue_lagged().await,
                }
                let _ = response.send(self.reply_quote_probe(&quoted_event_id));
            }
            #[cfg(test)]
            TimelineActorMessage::TestReplyQuoteProbe {
                quoted_event_id,
                response,
            } => {
                let _ = response.send(self.reply_quote_probe(&quoted_event_id));
            }
            #[cfg(test)]
            TimelineActorMessage::TestGallerySourceProbe {
                event_id,
                revision,
                response,
            } => {
                let gallery_work = crate::display_demand::WorkKey {
                    source: crate::display_demand::SourceVersion::new(event_id.clone(), revision),
                    rendition: crate::display_demand::Rendition::Thumbnail,
                };
                let inline_work = crate::display_demand::WorkKey {
                    source: crate::display_demand::SourceVersion::new(event_id.clone(), revision),
                    rendition: crate::display_demand::Rendition::InlineThumbnail,
                };
                let _ = response.send(super::media::GallerySourceProbe {
                    in_resident_media_sources: self.media_sources.contains_key(&event_id),
                    in_media_browser: self.media_browser_source(&event_id).is_some(),
                    in_media_gallery: self
                        .media_gallery_items
                        .iter()
                        .any(|item| item.event_id == event_id),
                    gallery_job_resolves: self.display_job_source(&gallery_work).is_some(),
                    inline_job_resolves: self.display_job_source(&inline_work).is_some(),
                });
            }
            #[cfg(test)]
            TimelineActorMessage::Barrier(response) => {
                let _ = response.send(());
            }
        }
    }
    pub(super) fn emit(&self, event: CoreEvent) {
        match event {
            CoreEvent::Timeline(event) => {
                let _ = emit_timeline_events_for_generation(
                    &self.event_tx,
                    &self.timeline_actor_generations,
                    &self.key,
                    self.actor_generation,
                    vec![event],
                );
            }
            event => {
                let _ = self.event_tx.send(event);
            }
        }
    }
    /// Reliably deliver an `AppAction` to the reducer.  Uses `send` (not
    /// `try_send`) so the action is not silently dropped when the channel is
    /// momentarily full.  Required for state-machine transitions where a
    /// dropped action would leave the UI stuck in a pending/inconsistent state
    /// (REPOSITORY_RULES State-Machine Discipline).
    pub(super) async fn emit_action_reliable(&self, action: AppAction) -> bool {
        send_generation_fenced(
            &self.action_tx,
            &self.timeline_actor_generations,
            &self.key,
            self.actor_generation,
            vec![action],
        )
        .await
    }
    pub(super) async fn emit_search_messages_reliable(
        &self,
        messages: Vec<SearchIndexMessage>,
    ) -> bool {
        let Some(tx) = &self.search_index_tx else {
            return self
                .timeline_actor_generations
                .try_acquire(&self.key, self.actor_generation)
                .is_some();
        };
        for message in messages {
            if !send_generation_fenced(
                tx,
                &self.timeline_actor_generations,
                &self.key,
                self.actor_generation,
                message,
            )
            .await
            {
                return false;
            }
        }
        self.timeline_actor_generations
            .try_acquire(&self.key, self.actor_generation)
            .is_some()
    }
    pub(super) fn emit_failure(&self, request_id: RequestId, failure: CoreFailure) {
        self.emit(CoreEvent::OperationFailed {
            request_id,
            failure,
        });
    }
    pub(super) fn emit_timeline_failure(&self, request_id: RequestId, kind: TimelineFailureKind) {
        self.emit_failure(request_id, CoreFailure::TimelineOperationFailed { kind });
    }
    fn emit_typing_users_action(&self, user_ids: Vec<String>) {
        let Some(room_id) = timeline_room_id(&self.key) else {
            return;
        };
        let _ = self
            .action_tx
            .try_send(vec![AppAction::TypingUsersUpdated { room_id, user_ids }]);
    }
}

#[cfg(test)]
#[path = "actor/feedback_pagination_tests.rs"]
mod feedback_pagination_tests;
#[cfg(test)]
#[path = "actor/fresh_room_hydration_tests.rs"]
mod fresh_room_hydration_tests;
#[cfg(test)]
mod tests;

#[cfg(test)]
#[path = "actor/issue_1692_tests.rs"]
mod issue_1692_tests;

#[cfg(test)]
#[path = "actor/issue_1892_tests.rs"]
mod issue_1892_tests;

#[cfg(test)]
#[path = "actor/issue_2135_tests.rs"]
mod issue_2135_tests;

#[cfg(test)]
#[path = "actor/activity_window_tests.rs"]
mod activity_window_tests;
#[cfg(test)]
#[path = "actor/issue_1634_tests.rs"]
mod issue_1634_tests;

#[cfg(test)]
#[path = "actor/issue_2278_tests.rs"]
mod issue_2278_tests;

#[cfg(test)]
#[path = "actor/issue_2194_tests.rs"]
mod issue_2194_tests;

#[cfg(test)]
#[path = "actor/issue_1916_tests.rs"]
mod issue_1916_tests;

#[cfg(test)]
#[path = "actor/issue_2092_tests.rs"]
mod issue_2092_tests;

#[cfg(test)]
#[path = "actor/issue_1783_tests.rs"]
mod issue_1783_tests;

#[cfg(test)]
#[path = "actor/issue_2701_tests.rs"]
mod issue_2701_tests;

#[cfg(test)]
#[path = "actor/own_avatar_tests.rs"]
mod own_avatar_tests;

#[cfg(test)]
mod shutdown_tests;
