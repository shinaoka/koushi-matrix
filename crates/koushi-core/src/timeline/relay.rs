use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[cfg(test)]
use koushi_state::AppAction;
use koushi_state::LiveEventReceipts;

use matrix_sdk_ui::timeline::{
    EncryptedMessage, EventTimelineItem, TimelineFocus, TimelineItem as SdkTimelineItem,
    TimelineItemContent, TimelineReadReceiptTracking,
};
use tokio::sync::{broadcast, mpsc};

use crate::causal_projection::{CausalProjectionDomain, CausalProjectionId};
use crate::executor;
use crate::search::SearchIndexMessage;
use crate::threads_list::ThreadRootProjectionService;
use koushi_protocol::event::{
    CoreEvent, TimelineDiff, TimelineEvent, TimelineItem, TimelineResyncReason, TimelineSendState,
    TimelineViewportObservation,
};
use koushi_protocol::ids::{TimelineBatchId, TimelineGeneration, TimelineKey, TimelineKind};

// BEGIN GENERATED SIBLING IMPORTS
use super::activity_index::CanonicalActivityIndex;
use super::actor::{TimelineActor, TimelinePositionIndex, reserve_canonical_activity_action};
use super::batch_delta::BatchDelta;
use super::diagnostics::{
    record_thread_projection, record_timeline_gap_projection_boundary, trace_timeline_diffs,
    trace_timeline_items,
};
use super::display_projection::{
    DisplayProjectionContext, DisplayProjectionState, commit_sdk_batch_for_generation,
};
use super::gap_repair::{
    TimelineGapRepairTrigger, observe_causal_projection, post_diff_gap_inspection_trigger,
    rendered_live_edge_target,
};
use super::item_projection::{
    ReceiptObservationTarget, apply_link_previews_to_item, apply_timeline_item_visibility,
    apply_timeline_item_visibility_to_diff, cache_sdk_item_media_source,
    compact_receipt_summaries_by_row, emit_compact_receipt_summary_actions,
    emit_receipt_observation_actions, live_event_receipts_from_sdk_items, receipts_by_row,
    sdk_item_to_timeline_item_with_send_states, sdk_vector_diffs_to_timeline_diffs,
    thread_auto_requestable_event_id, timeline_item_event_id, timeline_room_id,
};
use super::manager::TimelineMessage;
use super::media::{PrivateMediaEntry, authoritative_media_gallery_replacement};
use super::navigation::{
    InitialItemsRequestIdentity, PreparedInitialWindow, TimelineActorGenerationGate,
    commit_prepared_initial_window_with_lease, derive_timeline_navigation_snapshot,
    record_timeline_unread_consistency,
};
use super::outbound_send::{
    PendingSendPhase, PendingSendProjection, thread_activity_observed_action_for_batch,
};
use super::room_key_recovery::{decrypt_retry_diff_settlement, decrypt_retry_settlement_operation};
use super::thread_projection::{
    ThreadAttentionBatchProvenance, ThreadAttentionObservation,
    gap_repair_projections_from_sdk_diffs, overlay_thread_root_reactions_diff,
    overlay_thread_summary_diff, seed_thread_summary_diff, thread_root_reaction_change_event_ids,
    thread_summary_affected_root_event_ids,
};
// END GENERATED SIBLING IMPORTS

fn pending_display_inputs_for_incoming_transactions(
    projections: &[PendingSendProjection],
    incoming_transaction_ids: &HashSet<String>,
    mut suppressed: HashSet<String>,
) -> (Vec<TimelineItem>, HashSet<String>) {
    let has_unbound = projections.iter().any(|projection| {
        projection.phase == PendingSendPhase::Pending && projection.sdk_transaction_id.is_none()
    });
    let bound_incoming_transaction_ids = projections
        .iter()
        .filter_map(|projection| projection.sdk_transaction_id.as_ref())
        .filter(|transaction_id| incoming_transaction_ids.contains(*transaction_id))
        .cloned()
        .collect::<HashSet<_>>();
    let pending_items = projections
        .iter()
        .filter(|projection| {
            !matches!(
                projection.phase,
                PendingSendPhase::Pending | PendingSendPhase::FailedRecoverable
            ) || !projection
                .sdk_transaction_id
                .as_ref()
                .is_some_and(|transaction_id| {
                    bound_incoming_transaction_ids.contains(transaction_id)
                })
        })
        .map(|projection| projection.item.clone())
        .collect();
    suppressed.extend(
        projections
            .iter()
            .filter(|projection| {
                matches!(
                    projection.phase,
                    PendingSendPhase::SentAwaitingRemote | PendingSendPhase::HydratedSent
                )
            })
            .filter_map(|projection| projection.sdk_transaction_id.clone()),
    );
    if has_unbound {
        suppressed.extend(
            incoming_transaction_ids
                .difference(&bound_incoming_transaction_ids)
                .cloned(),
        );
    }
    (pending_items, suppressed)
}

/// #2286: the members whose `m.room.member` profile content changed in a diff
/// batch, as the SDK resolved the change (the state key, not the event sender).
fn profile_change_member_user_ids(
    diffs: &[eyeball_im::VectorDiff<Arc<SdkTimelineItem>>],
) -> Vec<String> {
    let mut user_ids = Vec::new();
    for diff in diffs {
        let values: Vec<&Arc<SdkTimelineItem>> = match diff {
            eyeball_im::VectorDiff::PushFront { value }
            | eyeball_im::VectorDiff::PushBack { value }
            | eyeball_im::VectorDiff::Insert { value, .. }
            | eyeball_im::VectorDiff::Set { value, .. } => vec![value],
            eyeball_im::VectorDiff::Reset { values }
            | eyeball_im::VectorDiff::Append { values } => values.iter().collect(),
            eyeball_im::VectorDiff::PopFront
            | eyeball_im::VectorDiff::PopBack
            | eyeball_im::VectorDiff::Remove { .. }
            | eyeball_im::VectorDiff::Truncate { .. }
            | eyeball_im::VectorDiff::Clear => continue,
        };
        for value in values {
            let Some(event) = value.as_event() else {
                continue;
            };
            if let TimelineItemContent::ProfileChange(change) = event.content() {
                user_ids.push(change.user_id().to_string());
            }
        }
    }
    user_ids.sort_unstable();
    user_ids.dedup();
    user_ids
}

/// #2267: the row keys a batch's visibility change moves read receipts off or
/// onto, or an empty list when no row's `is_hidden` changed.
///
/// The event ids whose row changed are returned together with the row each one
/// published under before the batch (`before` is the display projection as
/// committed before it), so a row that was hidden until now has the row that
/// stood for it republished too, and not only its own.
///
/// `replaced` and `added` are the rows the batch took out and put in.
fn receipt_row_rekeys_for_visibility_change<'a>(
    replaced: impl IntoIterator<Item = &'a TimelineItem>,
    added: impl IntoIterator<Item = &'a TimelineItem>,
    before: &DisplayProjectionState,
) -> Vec<String> {
    let previously_hidden = replaced
        .into_iter()
        .filter_map(|item| {
            let event_id = timeline_item_event_id(item)?;
            Some((event_id, item.is_hidden))
        })
        .collect::<HashMap<_, _>>();
    let mut rekeys = BTreeSet::new();
    for item in added {
        let Some(event_id) = timeline_item_event_id(item) else {
            continue;
        };
        let changed = match previously_hidden.get(event_id) {
            Some(was_hidden) => *was_hidden != item.is_hidden,
            // A row that arrives already hidden draws nothing, but a receipt
            // the same window observed for it was published under its own event
            // id until now.
            None => item.is_hidden,
        };
        if !changed {
            continue;
        }
        rekeys.insert(event_id.to_owned());
        rekeys.insert(before.receipt_row(event_id).to_owned());
    }
    rekeys.into_iter().collect()
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum TimelineRelayControl {
    Overflow {
        generation: TimelineGeneration,
    },
    StreamEnded {
        generation: TimelineGeneration,
    },
    RestartDue {
        generation: TimelineGeneration,
        serial: u64,
    },
}

pub(super) const RELAY_RESTART_BASE_DELAY: Duration = Duration::from_millis(100);

pub(super) const RELAY_RESTART_MAX_DELAY: Duration = Duration::from_secs(5);

#[derive(Clone, Copy)]
struct RelayRestartSchedule {
    generation: TimelineGeneration,
    serial: u64,
    delay: Duration,
}

pub(super) struct RelayRestartBackoff {
    base: Duration,
    cap: Duration,
    attempts: u32,
    next_serial: u64,
    active: Option<(TimelineGeneration, u64)>,
}

impl RelayRestartBackoff {
    pub(super) fn new(base: Duration, cap: Duration) -> Self {
        Self {
            base,
            cap,
            attempts: 0,
            next_serial: 0,
            active: None,
        }
    }

    fn schedule(&mut self, generation: TimelineGeneration) -> RelayRestartSchedule {
        self.next_serial = self.next_serial.wrapping_add(1);
        let factor = 1_u32.checked_shl(self.attempts.min(30)).unwrap_or(u32::MAX);
        let delay = self.base.saturating_mul(factor).min(self.cap);
        self.attempts = self.attempts.saturating_add(1);
        self.active = Some((generation, self.next_serial));
        RelayRestartSchedule {
            generation,
            serial: self.next_serial,
            delay,
        }
    }

    fn accept_due(&mut self, generation: TimelineGeneration, serial: u64) -> bool {
        if self.active != Some((generation, serial)) {
            return false;
        }
        self.active = None;
        true
    }

    pub(super) fn reset_after_live_batch(&mut self) {
        self.attempts = 0;
        self.active = None;
    }
}

fn spawn_relay_restart_timer(
    control_tx: mpsc::Sender<TimelineRelayControl>,
    schedule: RelayRestartSchedule,
    delay: impl std::future::Future<Output = ()> + Send + 'static,
) -> executor::JoinHandle<()> {
    executor::spawn(async move {
        delay.await;
        let _ = control_tx
            .send(TimelineRelayControl::RestartDue {
                generation: schedule.generation,
                serial: schedule.serial,
            })
            .await;
    })
}

pub(super) struct TimelineRelayBatch {
    pub(super) generation: TimelineGeneration,
    pub(super) diffs: Vec<eyeball_im::VectorDiff<Arc<SdkTimelineItem>>>,
    pub(super) thread_attention_provenance: ThreadAttentionBatchProvenance,
    pub(super) gap_repair_projections: BTreeSet<CausalProjectionId>,
}

impl TimelineRelayBatch {
    pub(super) fn retain_gap_repair_projections_for_actor(&mut self, actor_generation: u64) {
        self.gap_repair_projections
            .retain(|projection| projection.actor_generation == actor_generation);
    }
}

/// Incremental evidence of undecryptable SDK items in the room window (#2795).
///
/// Updates follow the diff stream by event identity. A removal/truncate cannot
/// name the removed event without the SDK list, so it requests a rebuild only
/// while some UTD evidence exists; the common no-UTD diff batch never scans the
/// timeline. Resets and recovery snapshots rebuild from the authoritative list.
#[derive(Default)]
pub(super) struct HistoryUndecryptableEvidence {
    event_ids: HashSet<String>,
    untracked: bool,
    needs_rebuild: bool,
}

impl HistoryUndecryptableEvidence {
    fn observe_event(&mut self, event_id: Option<&str>, is_utd: bool) {
        match event_id {
            Some(event_id) => {
                if is_utd {
                    self.event_ids.insert(event_id.to_owned());
                } else {
                    self.event_ids.remove(event_id);
                }
            }
            None if is_utd => self.untracked = true,
            None => {}
        }
    }

    fn observe_item(&mut self, item: &SdkTimelineItem) {
        let Some(event) = item.as_event() else {
            return;
        };
        let is_utd = event.content().as_unable_to_decrypt().is_some();
        self.observe_event(event.event_id().map(|id| id.as_str()), is_utd);
    }

    fn observe_removal(&mut self) {
        if !self.event_ids.is_empty() || self.untracked {
            self.needs_rebuild = true;
        }
    }

    pub(super) fn rebuild_from_items<'a>(
        &mut self,
        items: impl IntoIterator<Item = &'a Arc<SdkTimelineItem>>,
    ) {
        self.event_ids.clear();
        self.untracked = false;
        self.needs_rebuild = false;
        for item in items {
            self.observe_item(item);
        }
    }

    pub(super) fn observe_diff(&mut self, diff: &eyeball_im::VectorDiff<Arc<SdkTimelineItem>>) {
        match diff {
            eyeball_im::VectorDiff::PushFront { value }
            | eyeball_im::VectorDiff::PushBack { value }
            | eyeball_im::VectorDiff::Insert { value, .. }
            | eyeball_im::VectorDiff::Set { value, .. } => self.observe_item(value),
            eyeball_im::VectorDiff::Append { values } => {
                for value in values {
                    self.observe_item(value);
                }
            }
            eyeball_im::VectorDiff::Reset { values } => {
                self.event_ids.clear();
                self.untracked = false;
                self.needs_rebuild = false;
                for value in values {
                    self.observe_item(value);
                }
            }
            eyeball_im::VectorDiff::Clear => {
                self.event_ids.clear();
                self.untracked = false;
                self.needs_rebuild = false;
            }
            eyeball_im::VectorDiff::Remove { .. }
            | eyeball_im::VectorDiff::Truncate { .. }
            | eyeball_im::VectorDiff::PopFront
            | eyeball_im::VectorDiff::PopBack => self.observe_removal(),
        }
    }

    pub(super) fn has_utd(&self) -> bool {
        self.untracked || !self.event_ids.is_empty()
    }

    pub(super) fn needs_rebuild(&self) -> bool {
        self.needs_rebuild
    }
}

/// Decide whether the room timeline can report a history-decryption observation.
///
/// Any visible UTD event immediately opens/keeps the recovery window (`Some(true)`).
/// Closing the window (`Some(false)`) requires continuity proven `Complete` with no
/// pending live-edge gap work, so a gapped live edge never closes an active episode
/// before older encrypted history behind the gap is inspected. If an older gap
/// remains permanently unrepaired (`NoProgress`, `UnsupportedAnchor`, or
/// `budget_exhausted`), `Recovery::prune` bounds the window by the 30-day episode
/// lifetime (`REQUEST_LIFETIME`) rather than retrying indefinitely.
pub(super) fn history_decryption_observation(
    has_utd: bool,
    continuity: koushi_sdk::MatrixTimelineContinuity,
    live_edge_gap_work_pending: bool,
) -> Option<bool> {
    if has_utd {
        Some(true)
    } else if continuity == koushi_sdk::MatrixTimelineContinuity::Complete
        && !live_edge_gap_work_pending
    {
        Some(false)
    } else {
        None
    }
}

impl TimelineActor {
    pub(super) async fn handle_relay_control(&mut self, control: TimelineRelayControl) {
        match control {
            TimelineRelayControl::Overflow { generation } => {
                self.handle_relay_overflow(generation, TimelineResyncReason::QueueOverflow)
                    .await;
            }
            TimelineRelayControl::StreamEnded { generation } => {
                self.schedule_relay_restart(generation);
            }
            TimelineRelayControl::RestartDue { generation, serial } => {
                if accept_relay_generation(self.generation, generation)
                    && self.relay_restart_backoff.accept_due(generation, serial)
                {
                    self.relay_restart_task = None;
                    self.handle_relay_overflow(
                        generation,
                        TimelineResyncReason::SubscriptionRestarted,
                    )
                    .await;
                }
            }
        }
    }
    fn schedule_relay_restart(&mut self, generation: TimelineGeneration) {
        if !accept_relay_generation(self.generation, generation) {
            return;
        }
        if let Some(task) = self.relay_task.take() {
            task.abort();
        }
        self.relay_data_rx = None;
        if let Some(task) = self.relay_restart_task.take() {
            task.abort();
        }
        let schedule = self.relay_restart_backoff.schedule(generation);
        let control_tx = self.relay_control_tx.clone();
        self.relay_restart_task = Some(spawn_relay_restart_timer(
            control_tx,
            schedule,
            executor::sleep(schedule.delay),
        ));
    }
    pub(super) async fn report_history_decryption(&mut self) {
        let Some(tx) = &self.history_recovery else {
            return;
        };
        if !matches!(
            self.key.kind,
            koushi_protocol::ids::TimelineKind::Room { .. }
        ) {
            return;
        }
        if self.history_undecryptable_evidence.needs_rebuild() {
            let items = self.timeline.items().await;
            self.history_undecryptable_evidence
                .rebuild_from_items(items.iter());
        }
        let has_utd = self.history_undecryptable_evidence.has_utd();
        let Some(unresolved) = history_decryption_observation(
            has_utd,
            self.gap_repair.continuity(),
            self.has_pending_live_edge_gap_work(),
        ) else {
            return;
        };
        let _ = tx
            .send(crate::room::RoomMessage::HistoryUndecryptableObserved {
                room_id: self.key.room_id().to_owned(),
                unresolved,
            })
            .await;
    }

    pub(super) async fn handle_diff_batch(
        &mut self,
        diffs: Vec<eyeball_im::VectorDiff<Arc<SdkTimelineItem>>>,
        thread_attention_provenance: ThreadAttentionBatchProvenance,
        gap_repair_projections: BTreeSet<CausalProjectionId>,
    ) {
        if diffs.is_empty() {
            return;
        }
        // Any non-empty room diff batch can arrive before the matching
        // `RoomSubscriptionCheckpoint` (for example, a sync batch that appends a
        // live-edge event alongside an inserted gap). Invalidate cached
        // continuity so `report_history_decryption()` never emits a premature
        // `unresolved=false` from a stale `Complete` snapshot; post-diff gap
        // inspection re-establishes `Complete` (and emits `unresolved=false`)
        // once the event cache is verified healthy.
        //
        // #2713: a batch that brings no event, such as one that unloads old
        // history, cannot open a gap.
        if matches!(self.key.kind, TimelineKind::Room { .. })
            && diffs.iter().any(sdk_diff_can_change_continuity)
        {
            self.gap_repair.invalidate_continuity();
        }
        for diff in &diffs {
            self.history_undecryptable_evidence.observe_diff(diff);
        }
        self.report_history_decryption().await;
        // #478: start/join standard-only recovery for genuine missing-session
        // UTDs appearing in this batch.
        for diff in &diffs {
            let item = match diff {
                eyeball_im::VectorDiff::PushFront { value }
                | eyeball_im::VectorDiff::PushBack { value }
                | eyeball_im::VectorDiff::Insert { value, .. }
                | eyeball_im::VectorDiff::Set { value, .. } => value,
                _ => continue,
            };
            let Some(event) = item.as_event() else {
                continue;
            };
            let content = event.content();
            let Some(utd) = content.as_unable_to_decrypt() else {
                continue;
            };
            let EncryptedMessage::MegolmV1AesSha2 {
                session_id, cause, ..
            } = utd
            else {
                continue;
            };
            // Only genuine missing-session UTDs are eligible for automatic
            // standard recovery; identity/trust/policy causes use their
            // existing typed handling.
            use matrix_sdk_base::crypto::types::events::UtdCause;
            let eligible = matches!(
                cause,
                UtdCause::Unknown | UtdCause::HistoricalMessageAndBackupIsDisabled
            );
            if eligible {
                self.ensure_room_key_recovery(session_id);
            }
        }
        // Issue #460: a decrypted replacement for an event with a pending
        // key-request state settles the presentation as recovered (late keys
        // included, after the operational timeout). Scans every batch value
        // shape (singleton, Reset, Append) so a late decrypt delivered as a
        // full reset or append still settles an already-timed-out request.
        for diff in &diffs {
            let values: Vec<&Arc<SdkTimelineItem>> = match diff {
                eyeball_im::VectorDiff::PushFront { value } => vec![value],
                eyeball_im::VectorDiff::PushBack { value } => vec![value],
                eyeball_im::VectorDiff::Insert { value, .. } => vec![value],
                eyeball_im::VectorDiff::Set { value, .. } => vec![value],
                eyeball_im::VectorDiff::Reset { values } => values.iter().collect(),
                eyeball_im::VectorDiff::Append { values } => values.iter().collect(),
                _ => continue,
            };
            for item in values {
                let Some(event) = item.as_event() else {
                    continue;
                };
                let Some(event_id) = event.event_id() else {
                    continue;
                };
                let event_id = event_id.to_string();
                if !self.key_request_states.contains_key(&event_id) {
                    continue;
                }
                if event.content().is_unable_to_decrypt() {
                    continue;
                }
                let mut recovered = false;
                if let Some(state) = self.key_request_states.get_mut(&event_id) {
                    // Terminal send failure is not regressed by a late key.
                    if state.stage != "decryption_recovered" && state.stage != "send_failed" {
                        state.stage = "decryption_recovered";
                        recovered = true;
                    }
                }
                // Issue #460: a late recovery after the operational timeout is
                // published as the correlated Room event (the diff updates the
                // DTO, but only this event carries the request_id). The active
                // settlement path publishes for the current operation, so skip
                // it here to avoid a duplicate publication.
                if recovered
                    && decrypt_retry_settlement_operation(
                        &self.decrypt_retry,
                        self.actor_generation,
                        &event_id,
                    )
                    .is_none()
                {
                    if let Some((_, task)) = self.decrypt_retry_network_tasks.remove(&event_id) {
                        task.abort();
                    }
                    if let Some(state) = self.key_request_states.get(&event_id) {
                        self.publish_key_request_state(&event_id, state);
                    }
                }
            }
        }
        let decrypt_retry_resolution = self.decrypt_retry.pending.as_ref().and_then(|pending| {
            diffs.iter().find_map(|diff| {
                decrypt_retry_settlement_operation(
                    &self.decrypt_retry,
                    self.actor_generation,
                    &pending.event_id,
                )
                .zip(decrypt_retry_diff_settlement(diff, &pending.event_id))
            })
        });
        // Issue #460: settle BEFORE the conversion below so the emitted batch
        // carries the settled request state (withheld/decryption_recovered) in
        // the same diff the UI applies — otherwise a static timeline would
        // never learn the outcome.
        if let Some((operation, result)) = decrypt_retry_resolution {
            self.settle_decrypt_retry(operation, result);
        }
        let sdk_diffs = diffs;
        // #2286: the members whose room profile content changed in this batch.
        let profile_change_user_ids = profile_change_member_user_ids(&sdk_diffs);
        // Issue #460: automatic one-shot key requests for Thread timelines.
        // Admission is Rust-owned (the automatic guard in
        // handle_request_room_key refuses repeats for events that already
        // have a request state), so React only renders the resulting state.
        if matches!(self.key.kind, TimelineKind::Thread { .. }) {
            let mut auto_request_event_ids: Vec<String> = Vec::new();
            for diff in &sdk_diffs {
                let values: Vec<&Arc<SdkTimelineItem>> = match diff {
                    eyeball_im::VectorDiff::PushFront { value } => vec![value],
                    eyeball_im::VectorDiff::PushBack { value } => vec![value],
                    eyeball_im::VectorDiff::Insert { value, .. } => vec![value],
                    eyeball_im::VectorDiff::Set { value, .. } => vec![value],
                    eyeball_im::VectorDiff::Reset { values } => values.iter().collect(),
                    eyeball_im::VectorDiff::Append { values } => values.iter().collect(),
                    _ => Vec::new(),
                };
                for value in values {
                    let Some(event_id) = thread_auto_requestable_event_id(value) else {
                        continue;
                    };
                    if self.key_request_states.contains_key(&event_id) {
                        continue;
                    }
                    auto_request_event_ids.push(event_id);
                }
            }
            // Dispatched through the helper so mailbox-full candidates are
            // retained and retried on the next loop iteration instead of
            // being silently lost.
            self.dispatch_auto_key_requests(auto_request_event_ids);
        }
        let has_historical_gap_repair_projection = gap_repair_projections
            .iter()
            .any(|projection| projection.operation.domain == CausalProjectionDomain::HistoricalGap);
        let has_live_tail_projection = gap_repair_projections
            .iter()
            .any(|projection| projection.operation.domain == CausalProjectionDomain::LiveTail);

        // #1846: rows carry the SDK's own report only; the rendered send state is
        // derived at the publish boundary from `self.send_statuses`.
        let mut core_diffs = sdk_vector_diffs_to_timeline_diffs(
            &sdk_diffs,
            self.navigation_items.len(),
            &self.key,
            self.own_user_id.as_deref(),
            Some(&self.key_request_states),
            Some(&self.withheld_codes),
        );
        for diff in &mut core_diffs {
            apply_timeline_item_visibility_to_diff(
                diff,
                self.hide_redacted,
                &self.ignored_user_ids,
                self.show_room_and_member_changes,
            );
        }
        let mut batch_media_sources = std::collections::HashMap::new();
        let mut batch_media_descriptors = std::collections::HashMap::new();
        for diff in &sdk_diffs {
            super::media::apply_sdk_reply_quote_media_diff(
                &mut batch_media_sources,
                &mut batch_media_descriptors,
                diff,
            );
        }
        let batch = self.overlay_reply_quotes_on_batch(
            &mut core_diffs,
            &batch_media_sources,
            &batch_media_descriptors,
        );
        self.apply_reply_quote_refreshes(batch.refreshes).await;
        let link_preview_context = self.link_preview_policy.for_room(self.key.room_id());
        for diff in &mut core_diffs {
            match diff {
                TimelineDiff::Reset { items } => {
                    for item in items {
                        apply_link_previews_to_item(
                            item,
                            self.key.room_id(),
                            &link_preview_context,
                            &self.session,
                        )
                        .await;
                    }
                }
                TimelineDiff::PushFront { item }
                | TimelineDiff::PushBack { item }
                | TimelineDiff::Insert { item, .. }
                | TimelineDiff::Set { item, .. } => {
                    apply_link_previews_to_item(
                        item,
                        self.key.room_id(),
                        &link_preview_context,
                        &self.session,
                    )
                    .await;
                }
                _ => {}
            }
        }
        // A local timeline diff can overtake the manager's actor refresh after
        // SDK binding. Prepare the display inputs without mutating the stable
        // coordinator: known SDK ids atomically replace their client fallback;
        // while a registration is still unbound, hide the overtaking SDK row
        // for this batch and keep the already-visible client fallback.
        let incoming_items = core_diffs
            .iter()
            .flat_map(|diff| match diff {
                TimelineDiff::PushFront { item }
                | TimelineDiff::PushBack { item }
                | TimelineDiff::Insert { item, .. }
                | TimelineDiff::Set { item, .. } => vec![item],
                TimelineDiff::Reset { items } => items.iter().collect(),
                _ => Vec::new(),
            })
            .collect::<Vec<_>>();
        let incoming_transaction_ids = incoming_items
            .iter()
            .filter_map(|item| match &item.id {
                koushi_protocol::event::TimelineItemId::Transaction { transaction_id } => {
                    Some(transaction_id.clone())
                }
                _ => None,
            })
            .collect::<std::collections::HashSet<_>>();
        if !incoming_transaction_ids.is_empty() {
            let (mut pending_items, suppressed) = {
                let coordinator = self
                    .send_completion
                    .lock()
                    .expect("send completion coordinator lock must not be poisoned");
                let projections = coordinator.projections_for_key(&self.key);
                pending_display_inputs_for_incoming_transactions(
                    &projections,
                    &incoming_transaction_ids,
                    coordinator.settled_transaction_ids(
                        self.key.room_id(),
                        &super::outbound_send::canonical_event_ids(
                            self.navigation_items
                                .iter()
                                .chain(incoming_items.iter().copied()),
                        ),
                    ),
                )
            };
            self.overlay_reply_quotes_on_pending(&mut pending_items, &batch.originals);
            self.display_projection
                .set_pending_inputs(pending_items, suppressed);
        }

        let receipt_changes = self.receipt_endpoints.apply_batch(&sdk_diffs);
        let receipts_action = self.live_receipts_from_endpoints(receipt_changes);
        let search_messages = sdk_diffs
            .iter()
            .flat_map(|diff| self.search_index_messages_for_diff(diff))
            .collect::<Vec<_>>();
        // Reserve the sole canonical Activity replacement before entering the
        // generation commit. The permit and lease remain live through the
        // timeline publication and the full-room replacement.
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
        // Seed the accepted newer SDK summary before overlaying the existing
        // service value. Holding this lease makes the shared service mutation
        // and emitted batch one replacement-fenced commit; no await occurs.
        let Some(thread_summary_commit_lease) = self
            .timeline_actor_generations
            .try_acquire(&self.key, self.actor_generation)
        else {
            return;
        };
        // #2701: only the rows this batch changes are compared below; copying
        // the whole history twice per batch made every small update cost it.
        let previous_len = self.navigation_items.len();
        let raw_delta = BatchDelta::new(previous_len, &core_diffs);
        let replaced_items = raw_delta.copy_replaced(&self.navigation_items);
        let position_index_unchanged = super::actor::timeline_position_index_unchanged(
            &core_diffs,
            &replaced_items,
            raw_delta.added(),
        );
        // #2713: an unloaded row has not changed, and must not be handled as if
        // it had been removed from the room.
        let evicted = if matches!(self.key.kind, TimelineKind::Room { .. }) {
            super::history_cap::evicted_event_ids(&core_diffs, &replaced_items, raw_delta.added())
        } else {
            Default::default()
        };
        let (evicted_items, replaced_items) =
            replaced_items.into_iter().partition::<Vec<_>, _>(|item| {
                timeline_item_event_id(item).is_some_and(|event_id| evicted.contains(event_id))
            });
        // #2267: a batch can hide a row (a redaction while "Hide deleted
        // messages" is on, a message from an ignored sender) without changing
        // any receipt endpoint, so the endpoint batch below republishes
        // nothing. Record the rows whose visibility changed; once the batch is
        // committed their readers are re-keyed exactly as a policy pass does it.
        // `self.display_projection` is still the pre-batch projection here, so
        // it names the row a reader is being moved off.
        let receipt_row_rekeys = receipt_row_rekeys_for_visibility_change(
            &replaced_items,
            raw_delta.added(),
            &self.display_projection,
        );
        let mut thread_summary_affected_roots =
            thread_summary_affected_root_event_ids(&self.key, &replaced_items, raw_delta.added());
        let reacted_thread_roots = if matches!(self.key.kind, TimelineKind::Room { .. }) {
            thread_root_reaction_change_event_ids(&replaced_items, raw_delta.added())
        } else {
            Vec::new()
        };
        for diff in &core_diffs {
            seed_thread_summary_diff(&self.thread_root_projection_service, &self.key, diff);
        }
        for diff in &mut core_diffs {
            overlay_thread_summary_diff(&self.thread_root_projection_service, &self.key, diff);
            // #2080: a thread timeline's root row reads the room's reaction
            // groups, so the same event id cannot show two counts.
            overlay_thread_root_reactions_diff(
                &self.thread_root_projection_service,
                &self.key,
                diff,
            );
        }
        // #2080: a reaction on a thread root reaches the room cache only, so a
        // thread pane that is open would keep the count it saw when it opened.
        // The room actor owns the root row, so it wakes the matching thread
        // actors instead of leaving them to the next unrelated activity.
        for root_event_id in reacted_thread_roots {
            let _ = self
                .manager_tx
                .try_send(TimelineMessage::ThreadRootReactionsChanged {
                    account_key: self.key.account_key.clone(),
                    room_id: self.key.room_id().to_owned(),
                    root_event_id,
                });
        }
        let display_context =
            DisplayProjectionContext::for_timeline(&self.key.kind, &self.viewport_observation)
                .with_send_states(&self.send_statuses)
                .with_own_avatar(
                    self.own_user_id.as_ref().map(|user_id| user_id.as_str()),
                    self.own_avatar_mxc_uri.as_deref(),
                )
                .with_thread_roots(
                    self.thread_root_projection_service
                        .lock()
                        .expect("thread-root projection service lock must not be poisoned")
                        .display_data_for_room(self.key.room_id()),
                );
        trace_timeline_diffs("diff_batch", &self.key, &core_diffs);

        let Some((emitted, emitted_batch_id)) = commit_sdk_batch_for_generation(
            &self.timeline_actor_generations,
            &self.key,
            self.actor_generation,
            &mut self.navigation_items,
            &mut self.display_projection,
            &core_diffs,
            &display_context,
            |projection_lease, projected_batch, navigation_items, display_projection| {
                // State and synchronous batch-derived publications share this
                // one generation lease; a stale actor commits neither half.
                if !position_index_unchanged {
                    self.position_tx
                        .send_replace(Arc::new(TimelinePositionIndex::from_items(
                            self.actor_generation,
                            self.generation,
                            navigation_items,
                        )));
                }
                self.diff_batch_seq = self.diff_batch_seq.wrapping_add(1);
                for diff in &sdk_diffs {
                    Self::apply_sdk_media_cache_diff(&mut self.media_sources, diff);
                }
                if sdk_diffs
                    .iter()
                    .any(super::media::sdk_media_diff_removes_items)
                {
                    // SDK removal diffs do not name the removed events; the
                    // committed window is the authoritative resident set.
                    let resident =
                        super::outbound_send::canonical_event_ids(navigation_items.iter());
                    super::media::retain_resident_media_sources(
                        &mut self.media_sources,
                        &resident,
                        &self.media_downloads_in_progress,
                    );
                }
                let emitted_batch_id = self.next_batch_id;
                record_thread_projection(
                    &self.key,
                    self.actor_generation,
                    self.generation,
                    emitted_batch_id,
                    sdk_diffs.len(),
                    projected_batch.display_diffs.len(),
                    display_projection.display_items().len(),
                );
                let display_diffs = projected_batch.display_diffs;
                let mut events = vec![TimelineEvent::ItemsUpdated {
                    key: self.key.clone(),
                    generation: self.generation,
                    batch_id: emitted_batch_id,
                    diffs: display_diffs,
                }];
                // #1676: the batch that commits the final row carries the
                // live-tail report under the same lease, right after it.
                if let Some(tail) = self.focused_live_tail.commit(navigation_items) {
                    events.push(super::focused_live_tail::live_tail_event(
                        &self.key,
                        self.actor_generation,
                        self.generation,
                        tail,
                    ));
                }
                super::navigation::emit_timeline_events_with_lease(
                    &self.event_tx,
                    projection_lease,
                    events,
                );
                self.next_batch_id = TimelineBatchId(emitted_batch_id.0 + 1);
                let emitted = true;
                (emitted, emitted_batch_id)
            },
        ) else {
            drop(thread_summary_commit_lease);
            drop(activity_commit_lease);
            drop(activity_permit);
            return;
        };
        drop(thread_summary_commit_lease);
        let committed_added = BatchDelta::new(previous_len, &core_diffs);
        self.thread_activity_index.apply_batch(
            evicted_items.iter().chain(replaced_items.iter()),
            committed_added.added(),
        );
        self.quote_dependency_index.apply_batch(
            evicted_items.iter().chain(replaced_items.iter()),
            committed_added.added(),
        );
        self.follow_evicted_rows(&core_diffs, &evicted_items, &replaced_items, previous_len);
        // #2545 stage 5: a quote kept for a consumed interim registration
        // leaves with the last resident row quoting it.
        self.sweep_reply_quotes_after_projection().await;
        // #1259: the batch committed; if a root's room-side summary changed, read the
        // SDK thread cache for it and repaint the chip dot. Bounded to changed roots.
        // A repainted root is a changed root too, although no diff names it.
        thread_summary_affected_roots.extend(self.refresh_thread_unread_counts(false).await);
        if matches!(self.key.kind, TimelineKind::Room { .. })
            && sdk_diffs
                .iter()
                .any(|diff| matches!(diff, eyeball_im::VectorDiff::Clear))
        {
            self.cache_reset_refill_pending = true;
        }

        // Reconcile only after the generation-fenced canonical batch committed.
        // A replaced actor must not retire manager-owned fallback state.
        let mut reconciled_pending = false;
        {
            let mut coordinator = self
                .send_completion
                .lock()
                .expect("send completion coordinator lock must not be poisoned");
            let mut reconcile_item = |item: &koushi_protocol::event::TimelineItem| match &item.id {
                koushi_protocol::event::TimelineItemId::Transaction { transaction_id } => {
                    reconciled_pending |= coordinator
                        .reconcile_canonical_local_echo(self.key.room_id(), transaction_id)
                        .is_some();
                }
                koushi_protocol::event::TimelineItemId::Event { event_id } => {
                    reconciled_pending |= coordinator
                        .reconcile_remote_event(self.key.room_id(), event_id)
                        .is_some();
                }
                koushi_protocol::event::TimelineItemId::Synthetic { .. } => {}
            };
            for diff in &core_diffs {
                match diff {
                    TimelineDiff::PushFront { item }
                    | TimelineDiff::PushBack { item }
                    | TimelineDiff::Insert { item, .. }
                    | TimelineDiff::Set { item, .. } => reconcile_item(item),
                    TimelineDiff::Reset { items } => {
                        for item in items {
                            reconcile_item(item);
                        }
                    }
                    _ => {}
                }
            }
        }
        if reconciled_pending {
            self.pending_send_projections = self
                .send_completion
                .lock()
                .expect("send completion coordinator lock must not be poisoned")
                .projections_for_key(&self.key);
            let mut pending_items = self
                .pending_send_projections
                .iter()
                .map(|projection| projection.item.clone())
                .collect::<Vec<_>>();
            self.overlay_reply_quotes_on_pending(&mut pending_items, &batch.originals);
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
            suppressed.extend(
                self.send_completion
                    .lock()
                    .expect("send completion coordinator lock must not be poisoned")
                    .settled_transaction_ids(
                        self.key.room_id(),
                        &super::outbound_send::canonical_event_ids(&self.navigation_items),
                    ),
            );
            self.display_projection
                .set_pending_inputs(pending_items, suppressed);
        }

        thread_summary_affected_roots.extend(thread_summary_affected_root_event_ids(
            &self.key,
            &replaced_items,
            BatchDelta::new(previous_len, &core_diffs).added(),
        ));

        // The permit is given back unused when the batch changed nothing that
        // Activity shows.
        if let Some(index) = &mut self.canonical_activity_index {
            let delta = index.apply_batch(
                evicted_items.iter().chain(replaced_items.iter()),
                BatchDelta::new(previous_len, &core_diffs).added(),
                &self.navigation_items,
                &self.position_tx.borrow().ranks,
                &mut self.preview_cache,
            );
            if let Some(activity_permit) = activity_permit
                && let Some(action) = index.change_action(delta)
            {
                activity_permit.send(vec![action]);
            }
        }
        drop(activity_commit_lease);
        self.publish_sender_device_window();

        if emitted
            && matches!(self.key.kind, TimelineKind::Thread { .. })
            && !self
                .publish_thread_summary_window_observations(
                    &replaced_items,
                    BatchDelta::new(previous_len, &core_diffs).added(),
                )
                .await
        {
            return;
        }

        if !receipt_row_rekeys.is_empty()
            && !self.republish_row_receipts_for(&receipt_row_rekeys).await
        {
            return;
        }

        if let Some((room_id, changed_event_ids)) = receipts_action {
            let summaries = compact_receipt_summaries_by_row(
                &self.display_projection,
                &self.receipt_endpoints,
                changed_event_ids,
                self.own_user_id.as_deref(),
                &self.ignored_user_ids,
            );
            if !emit_compact_receipt_summary_actions(
                self.session.as_ref(),
                &self.action_tx,
                &self.timeline_actor_generations,
                &self.key,
                self.actor_generation,
                &room_id,
                &self.ignored_user_ids,
                summaries,
                ReceiptObservationTarget::Live {
                    scope: super::item_projection::receipt_scope_for_timeline_kind(&self.key.kind),
                    scoped_event_ids: Vec::new(),
                },
            )
            .await
            {
                return;
            }
        }

        // #2286: a member's rename or new avatar is published here as a profile
        // notice, but the room profile rows a reader label resolves against were
        // only refreshed when a receipt was observed. Republish the changed
        // members from the local store, so the reader list and the row tooltip
        // carry the new name while the room stays open and quiet.
        if !self
            .republish_changed_member_profiles(profile_change_user_ids)
            .await
        {
            return;
        }

        if !self.emit_search_messages_reliable(search_messages).await {
            return;
        }

        let Some(continuation_lease) = self
            .timeline_actor_generations
            .try_acquire(&self.key, self.actor_generation)
        else {
            return;
        };
        let live_edge_target_changed = matches!(self.key.kind, TimelineKind::Room { .. })
            && !has_historical_gap_repair_projection
            && self
                .gap_repair
                .observe_live_edge_target(rendered_live_edge_target(&self.navigation_items));
        let thread_attention_action = self.thread_attention.reconcile_batch(
            &self.key,
            &self.navigation_items,
            self.own_user_id.as_ref().map(|user_id| user_id.as_str()),
            &thread_attention_provenance,
        );
        let thread_activity_action = thread_activity_observed_action_for_batch(
            &self.key,
            &self.navigation_items,
            &thread_attention_provenance,
        );
        // #1238 diagnostic (temporary): measure where an unopened thread's replies
        // stop being delivered, instead of inferring it from a room badge. Runs once
        // per room actor, for the first root the room window exposes.
        let thread_delivery_diagnostic = match &self.key.kind {
            TimelineKind::Room { room_id }
                if !self.thread_delivery_diagnosed && self.account_visibility.is_shown() =>
            {
                match room_thread_diagnostic_candidate(&self.navigation_items) {
                    Some((root_event_id, latest_reply_id)) => {
                        self.thread_delivery_diagnosed = true;
                        let capability_advertised = self
                            .session
                            .client()
                            .enabled_thread_subscriptions()
                            .await
                            .unwrap_or(false);
                        let mut subscribe_attempted = false;
                        let mut subscribe_succeeded = None;
                        if let Some(room) = matrix_sdk::ruma::RoomId::parse(room_id.as_str())
                            .ok()
                            .and_then(|room_id| self.session.client().get_room(&room_id))
                            && let Ok(root) =
                                matrix_sdk::ruma::EventId::parse(root_event_id.as_str())
                            && let Ok(latest) =
                                matrix_sdk::ruma::EventId::parse(latest_reply_id.as_str())
                        {
                            subscribe_attempted = true;
                            subscribe_succeeded = Some(
                                room.subscribe_thread_if_needed(&root, Some(latest))
                                    .await
                                    .is_ok(),
                            );
                        }
                        let (thread_cache_read, counts) =
                            sdk_thread_cache_counts(&self.session, room_id, &root_event_id).await;
                        Some(koushi_state::ThreadDeliveryDiagnostic {
                            capability_advertised: Some(capability_advertised),
                            subscribe_attempted,
                            subscribe_succeeded,
                            thread_cache_read,
                            thread_cache_unread: counts.0,
                            thread_cache_notifications: counts.1,
                            thread_cache_mentions: counts.2,
                        })
                    }
                    None => None,
                }
            }
            _ => None,
        };
        self.republish_reply_quote_dependents();
        self.maybe_hydrate_reply_quotes();
        drop(continuation_lease);

        if let Some(action) = thread_activity_action
            && !self.emit_action_reliable(action).await
        {
            return;
        }
        if let Some(diagnostic) = thread_delivery_diagnostic
            && !self
                .emit_action_reliable(koushi_state::AppAction::ThreadDeliveryDiagnosticRecorded {
                    diagnostic,
                })
                .await
        {
            return;
        }
        if let Some(action) = thread_attention_action {
            let snapshot = derive_timeline_navigation_snapshot(
                &self.key.kind,
                &self.navigation_items,
                self.fully_read_event_id.as_deref(),
                &self.viewport_observation,
                self.own_user_id.as_ref().map(|user_id| user_id.as_str()),
            );
            record_timeline_unread_consistency(
                "thread_attention_updated",
                &self.key,
                &self.navigation_items,
                self.display_projection.display_items(),
                self.last_navigation_snapshot.as_ref(),
                &snapshot,
                &self.thread_attention,
            );
            if !self.emit_action_reliable(action).await {
                return;
            }
        }
        self.emit_media_gallery_if_changed().await;
        let Some(post_media_lease) = self
            .timeline_actor_generations
            .try_acquire(&self.key, self.actor_generation)
        else {
            return;
        };
        let mut post_media_lease = Some(post_media_lease);

        let mut live_tail_completion_published = false;

        self.emit_navigation_if_changed();
        if emitted {
            let mut ready_gap_projection_batch = None;
            let mut live_tail_projection_ready = false;
            for projection in gap_repair_projections {
                let correlation = match projection.operation.domain {
                    CausalProjectionDomain::HistoricalGap => &self.gap_projection_correlation,
                    CausalProjectionDomain::LiveTail => &self.live_tail_projection_correlation,
                };
                let accepts = correlation.accepts(projection);
                let expected_projection_batch = correlation.expected_last_projection_batch;
                let observed_projection_count = correlation.observed_batches.len();
                record_timeline_gap_projection_boundary(
                    "actor_received",
                    if accepts {
                        "accepted"
                    } else {
                        "rejected_operation"
                    },
                    projection.actor_generation,
                    self.generation,
                    projection.operation,
                    Some(projection.projection_batch),
                    Some(emitted_batch_id),
                    expected_projection_batch,
                    observed_projection_count,
                );
                let observation = observe_causal_projection(
                    &mut self.gap_projection_correlation,
                    &mut self.live_tail_projection_correlation,
                    projection,
                    emitted_batch_id,
                );
                if observation.live_tail_batch_id.is_some() {
                    live_tail_projection_ready = true;
                }
                if ready_gap_projection_batch.is_none() {
                    ready_gap_projection_batch = observation.historical_gap_batch_id;
                }
            }
            drop(post_media_lease.take());
            if let Some(batch_id) = ready_gap_projection_batch {
                self.finish_pending_gap_projection(batch_id).await;
                if self
                    .timeline_actor_generations
                    .try_acquire(&self.key, self.actor_generation)
                    .is_none()
                {
                    return;
                }
            }
            if live_tail_projection_ready {
                live_tail_completion_published = self.finish_pending_live_tail_projection().await;
                if self
                    .timeline_actor_generations
                    .try_acquire(&self.key, self.actor_generation)
                    .is_none()
                {
                    return;
                }
            }
            self.maybe_hydrate_missing_thread_roots(Some(thread_summary_affected_roots))
                .await;
        } else {
            for projection in gap_repair_projections {
                let correlation = match projection.operation.domain {
                    CausalProjectionDomain::HistoricalGap => &self.gap_projection_correlation,
                    CausalProjectionDomain::LiveTail => &self.live_tail_projection_correlation,
                };
                record_timeline_gap_projection_boundary(
                    "actor_received",
                    "display_emit_rejected",
                    projection.actor_generation,
                    self.generation,
                    projection.operation,
                    Some(projection.projection_batch),
                    Some(emitted_batch_id),
                    correlation.expected_last_projection_batch,
                    correlation.observed_batches.len(),
                );
            }
        }
        drop(post_media_lease.take());
        if let Some(trigger) = post_diff_gap_inspection_trigger(
            has_live_tail_projection,
            live_tail_completion_published,
            live_edge_target_changed,
        ) {
            self.request_timeline_gap_inspection(trigger).await;
        }
    }
    fn prepare_authoritative_snapshot_reconciliation(
        &self,
        old_window_event_ids: &std::collections::BTreeSet<String>,
        items: &eyeball_im::Vector<Arc<SdkTimelineItem>>,
    ) -> PreparedAuthoritativeSnapshotReconciliation {
        let mut replacement_media_sources = HashMap::new();
        for item in items {
            cache_sdk_item_media_source(&mut replacement_media_sources, item);
        }
        let new_window_event_ids = items
            .iter()
            .filter_map(|item| match item.kind() {
                matrix_sdk_ui::timeline::TimelineItemKind::Event(event) => {
                    event.event_id().map(ToString::to_string)
                }
                matrix_sdk_ui::timeline::TimelineItemKind::Virtual(_) => None,
            })
            .collect::<std::collections::BTreeSet<_>>();
        let reconciliation =
            authoritative_window_reconciliation(old_window_event_ids, &new_window_event_ids);
        let receipt_observation =
            timeline_room_id(&self.key).map(|room_id| ReceiptObservationRequest {
                room_id,
                receipts_by_event: live_event_receipts_from_sdk_items(items.iter()),
                target: ReceiptObservationTarget::Authoritative {
                    scope: super::item_projection::receipt_scope_for_timeline_kind(&self.key.kind),
                    scoped_event_ids: reconciliation.scoped_event_ids.clone(),
                },
            });
        let mut search_messages = Vec::new();
        if self.search_index_tx.is_some() {
            search_messages.extend(authoritative_search_removals(&reconciliation));
            search_messages.extend(self.search_index_messages_for_diff(
                &eyeball_im::VectorDiff::Reset {
                    values: items.clone(),
                },
            ));
        }
        PreparedAuthoritativeSnapshotReconciliation {
            replacement_media_sources,
            receipt_observation,
            search_messages,
        }
    }
    pub(super) async fn handle_relay_overflow(
        &mut self,
        overflow_generation: TimelineGeneration,
        reason: TimelineResyncReason,
    ) {
        if !accept_relay_generation(self.generation, overflow_generation) {
            return;
        }
        // Avoid even tearing down a relay for an actor generation that has
        // already been replaced. The authoritative commit below reacquires
        // the lease after the SDK await and remains the final state fence.
        if self
            .timeline_actor_generations
            .try_acquire(&self.key, self.actor_generation)
            .is_none()
        {
            return;
        }
        if let Some(task) = self.relay_restart_task.take() {
            task.abort();
        }
        if let Some(task) = self.relay_task.take() {
            task.abort();
        }
        let timeline = self.timeline.clone();
        let Some(prepared) =
            prepare_relay_recovery(self.generation, overflow_generation, move || async move {
                koushi_timeline_subscribe(timeline).await
            })
            .await
        else {
            return;
        };
        let recovery_generation = prepared.generation;

        // 3. Acquire the authoritative snapshot and its matching replacement
        //    stream from one SDK subscription boundary.
        let current_items = prepared.snapshot;
        self.history_undecryptable_evidence
            .rebuild_from_items(current_items.iter());
        let snapshot_gap_repair_projections = current_items
            .iter()
            .filter_map(|item| {
                item.as_event()
                    .and_then(EventTimelineItem::gap_repair_projection)
            })
            .map(CausalProjectionId::decode_transport)
            .filter(|projection| {
                self.gap_projection_correlation.accepts(*projection)
                    || self.live_tail_projection_correlation.accepts(*projection)
            })
            .collect::<BTreeSet<_>>();
        let diff_stream = prepared.stream;
        let old_window_event_ids = self
            .navigation_items
            .iter()
            .filter_map(timeline_item_event_id)
            .map(str::to_owned)
            .collect::<std::collections::BTreeSet<_>>();
        let PreparedAuthoritativeSnapshotReconciliation {
            replacement_media_sources,
            receipt_observation,
            search_messages,
        } = self
            .prepare_authoritative_snapshot_reconciliation(&old_window_event_ids, &current_items);

        // 5. Emit fresh InitialItems for the new generation.
        let link_preview_context = self.link_preview_policy.for_room(self.key.room_id());
        let items: Vec<TimelineItem> = current_items
            .iter()
            .map(|item| {
                sdk_item_to_timeline_item_with_send_states(
                    &self.key,
                    item,
                    self.own_user_id.as_deref(),
                    Some(&self.room_key_recovery),
                    Some(&self.key_request_states),
                    Some(&self.withheld_codes),
                )
            })
            .map(|mut item| {
                apply_timeline_item_visibility(
                    &mut item,
                    self.hide_redacted,
                    &self.ignored_user_ids,
                    self.show_room_and_member_changes,
                );
                item
            })
            .collect();
        let mut items = items;
        for item in &mut items {
            apply_link_previews_to_item(
                &mut *item,
                self.key.room_id(),
                &link_preview_context,
                &self.session,
            )
            .await;
        }
        trace_timeline_items("overflow_initial", &self.key, &items);
        let recovery_position_index = Arc::new(TimelinePositionIndex::from_items(
            self.actor_generation,
            recovery_generation,
            &items,
        ));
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
        if !commit_authoritative_recovery_window(
            &mut self.navigation_items,
            &mut self.display_projection,
            &self.send_statuses,
            (
                self.own_user_id.as_ref().map(|user_id| user_id.as_str()),
                self.own_avatar_mxc_uri.as_deref(),
            ),
            &self.event_tx,
            &self.thread_root_projection_service,
            &self.viewport_observation,
            &self.timeline_actor_generations,
            &self.key,
            self.actor_generation,
            recovery_generation,
            reason,
            items,
            || {
                // Generation-local mirrors must become authoritative in the
                // same lease as ResyncRequired + InitialItems. A replacement
                // actor therefore sees all of this recovery or none of it.
                self.position_tx
                    .send_replace(Arc::clone(&recovery_position_index));
                self.generation = recovery_generation;
                self.receipt_endpoints =
                    super::receipt_endpoints::ReceiptEndpointMirror::new(current_items.iter());
                self.next_batch_id = TimelineBatchId(0);
                self.gap_repair.clear_projected_gaps();
                self.gap_repair.invalidate_continuity();
                replace_authoritative_cache(&mut self.media_sources, replacement_media_sources);
            },
        ) {
            drop(activity_commit_lease);
            drop(activity_permit);
            return;
        }
        self.preview_cache.clear();
        self.canonical_activity_index = CanonicalActivityIndex::from_items(
            &self.key,
            &self.navigation_items,
            &mut self.preview_cache,
        );
        if let Some(activity_permit) = activity_permit
            && let Some(index) = &self.canonical_activity_index
        {
            activity_permit.send(vec![index.window_action()]);
        }
        drop(activity_commit_lease);
        self.thread_activity_index =
            super::thread_projection::RoomThreadActivityIndex::from_items(&self.navigation_items);
        self.quote_dependency_index =
            super::reply_quote_hydration::QuoteDependencyIndex::from_items(&self.navigation_items);
        self.sweep_reply_quotes_after_projection().await;
        self.publish_sender_device_window();
        if let Some(receipt_observation) = receipt_observation
            && !emit_receipt_observation_actions(
                self.session.as_ref(),
                &self.action_tx,
                &self.timeline_actor_generations,
                &self.key,
                self.actor_generation,
                &receipt_observation.room_id,
                &self.ignored_user_ids,
                receipts_by_row(
                    &self.display_projection,
                    &self.receipt_endpoints,
                    receipt_observation.receipts_by_event,
                ),
                receipt_observation.target,
            )
            .await
        {
            return;
        }
        if !self.emit_search_messages_reliable(search_messages).await {
            return;
        }
        if let Some(replacement) = authoritative_media_gallery_replacement(
            &self.key,
            &self.media_gallery_items,
            self.media_browser_gallery_items(),
            self.media_gallery_published_pagination,
            &self.navigation_items,
        ) {
            if self.emit_action_reliable(replacement.action).await {
                self.media_gallery_items = replacement.items;
            } else {
                return;
            }
        }
        let Some(continuation_lease) = self
            .timeline_actor_generations
            .try_acquire(&self.key, self.actor_generation)
        else {
            return;
        };
        if let Some(action) = self.thread_attention.reconcile(
            &self.key,
            &self.navigation_items,
            self.own_user_id.as_ref().map(|user_id| user_id.as_str()),
            ThreadAttentionObservation::Replay,
        ) {
            drop(continuation_lease);
            if !self.emit_action_reliable(action).await {
                return;
            }
        } else {
            drop(continuation_lease);
        }
        if !snapshot_gap_repair_projections.is_empty() {
            let recovery_batch_id = self.next_batch_id;
            if self.emit_items_updated(Vec::new()) {
                let Some(projection_lease) = self
                    .timeline_actor_generations
                    .try_acquire(&self.key, self.actor_generation)
                else {
                    return;
                };
                let mut ready_gap_projection_batch = None;
                let mut live_tail_projection_ready = false;
                for projection in snapshot_gap_repair_projections {
                    let observation = observe_causal_projection(
                        &mut self.gap_projection_correlation,
                        &mut self.live_tail_projection_correlation,
                        projection,
                        recovery_batch_id,
                    );
                    ready_gap_projection_batch =
                        ready_gap_projection_batch.or(observation.historical_gap_batch_id);
                    live_tail_projection_ready |= observation.live_tail_batch_id.is_some();
                }
                drop(projection_lease);
                if let Some(batch_id) = ready_gap_projection_batch {
                    self.finish_pending_gap_projection(batch_id).await;
                }
                if live_tail_projection_ready && self.finish_pending_live_tail_projection().await {
                    self.request_timeline_gap_inspection(
                        TimelineGapRepairTrigger::LiveTailSnapshot,
                    )
                    .await;
                }
            }
        }
        if let Some((actor_generation, operation)) = self.gap_projection_correlation.operation {
            let trigger = self
                .pending_gap_projection
                .as_ref()
                .map_or(TimelineGapRepairTrigger::Automatic, |pending| {
                    pending.trigger
                });
            debug_assert_eq!(operation.domain, CausalProjectionDomain::HistoricalGap);
            self.release_gap_relay_settlement(actor_generation, operation.serial, trigger)
                .await;
            if self
                .timeline_actor_generations
                .try_acquire(&self.key, self.actor_generation)
                .is_none()
            {
                return;
            }
        }
        let Some(finalize_lease) = self
            .timeline_actor_generations
            .try_acquire(&self.key, self.actor_generation)
        else {
            return;
        };
        let (relay_data_tx, relay_data_rx) = mpsc::channel(256);
        self.relay_data_rx = Some(relay_data_rx);
        let initial_items: Vec<_> = self.timeline.items().await.iter().cloned().collect();
        self.relay_task = Some(executor::spawn(run_diff_relay(
            relay_data_tx,
            self.relay_control_tx.clone(),
            self.generation,
            self.actor_generation,
            diff_stream,
            initial_items,
        )));
        drop(finalize_lease);
    }
}

use koushi_sdk::MatrixClientSession;

/// #1238 diagnostic (temporary): the first root the room window exposes with a live
/// thread summary, as `(root event id, latest reply event id)`.
fn room_thread_diagnostic_candidate(
    items: &[koushi_protocol::event::TimelineItem],
) -> Option<(String, String)> {
    items.iter().find_map(|item| {
        if item.thread_root.is_some() {
            return None;
        }
        let koushi_protocol::event::TimelineItemId::Event { event_id } = &item.id else {
            return None;
        };
        let summary = item.thread_summary.as_ref()?;
        if summary.reply_count == 0 {
            return None;
        }
        Some((event_id.clone(), summary.latest_event_id.clone()?))
    })
}

/// #1238 diagnostic (temporary): read the SDK thread cache's own threaded receipts.
async fn sdk_thread_cache_counts(
    session: &MatrixClientSession,
    room_id: &str,
    root_event_id: &str,
) -> (bool, (u64, u64, u64)) {
    let Ok(room_id) = matrix_sdk::ruma::RoomId::parse(room_id) else {
        return (false, (0, 0, 0));
    };
    let Ok(root_event_id) = matrix_sdk::ruma::EventId::parse(root_event_id) else {
        return (false, (0, 0, 0));
    };
    let client = session.client();
    let Some(event_cache) = client.event_cache() else {
        return (false, (0, 0, 0));
    };
    let Ok((cache, _drop_handles)) = event_cache.thread(&room_id, &root_event_id).await else {
        return (false, (0, 0, 0));
    };
    let started = std::time::Instant::now();
    let result = cache.read_receipts().await;
    koushi_diagnostics::record_history_metric(
        koushi_diagnostics::HistoryOrigin::Receipts,
        koushi_diagnostics::HistoryMetric::ReceiptSnapshots,
        1,
    );
    koushi_diagnostics::record_history_metric(
        koushi_diagnostics::HistoryOrigin::Receipts,
        koushi_diagnostics::HistoryMetric::ElapsedMicros,
        started.elapsed().as_micros().min(u128::from(u64::MAX)) as u64,
    );
    match result {
        Ok(receipts) => (
            true,
            (
                receipts.num_unread,
                receipts.num_notifications,
                receipts.num_mentions,
            ),
        ),
        Err(_) => (false, (0, 0, 0)),
    }
}

pub(super) async fn koushi_timeline_subscribe(
    timeline: Arc<matrix_sdk_ui::Timeline>,
) -> (
    eyeball_im::Vector<Arc<SdkTimelineItem>>,
    impl futures_util::Stream<Item = Vec<eyeball_im::VectorDiff<Arc<SdkTimelineItem>>>> + Send + use<>,
) {
    use futures_util::{FutureExt, StreamExt};

    // Core owns display capacity; SDK presentation skip counts hidden rows.
    // The generator owns the Arc because the SDK raw stream borrows Timeline.
    let mut stream = Box::pin(async_stream::stream! {
        let (items, updates) = timeline.subscribe_filter_map(Some).await;
        yield vec![eyeball_im::VectorDiff::Reset { values: items }];
        let updates = updates.fuse();
        futures_util::pin_mut!(updates);
        while let Some(first) = updates.next().await {
            let mut batch = vec![first];
            while let Some(Some(diff)) = updates.next().now_or_never() {
                batch.push(diff);
            }
            yield batch;
        }
    });
    let Some(eyeball_im::VectorDiff::Reset { values }) =
        stream.next().await.and_then(|mut batch| batch.pop())
    else {
        unreachable!("the canonical subscription yields its snapshot first");
    };
    (values, stream)
}

pub(super) fn koushi_timeline_builder(
    room: &matrix_sdk::Room,
    focus: TimelineFocus,
) -> matrix_sdk_ui::timeline::TimelineBuilder {
    matrix_sdk_ui::timeline::TimelineBuilder::new(room)
        .with_focus(focus)
        // Koushi renders read receipts on message-like timeline rows. Tracking
        // state-event receipts widens the SDK event-cache ordering surface and
        // has triggered linked_chunk order assertions during post-verification
        // normal-sync startup.
        .track_read_marker_and_receipts(TimelineReadReceiptTracking::MessageLikeEvents)
}

pub(super) struct PreparedRelayRecovery<Snapshot, Stream> {
    generation: TimelineGeneration,
    snapshot: Snapshot,
    stream: Stream,
}

struct AuthoritativeWindowReconciliation {
    scoped_event_ids: Vec<String>,
    removed_event_ids: Vec<String>,
}

struct ReceiptObservationRequest {
    room_id: String,
    receipts_by_event: Vec<LiveEventReceipts>,
    target: ReceiptObservationTarget,
}

struct PreparedAuthoritativeSnapshotReconciliation {
    replacement_media_sources: HashMap<String, PrivateMediaEntry>,
    receipt_observation: Option<ReceiptObservationRequest>,
    search_messages: Vec<SearchIndexMessage>,
}

fn authoritative_window_reconciliation(
    old_event_ids: &std::collections::BTreeSet<String>,
    new_event_ids: &std::collections::BTreeSet<String>,
) -> AuthoritativeWindowReconciliation {
    AuthoritativeWindowReconciliation {
        scoped_event_ids: old_event_ids.union(new_event_ids).cloned().collect(),
        removed_event_ids: old_event_ids.difference(new_event_ids).cloned().collect(),
    }
}

fn authoritative_search_removals(
    reconciliation: &AuthoritativeWindowReconciliation,
) -> Vec<SearchIndexMessage> {
    reconciliation
        .removed_event_ids
        .iter()
        .cloned()
        .map(|event_id| SearchIndexMessage::Redact { event_id })
        .collect()
}

#[cfg(test)]
fn authoritative_receipts_action(
    room_id: &str,
    reconciliation: &AuthoritativeWindowReconciliation,
    receipts_by_event: Vec<LiveEventReceipts>,
) -> AppAction {
    AppAction::LiveRoomReceiptsWindowReconciled {
        room_id: room_id.to_owned(),
        scope: koushi_state::ReceiptScope::Main,
        scoped_event_ids: reconciliation.scoped_event_ids.clone(),
        receipts_by_event,
    }
}

fn replace_authoritative_cache<K, V>(cache: &mut HashMap<K, V>, replacement: HashMap<K, V>) {
    *cache = replacement;
}

async fn prepare_relay_recovery<Subscribe, SubscribeFuture, Snapshot, Stream>(
    current_generation: TimelineGeneration,
    overflow_generation: TimelineGeneration,
    subscribe: Subscribe,
) -> Option<PreparedRelayRecovery<Snapshot, Stream>>
where
    Subscribe: FnOnce() -> SubscribeFuture,
    SubscribeFuture: std::future::Future<Output = (Snapshot, Stream)>,
{
    if !accept_relay_generation(current_generation, overflow_generation) {
        return None;
    }
    let (snapshot, stream) = subscribe().await;
    Some(PreparedRelayRecovery {
        generation: TimelineGeneration(current_generation.0 + 1),
        snapshot,
        stream,
    })
}

fn accept_relay_generation(
    current_generation: TimelineGeneration,
    incoming_generation: TimelineGeneration,
) -> bool {
    current_generation == incoming_generation
}

pub(super) fn accepted_relay_batch<T>(
    current_generation: TimelineGeneration,
    incoming_generation: TimelineGeneration,
    batch: T,
) -> Option<T> {
    accept_relay_generation(current_generation, incoming_generation).then_some(batch)
}

#[expect(
    clippy::too_many_arguments,
    reason = "pre-existing internal signature; grouping its inputs is a separate refactor"
)]
pub(super) fn commit_authoritative_recovery_window<F>(
    navigation_items: &mut Vec<TimelineItem>,
    display_projection: &mut DisplayProjectionState,
    send_statuses: &HashMap<String, TimelineSendState>,
    own_avatar: (Option<&str>, Option<&str>),
    event_tx: &broadcast::Sender<CoreEvent>,
    thread_root_projection_service: &Arc<Mutex<ThreadRootProjectionService>>,
    viewport: &TimelineViewportObservation,
    timeline_actor_generations: &Arc<TimelineActorGenerationGate>,
    key: &TimelineKey,
    actor_generation: u64,
    generation: TimelineGeneration,
    reason: TimelineResyncReason,
    authoritative_items: Vec<TimelineItem>,
    commit_synchronous_candidates: F,
) -> bool
where
    F: FnOnce(),
{
    // #1851: the lease comes first. Seeding the shared thread-root service before
    // it would leave a rejected recovery's summaries behind in state that outlives
    // this actor, which is the one write a replacement cannot undo.
    let Some(lease) = timeline_actor_generations.try_acquire(key, actor_generation) else {
        return false;
    };
    for item in &authoritative_items {
        super::thread_projection::seed_thread_summary_item(
            thread_root_projection_service,
            key,
            item,
        );
    }
    let mut candidate_display = if matches!(key.kind, TimelineKind::Room { .. }) {
        display_projection.clone()
    } else {
        DisplayProjectionState::from_canonical_window(
            &authoritative_items,
            0..authoritative_items.len(),
        )
    };
    let context = DisplayProjectionContext::for_timeline(&key.kind, viewport)
        .with_send_states(send_statuses)
        .with_own_avatar(own_avatar.0, own_avatar.1)
        .with_thread_roots(
            thread_root_projection_service
                .lock()
                .expect("thread-root projection service lock must not be poisoned")
                .display_data_for_room(key.room_id()),
        );
    if matches!(key.kind, TimelineKind::Room { .. }) {
        candidate_display.reset_bounded(&authoritative_items, &context);
        candidate_display.window_revision = display_projection.window_revision.saturating_add(1);
    } else {
        candidate_display.reproject(&context);
    }
    let emitted_items = candidate_display.display_items().to_vec();
    commit_prepared_initial_window_with_lease(
        navigation_items,
        display_projection,
        event_tx,
        &lease,
        key,
        actor_generation,
        InitialItemsRequestIdentity::recovery(),
        generation,
        vec![TimelineEvent::ResyncRequired {
            key: key.clone(),
            reason,
        }],
        PreparedInitialWindow {
            display_projection: candidate_display,
            navigation_items: Some(authoritative_items),
            emitted_items,
        },
        commit_synchronous_candidates,
    );
    true
}

/// Event ID of an SDK timeline item, when it has one.
/// Whether a diff brings an event or replaces the list.
fn sdk_diff_can_change_continuity(diff: &eyeball_im::VectorDiff<Arc<SdkTimelineItem>>) -> bool {
    use eyeball_im::VectorDiff;
    match diff {
        VectorDiff::Remove { .. } | VectorDiff::PopFront => false,
        VectorDiff::PushFront { value }
        | VectorDiff::PushBack { value }
        | VectorDiff::Insert { value, .. }
        | VectorDiff::Set { value, .. } => value.as_event().is_some(),
        _ => true,
    }
}

fn sdk_timeline_item_event_id(item: &SdkTimelineItem) -> Option<&matrix_sdk::ruma::EventId> {
    item.as_event()?.event_id()
}

pub(super) async fn run_diff_relay(
    actor_tx: mpsc::Sender<TimelineRelayBatch>,
    control_tx: mpsc::Sender<TimelineRelayControl>,
    generation: TimelineGeneration,
    actor_generation: u64,
    mut diff_stream: impl futures_util::Stream<Item = Vec<eyeball_im::VectorDiff<Arc<SdkTimelineItem>>>>
    + Unpin,
    initial_items: Vec<Arc<SdkTimelineItem>>,
) {
    use futures_util::StreamExt;

    // Track recently-observed UTD event IDs so a late-decryption replacement
    // in the visible timeline is counted exactly once per UTD item (#476). The
    // set is bounded; old entries age out by replacement. Only the aggregate
    // counter is exported — no event IDs ever enter diagnostics. The set and
    // counter are updated only after the batch is accepted by the actor, so a
    // queue-overflow batch never claims a visible replacement.
    let mut utd_event_ids: std::collections::HashSet<String> = std::collections::HashSet::new();
    const UTD_TRACK_LIMIT: usize = 256;
    // Seed tracking from UTD rows already present when the timeline opened so
    // a later decrypted `Set` for an initial UTD is counted.
    for item in &initial_items {
        let is_utd = item
            .as_event()
            .map(|event| event.content().is_unable_to_decrypt())
            .unwrap_or(false);
        if is_utd
            && let Some(event_id) = sdk_timeline_item_event_id(item)
            && utd_event_ids.len() < UTD_TRACK_LIMIT
        {
            utd_event_ids.insert(event_id.to_string());
        }
    }
    // Tracking keeps only bounded IDs; do not pin the initial SDK item versions.
    drop(initial_items);

    loop {
        let Some(diffs) = diff_stream.next().await else {
            let _ = control_tx
                .send(TimelineRelayControl::StreamEnded { generation })
                .await;
            break;
        };

        // Compute visible-UTD tracking ops for this batch. They are applied
        // only after the actor accepts the batch, so dropped batches never
        // claim visible replacements.
        enum TrackOp {
            Track(String),
            CountReplacement(String),
            Clear,
        }
        let mut track_ops: Vec<TrackOp> = Vec::new();
        for diff in &diffs {
            match diff {
                eyeball_im::VectorDiff::Set { value, .. } => {
                    let item = value.as_ref();
                    let event_id = sdk_timeline_item_event_id(item).map(|id| id.to_string());
                    let is_utd = item
                        .as_event()
                        .map(|event| event.content().is_unable_to_decrypt())
                        .unwrap_or(false);
                    if is_utd {
                        if let Some(event_id) = event_id {
                            track_ops.push(TrackOp::Track(event_id));
                        }
                    } else if let Some(event_id) = event_id {
                        track_ops.push(TrackOp::CountReplacement(event_id));
                    }
                }
                eyeball_im::VectorDiff::PushFront { value }
                | eyeball_im::VectorDiff::PushBack { value }
                | eyeball_im::VectorDiff::Insert { value, .. } => {
                    let item = value.as_ref();
                    let is_utd = item
                        .as_event()
                        .map(|event| event.content().is_unable_to_decrypt())
                        .unwrap_or(false);
                    if is_utd && let Some(event_id) = sdk_timeline_item_event_id(item) {
                        track_ops.push(TrackOp::Track(event_id.to_string()));
                    }
                }
                // Removal/reset shapes invalidate tracked positions; drop the
                // tracking so stale entries cannot fill the bound.
                eyeball_im::VectorDiff::Remove { .. }
                | eyeball_im::VectorDiff::Truncate { .. }
                | eyeball_im::VectorDiff::Clear
                | eyeball_im::VectorDiff::PopFront
                | eyeball_im::VectorDiff::PopBack
                | eyeball_im::VectorDiff::Reset { .. } => {
                    track_ops.push(TrackOp::Clear);
                }
                _ => {}
            }
        }

        let thread_attention_provenance = ThreadAttentionBatchProvenance::from_sdk_diffs(&diffs);
        let mut batch = TimelineRelayBatch {
            generation,
            gap_repair_projections: gap_repair_projections_from_sdk_diffs(&diffs),
            diffs,
            thread_attention_provenance,
        };
        batch.retain_gap_repair_projections_for_actor(actor_generation);
        for projection in &batch.gap_repair_projections {
            record_timeline_gap_projection_boundary(
                "relay_received",
                "queued",
                projection.actor_generation,
                generation,
                projection.operation,
                Some(projection.projection_batch),
                None,
                None,
                batch.gap_repair_projections.len(),
            );
        }
        match actor_tx.try_send(batch) {
            Ok(_) => {
                // The batch is now owned by the actor's inbox; apply the
                // visible-UTD tracking against the diffs the actor will apply.
                for op in track_ops {
                    match op {
                        TrackOp::Track(event_id) => {
                            if utd_event_ids.len() < UTD_TRACK_LIMIT {
                                utd_event_ids.insert(event_id);
                            }
                        }
                        TrackOp::CountReplacement(event_id) => {
                            if utd_event_ids.remove(&event_id) {
                                koushi_diagnostics::increment_counter(
                                    "late_decryption_timeline_replacements",
                                );
                                koushi_diagnostics::increment_history_metric(
                                    koushi_diagnostics::HistoryOrigin::LateDecryption,
                                    koushi_diagnostics::HistoryMetric::LateDecryptionTimelineReplacements,
                                );
                            }
                        }
                        TrackOp::Clear => {
                            utd_event_ids.clear();
                        }
                    }
                }
            }
            Err(mpsc::error::TrySendError::Full(batch)) => {
                for projection in &batch.gap_repair_projections {
                    record_timeline_gap_projection_boundary(
                        "relay_received",
                        "queue_full",
                        projection.actor_generation,
                        generation,
                        projection.operation,
                        Some(projection.projection_batch),
                        None,
                        None,
                        batch.gap_repair_projections.len(),
                    );
                }
                // Overflow control must not compete for capacity with data.
                // Once delivered, this generation is terminal; the actor
                // resubscribes and owns the replacement relay task.
                let _ = control_tx
                    .send(TimelineRelayControl::Overflow { generation })
                    .await;
                break;
            }
            Err(mpsc::error::TrySendError::Closed(_)) => {
                // Actor dropped — relay task should stop.
                break;
            }
        }
    }
}

#[cfg(test)]
mod account_demand_tests;
#[cfg(test)]
mod batch_copy_tests;
#[cfg(test)]
mod canonical_subscription_tests;
#[cfg(test)]
mod display_policy_visibility_tests;
#[cfg(test)]
mod ignored_reset_tests;
#[cfg(test)]
mod issue_2286_tests;
#[cfg(test)]
mod reply_quote_actor_tests;
#[cfg(test)]
mod tests;

#[cfg(test)]
#[path = "relay/recovery_window_tests.rs"]
mod recovery_window_tests;
